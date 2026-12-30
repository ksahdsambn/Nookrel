//! Cross-table Relations, Lookup, and Rollup engine (T075 & T076, PRD §07.2 & §07.4).
//!
//! Key guarantees:
//! - **T075**: Same-project 1-way & 2-way relations (`one_to_one`, `one_to_many`, `many_to_one`,
//!   `many_to_many`). Cross-project linking is strictly forbidden (HTTP 403) with zero target
//!   metadata leakage.
//! - Soft-deleting a target record preserves source links with `stale_flag = 1` and redacts target
//!   data (`display_label: None`, no leakage). Restoring the target record automatically reconnects
//!   by stable `record_uid` without creating duplicate edges.
//! - **T076**: Lookup and Rollup (`count`, `count_unique`, `sum`, `avg`, `min`, `max`) with exact
//!   decimal currency arithmetic (rejects mixed currencies without FX rate).
//! - **Sensitive Column Guard (PRD §3.2, T076, T079)**: Sensitive source columns NEVER leak via
//!   Lookup or Rollup (not even `count` or `count_unique`) to unauthorized viewers, Agents, exports,
//!   or outbound AI models.

use crate::db::{DbError, DbPool};
use crate::scope_guard::{Channel, FieldPolicy, OperationMode};
use crate::table_fields::{
    FieldAccessChannel, FieldAccessContext, SensitiveColumnPolicy, SubjectKind,
    can_access_field as can_access_sensitive_field, register_field_dependency,
};
use crate::tables::{FieldDef, RecordItem, TableError};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use time::OffsetDateTime;

#[derive(Debug, thiserror::Error)]
pub enum RelationError {
    #[error("db error: {0}")]
    Db(#[from] DbError),
    #[error("sqlite error: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("validation error: {0}")]
    Validation(String),
    #[error("cross-project relation forbidden: {0}")]
    CrossProjectForbidden(String),
    #[error("cardinality violation: {0}")]
    CardinalityViolation(String),
    #[error("conflict: {0}")]
    Conflict(String),
}

/// Cardinality from the source table's perspective.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cardinality {
    /// Source <= 1 target, Target <= 1 source.
    OneToOne,
    /// Source <= N targets, Target <= 1 source (e.g., Supplier -> Assets).
    OneToMany,
    /// Source <= 1 target, Target <= N sources (e.g., Asset -> Supplier).
    ManyToOne,
    /// Source <= N targets, Target <= N sources.
    ManyToMany,
}

impl Cardinality {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OneToOne => "one_to_one",
            Self::OneToMany => "one_to_many",
            Self::ManyToOne => "many_to_one",
            Self::ManyToMany => "many_to_many",
        }
    }

    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Result<Self, RelationError> {
        match s {
            "one_to_one" => Ok(Self::OneToOne),
            "one_to_many" => Ok(Self::OneToMany),
            "many_to_one" => Ok(Self::ManyToOne),
            "many_to_many" => Ok(Self::ManyToMany),
            _ => Err(RelationError::Validation(
                "table.relation.invalid_cardinality".to_owned(),
            )),
        }
    }

    /// Mirrored cardinality for the paired inverse field in a 2-way relation.
    pub fn inverse(self) -> Self {
        match self {
            Self::OneToOne => Self::OneToOne,
            Self::OneToMany => Self::ManyToOne,
            Self::ManyToOne => Self::OneToMany,
            Self::ManyToMany => Self::ManyToMany,
        }
    }

    /// Whether a single source record is limited to at most 1 active target.
    pub fn source_max_one(self) -> bool {
        matches!(self, Self::OneToOne | Self::ManyToOne)
    }

    /// Whether a single target record is limited to at most 1 active source.
    pub fn target_max_one(self) -> bool {
        matches!(self, Self::OneToOne | Self::OneToMany)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateRelationFieldInput {
    pub name: String,
    pub target_table_uid: String,
    pub cardinality: Cardinality,
    #[serde(default)]
    pub is_bidirectional: bool,
    #[serde(default, alias = "reverse_field_name")]
    pub inverse_field_name: Option<String>,
    #[serde(default)]
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelationDefView {
    pub relation_field_uid: String,
    pub source_table_uid: String,
    pub target_table_uid: String,
    pub cardinality: Cardinality,
    pub is_bidirectional: bool,
    pub inverse_field_uid: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LinkedRecordView {
    pub target_record_uid: String,
    pub target_table_uid: String,
    /// Primary display label of the target record; `None` when stale or restricted.
    pub display_label: Option<String>,
    pub stale: bool,
    pub stale_reason: String,
    pub position: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LinkMutationReceipt {
    pub relation_field_uid: String,
    pub source_record_uid: String,
    pub active_target_uids: Vec<String>,
    /// Additional records whose links changed (e.g., previous owner on 1:N transfer).
    pub affected_record_uids: Vec<String>,
}

/// Viewer security context used to evaluate sensitive-field visibility during Relation/Lookup/Rollup.
#[derive(Debug, Clone)]
pub struct ViewerFieldContext {
    pub is_agent: bool,
    pub channel: Channel,
    pub mode: OperationMode,
    /// Explicit per-field policy overrides keyed by `field_uid`.
    /// If absent, falls back to reading `config.sensitive_policy` / `config.sensitivity` from `tbl_fields`.
    pub field_policies: HashMap<String, FieldPolicy>,
    /// Optional allow-list for sensitive fields granted to this viewer (e.g. project admin).
    pub allow_sensitive_read: bool,
    /// Authenticated subject UID (used when evaluating T064 `SensitiveColumnPolicy`).
    pub subject_uid: Option<String>,
    /// Project role (`project_admin`, `editor`, `viewer`) for T064 `SensitiveColumnPolicy`.
    pub project_role: Option<String>,
    /// Team role (`root_admin`, `team_owner`, `team_admin`, `member`) for T064 `SensitiveColumnPolicy`.
    pub team_role: Option<String>,
    /// Optional explicit T064 `FieldAccessChannel` (distinguishes `Export` vs `Outbound`, `Model`, `Agent`).
    pub access_channel: Option<FieldAccessChannel>,
}

impl ViewerFieldContext {
    pub fn admin_web_read() -> Self {
        Self {
            is_agent: false,
            channel: Channel::Web,
            mode: OperationMode::Read,
            field_policies: HashMap::new(),
            allow_sensitive_read: true,
            subject_uid: None,
            project_role: Some("project_admin".to_owned()),
            team_role: Some("team_owner".to_owned()),
            access_channel: Some(FieldAccessChannel::View),
        }
    }

    pub fn restricted_viewer(mode: OperationMode) -> Self {
        Self {
            is_agent: false,
            channel: Channel::Web,
            mode,
            field_policies: HashMap::new(),
            allow_sensitive_read: false,
            subject_uid: None,
            project_role: Some("viewer".to_owned()),
            team_role: Some("member".to_owned()),
            access_channel: None,
        }
    }

    pub fn agent_context(channel: Channel, mode: OperationMode) -> Self {
        Self {
            is_agent: true,
            channel,
            mode,
            field_policies: HashMap::new(),
            allow_sensitive_read: false,
            subject_uid: None,
            project_role: None,
            team_role: None,
            access_channel: Some(FieldAccessChannel::Agent),
        }
    }

    pub fn for_human_session(
        user_uid: String,
        project_role: Option<String>,
        team_role: Option<String>,
        mode: OperationMode,
    ) -> Self {
        let is_admin = project_role.as_deref() == Some("project_admin")
            || matches!(
                team_role.as_deref(),
                Some("root_admin" | "team_owner" | "team_admin")
            );
        Self {
            is_agent: false,
            channel: Channel::Web,
            mode,
            field_policies: HashMap::new(),
            allow_sensitive_read: is_admin,
            subject_uid: Some(user_uid),
            project_role,
            team_role,
            access_channel: None,
        }
    }

    /// Construct a `ViewerFieldContext` directly from a resolved T064 `FieldAccessContext`.
    pub fn from_field_access_context(ctx: &FieldAccessContext) -> Self {
        let is_agent = ctx.subject_kind == SubjectKind::Agent;
        let is_model =
            ctx.subject_kind == SubjectKind::Model || ctx.channel == FieldAccessChannel::Model;
        let channel = if is_model {
            Channel::AiModelOutbound
        } else if is_agent || ctx.channel == FieldAccessChannel::Agent {
            Channel::Mcp
        } else {
            Channel::Web
        };
        let mode = match ctx.channel {
            FieldAccessChannel::View => OperationMode::Read,
            FieldAccessChannel::Edit => OperationMode::Edit,
            FieldAccessChannel::Export | FieldAccessChannel::Outbound => OperationMode::Export,
            FieldAccessChannel::Model => OperationMode::OutboundModel,
            FieldAccessChannel::Agent => OperationMode::Read,
        };
        let is_admin = ctx.project_role.as_deref() == Some("project_admin")
            || matches!(
                ctx.team_role.as_deref(),
                Some("root_admin" | "team_owner" | "team_admin")
            );
        Self {
            is_agent,
            channel,
            mode,
            field_policies: HashMap::new(),
            allow_sensitive_read: is_admin && !is_agent && !is_model,
            subject_uid: Some(ctx.subject_uid.clone()),
            project_role: ctx.project_role.clone(),
            team_role: ctx.team_role.clone(),
            access_channel: Some(ctx.channel),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RollupOp {
    Count,
    CountUnique,
    Sum,
    Avg,
    Min,
    Max,
}

impl RollupOp {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Count => "count",
            Self::CountUnique => "count_unique",
            Self::Sum => "sum",
            Self::Avg => "avg",
            Self::Min => "min",
            Self::Max => "max",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LookupConfig {
    pub relation_field_uid: String,
    pub target_field_uid: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RollupConfig {
    pub relation_field_uid: String,
    /// Optional for `count`; required for `count_unique`, `sum`, `avg`, `min`, `max`.
    pub target_field_uid: Option<String>,
    pub op: RollupOp,
    /// Optional decimal precision for `avg` (default 2 for currency, 6 for decimal).
    #[serde(default)]
    pub precision: Option<u8>,
}

/// Result of evaluating a Lookup or Rollup for a single source record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DerivedFieldResult {
    /// Lookup result: list of values from active linked target records.
    LookupValues {
        values: Vec<Value>,
        stale_link_count: usize,
    },
    /// Exact scalar integer (e.g. `count`, `count_unique`).
    Integer { value: i64 },
    /// Exact decimal number serialized canonically (zero float drift).
    Decimal { value: String },
    /// Exact decimal currency amount with ISO currency code.
    Currency { amount: String, currency: String },
    /// Text / Date scalar (e.g. `min`/`max` over text or date fields).
    Scalar { value: Value },
    /// Empty / no non-null linked values (distinct from `0` for `sum`/`avg`/`min`/`max` when empty,
    /// while `count` returns `Integer { value: 0 }`).
    Null,
    /// Explicit evaluation error (e.g. mixed currency without FX rate).
    Error { code: String, detail: String },
    /// Sensitive source column blocked for this viewer/channel/mode — NEVER leaks data or counts!
    Redacted { reason: String },
}

// ============================================================================
// Exact Fixed-Point Decimal (i128 scaled, zero float drift)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ExactDec {
    /// Scaled integer value: actual = mantissa / 10^scale
    mantissa: i128,
    scale: u8,
}

impl ExactDec {
    const MAX_SCALE: u8 = 12;

    fn zero(scale: u8) -> Self {
        Self { mantissa: 0, scale }
    }

    fn parse(raw: &str) -> Option<Self> {
        let s = raw.trim();
        if s.is_empty() {
            return None;
        }
        let (neg, body) = if let Some(rest) = s.strip_prefix('-') {
            (true, rest)
        } else if let Some(rest) = s.strip_prefix('+') {
            (false, rest)
        } else {
            (false, s)
        };
        if body.is_empty() {
            return None;
        }
        let mut parts = body.split('.');
        let int_part = parts.next()?;
        let frac_part = parts.next();
        if parts.next().is_some() {
            return None;
        }
        if int_part.is_empty() && frac_part.is_none_or(str::is_empty) {
            return None;
        }
        let frac = frac_part.unwrap_or("");
        if !int_part.chars().all(|c| c.is_ascii_digit())
            || !frac.chars().all(|c| c.is_ascii_digit())
        {
            return None;
        }
        if frac.len() > Self::MAX_SCALE as usize {
            return None;
        }
        let mut digits = String::with_capacity(int_part.len() + frac.len());
        digits.push_str(int_part);
        digits.push_str(frac);
        let mag: i128 = digits.parse().ok()?;
        let mantissa = if neg { mag.checked_neg()? } else { mag };
        Some(Self {
            mantissa,
            scale: frac.len() as u8,
        })
    }

    fn pow10(exp: u8) -> Option<i128> {
        10_i128.checked_pow(u32::from(exp))
    }

    fn rescale(self, target_scale: u8) -> Option<Self> {
        if self.scale == target_scale {
            return Some(self);
        }
        if target_scale > self.scale {
            let factor = Self::pow10(target_scale - self.scale)?;
            Some(Self {
                mantissa: self.mantissa.checked_mul(factor)?,
                scale: target_scale,
            })
        } else {
            let factor = Self::pow10(self.scale - target_scale)?;
            let q = self.mantissa / factor;
            let r = (self.mantissa % factor).abs();
            let rounded = if r * 2 >= factor {
                if self.mantissa >= 0 { q + 1 } else { q - 1 }
            } else {
                q
            };
            Some(Self {
                mantissa: rounded,
                scale: target_scale,
            })
        }
    }

    fn add(self, other: Self) -> Option<Self> {
        let s = self.scale.max(other.scale);
        let a = self.rescale(s)?;
        let b = other.rescale(s)?;
        Some(Self {
            mantissa: a.mantissa.checked_add(b.mantissa)?,
            scale: s,
        })
    }

    fn div_i128(self, divisor: i128, target_scale: u8) -> Option<Self> {
        if divisor == 0 {
            return None;
        }
        // Compute with 1 extra digit for half-up rounding
        let extra_scale = target_scale.saturating_add(1).max(self.scale);
        let scaled = self.rescale(extra_scale)?;
        let q = scaled.mantissa / divisor;
        Self {
            mantissa: q,
            scale: extra_scale,
        }
        .rescale(target_scale)
    }

    fn cmp_exact(self, other: Self) -> std::cmp::Ordering {
        let s = self.scale.max(other.scale);
        let a = self.rescale(s).map(|v| v.mantissa).unwrap_or(0);
        let b = other.rescale(s).map(|v| v.mantissa).unwrap_or(0);
        a.cmp(&b)
    }

    fn format_fixed(self) -> String {
        if self.scale == 0 {
            return self.mantissa.to_string();
        }
        let neg = self.mantissa < 0;
        let abs = self.mantissa.unsigned_abs();
        let factor = 10_u128.pow(u32::from(self.scale));
        let int_part = abs / factor;
        let frac_part = abs % factor;
        let width = self.scale as usize;
        if neg {
            format!("-{int_part}.{frac_part:0width$}")
        } else {
            format!("{int_part}.{frac_part:0width$}")
        }
    }

    fn format_trimmed(self) -> String {
        let s = self.format_fixed();
        if !s.contains('.') {
            return s;
        }
        let trimmed = s.trim_end_matches('0').trim_end_matches('.');
        if trimmed == "-0" || trimmed.is_empty() {
            "0".to_owned()
        } else {
            trimmed.to_owned()
        }
    }
}

fn now_ms() -> i64 {
    (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64
}

fn new_uid(prefix: &str) -> Result<String, RelationError> {
    let mut buf = [0u8; 8];
    getrandom::fill(&mut buf).map_err(|e| RelationError::Conflict(format!("csprng: {e}")))?;
    let mut out = String::with_capacity(prefix.len() + 17);
    out.push_str(prefix);
    out.push('_');
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

// ============================================================================
// Relation Service (T075 & T076)
// ============================================================================

#[derive(Clone)]
pub struct RelationService {
    pool: Arc<DbPool>,
}

impl RelationService {
    pub fn new(pool: Arc<DbPool>) -> Self {
        Self { pool }
    }

    /// Resolve a `ViewerFieldContext` for an authenticated human user on a project.
    pub async fn resolve_viewer_context(
        &self,
        project_uid: &str,
        user_id: i64,
        user_uid: &str,
        mode: OperationMode,
    ) -> Result<ViewerFieldContext, RelationError> {
        let puid = project_uid.to_owned();
        let uuid = user_uid.to_owned();
        self.pool
            .read(move |conn| {
                let project_id = match resolve_project_id(conn, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (effective_uid, is_agent) =
                    crate::authz::resolve_effective_membership_subject(conn, &uuid)?;
                let project_role: Option<String> = conn
                    .query_row(
                        "SELECT role FROM project_memberships WHERE project_id = ?1 AND subject_uid = ?2",
                        params![project_id, &effective_uid],
                        |r| r.get(0),
                    )
                    .optional()?;
                if is_agent {
                    return Ok(Ok(ViewerFieldContext {
                        is_agent: true,
                        channel: Channel::Web,
                        mode,
                        field_policies: HashMap::new(),
                        allow_sensitive_read: false,
                        subject_uid: Some(effective_uid),
                        project_role,
                        team_role: None,
                        access_channel: Some(FieldAccessChannel::Agent),
                    }));
                }
                let team_role: Option<String> = conn
                    .query_row(
                        "SELECT tm.role
                         FROM users u
                         JOIN team_memberships tm ON tm.user_id = u.id
                         WHERE u.id = ?1 AND u.status = 'active'",
                        [user_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                let effective_project_role = if matches!(
                    team_role.as_deref(),
                    Some("root_admin" | "team_owner" | "team_admin")
                ) {
                    Some("project_admin".to_owned())
                } else {
                    project_role
                };
                Ok(Ok(ViewerFieldContext::for_human_session(
                    effective_uid,
                    effective_project_role,
                    team_role,
                    mode,
                )))
            })
            .await?
    }

    /// Check whether `viewer` (typically with `OperationMode::Edit`) is permitted to mutate links
    /// on `relation_field_uid` (and its `inverse_field_uid` if bidirectional).
    pub async fn can_edit_relation_field(
        &self,
        project_uid: &str,
        table_uid: &str,
        relation_field_uid: &str,
        viewer: &ViewerFieldContext,
    ) -> Result<bool, RelationError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let fuid = relation_field_uid.to_owned();
        let viewer = viewer.clone();
        self.pool
            .read(move |conn| {
                let project_id = match resolve_project_id(conn, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let def = match load_relation_def(conn, project_id, Some(&tuid), &fuid) {
                    Ok(d) => d,
                    Err(e) => return Ok(Err(e)),
                };
                let rel_policy = match resolve_field_policy(conn, &def.relation_field_uid, &viewer)
                {
                    Ok(p) => p,
                    Err(e) => return Ok(Err(e)),
                };
                if !is_field_permitted(&viewer, &rel_policy) {
                    return Ok(Ok(false));
                }
                if let Some(ref inv_uid) = def.inverse_field_uid {
                    let inv_policy = match resolve_field_policy(conn, inv_uid, &viewer) {
                        Ok(p) => p,
                        Err(e) => return Ok(Err(e)),
                    };
                    if !is_field_permitted(&viewer, &inv_policy) {
                        return Ok(Ok(false));
                    }
                }
                Ok(Ok(true))
            })
            .await?
    }

    /// T075: Create a same-project 1-way or 2-way relation field.
    /// Cross-project target tables are strictly rejected with `CrossProjectForbidden`.
    pub async fn create_relation_field(
        &self,
        project_uid: &str,
        source_table_uid: &str,
        input: &CreateRelationFieldInput,
        actor_uid: &str,
    ) -> Result<RelationDefView, RelationError> {
        let name = input.name.trim();
        if name.is_empty() || name.chars().count() > 120 {
            return Err(RelationError::Validation(
                "table.field.invalid_name".to_owned(),
            ));
        }
        let now = now_ms();
        let src_field_uid = new_uid("fld")?;
        let inv_field_uid = if input.is_bidirectional {
            Some(new_uid("fld")?)
        } else {
            None
        };
        let project_uid = project_uid.to_owned();
        let source_table_uid = source_table_uid.to_owned();
        let input = input.clone();
        let actor_uid = actor_uid.to_owned();

        self.pool
            .write(move |conn| {
                Ok(create_relation_field_tx(
                    conn,
                    &project_uid,
                    &source_table_uid,
                    &input,
                    &src_field_uid,
                    inv_field_uid.as_deref(),
                    &actor_uid,
                    now,
                ))
            })
            .await?
    }

    /// T075: Add or replace relation links for a source record.
    /// Enforces same-project boundary, cardinality constraints, and bidirectional sync.
    #[allow(clippy::too_many_arguments)]
    pub async fn set_record_links(
        &self,
        project_uid: &str,
        relation_field_uid: &str,
        source_record_uid: &str,
        target_record_uids: &[String],
        replace_existing: bool,
        allow_transfer_on_target_max_one: bool,
        actor_uid: &str,
    ) -> Result<LinkMutationReceipt, RelationError> {
        let now = now_ms();
        let project_uid = project_uid.to_owned();
        let relation_field_uid = relation_field_uid.to_owned();
        let source_record_uid = source_record_uid.to_owned();
        let target_record_uids = target_record_uids.to_vec();
        let actor_uid = actor_uid.to_owned();

        self.pool
            .write(move |conn| {
                Ok(set_record_links_tx_scoped(
                    conn,
                    &project_uid,
                    None,
                    &relation_field_uid,
                    &source_record_uid,
                    &target_record_uids,
                    replace_existing,
                    Some(allow_transfer_on_target_max_one),
                    &actor_uid,
                    now,
                ))
            })
            .await?
    }

    /// T075: Table-scoped link setter for HTTP routes (verifies `source_table_uid` matches the
    /// relation field's owning table; when `allow_transfer` is `None`, defaults to `true` for
    /// `one_to_many` atomic transfer and `false` for `one_to_one`).
    #[allow(clippy::too_many_arguments)]
    pub async fn set_record_links_for_table(
        &self,
        project_uid: &str,
        source_table_uid: &str,
        relation_field_uid: &str,
        source_record_uid: &str,
        target_record_uids: &[String],
        replace_existing: bool,
        allow_transfer: Option<bool>,
        actor_uid: &str,
    ) -> Result<LinkMutationReceipt, RelationError> {
        let now = now_ms();
        let project_uid = project_uid.to_owned();
        let source_table_uid = source_table_uid.to_owned();
        let relation_field_uid = relation_field_uid.to_owned();
        let source_record_uid = source_record_uid.to_owned();
        let target_record_uids = target_record_uids.to_vec();
        let actor_uid = actor_uid.to_owned();

        self.pool
            .write(move |conn| {
                Ok(set_record_links_tx_scoped(
                    conn,
                    &project_uid,
                    Some(&source_table_uid),
                    &relation_field_uid,
                    &source_record_uid,
                    &target_record_uids,
                    replace_existing,
                    allow_transfer,
                    &actor_uid,
                    now,
                ))
            })
            .await?
    }

    /// T075: Remove specific links (or all links if `target_record_uids` is empty) from a source
    /// record, synchronizing inverse links if 2-way.
    pub async fn unlink_records(
        &self,
        project_uid: &str,
        relation_field_uid: &str,
        source_record_uid: &str,
        target_record_uids: &[String],
    ) -> Result<LinkMutationReceipt, RelationError> {
        let now = now_ms();
        let project_uid = project_uid.to_owned();
        let relation_field_uid = relation_field_uid.to_owned();
        let source_record_uid = source_record_uid.to_owned();
        let target_record_uids = target_record_uids.to_vec();

        self.pool
            .write(move |conn| {
                Ok(unlink_records_tx_scoped(
                    conn,
                    &project_uid,
                    None,
                    &relation_field_uid,
                    &source_record_uid,
                    &target_record_uids,
                    now,
                ))
            })
            .await?
    }

    /// T075: Table-scoped unlink helper for HTTP routes.
    pub async fn unlink_records_for_table(
        &self,
        project_uid: &str,
        source_table_uid: &str,
        relation_field_uid: &str,
        source_record_uid: &str,
        target_record_uids: &[String],
    ) -> Result<LinkMutationReceipt, RelationError> {
        let now = now_ms();
        let project_uid = project_uid.to_owned();
        let source_table_uid = source_table_uid.to_owned();
        let relation_field_uid = relation_field_uid.to_owned();
        let source_record_uid = source_record_uid.to_owned();
        let target_record_uids = target_record_uids.to_vec();

        self.pool
            .write(move |conn| {
                Ok(unlink_records_tx_scoped(
                    conn,
                    &project_uid,
                    Some(&source_table_uid),
                    &relation_field_uid,
                    &source_record_uid,
                    &target_record_uids,
                    now,
                ))
            })
            .await?
    }

    /// T075: Called when a record is soft-deleted (`tbl_records.deleted_at_ms` set).
    /// Retains links pointing to this record with `stale_flag = 1` instead of destroying them.
    pub async fn mark_links_stale_on_record_soft_delete(
        &self,
        record_uid: &str,
    ) -> Result<usize, RelationError> {
        let now = now_ms();
        let record_uid = record_uid.to_owned();
        self.pool
            .write(move |conn| {
                let tx = conn.transaction()?;
                let res = mark_links_stale_on_soft_delete_tx(&tx, &record_uid, now);
                if res.is_ok() {
                    tx.commit()?;
                }
                Ok(res)
            })
            .await?
    }

    /// T075: Called when a soft-deleted record is restored (`tbl_records.deleted_at_ms = NULL`).
    /// Reconnects preserved stale links by stable `record_uid` without creating duplicates.
    pub async fn reconnect_links_on_record_restore(
        &self,
        record_uid: &str,
    ) -> Result<usize, RelationError> {
        let now = now_ms();
        let record_uid = record_uid.to_owned();
        self.pool
            .write(move |conn| {
                let tx = conn.transaction()?;
                let res = reconnect_links_on_restore_tx(&tx, &record_uid, now);
                if res.is_ok() {
                    tx.commit()?;
                }
                Ok(res)
            })
            .await?
    }

    /// T075: List links for a source record, redacting display labels for stale or restricted targets.
    pub async fn list_record_links(
        &self,
        project_uid: &str,
        relation_field_uid: &str,
        source_record_uid: &str,
        viewer: &ViewerFieldContext,
    ) -> Result<Vec<LinkedRecordView>, RelationError> {
        let project_uid = project_uid.to_owned();
        let relation_field_uid = relation_field_uid.to_owned();
        let source_record_uid = source_record_uid.to_owned();
        let viewer = viewer.clone();
        self.pool
            .read(move |conn| {
                Ok(list_record_links_tx_scoped(
                    conn,
                    &project_uid,
                    None,
                    &relation_field_uid,
                    &source_record_uid,
                    &viewer,
                ))
            })
            .await?
    }

    /// T075: Table-scoped link listing for HTTP routes.
    pub async fn list_record_links_for_table(
        &self,
        project_uid: &str,
        source_table_uid: &str,
        relation_field_uid: &str,
        source_record_uid: &str,
        viewer: &ViewerFieldContext,
    ) -> Result<Vec<LinkedRecordView>, RelationError> {
        let project_uid = project_uid.to_owned();
        let source_table_uid = source_table_uid.to_owned();
        let relation_field_uid = relation_field_uid.to_owned();
        let source_record_uid = source_record_uid.to_owned();
        let viewer = viewer.clone();
        self.pool
            .read(move |conn| {
                Ok(list_record_links_tx_scoped(
                    conn,
                    &project_uid,
                    Some(&source_table_uid),
                    &relation_field_uid,
                    &source_record_uid,
                    &viewer,
                ))
            })
            .await?
    }

    /// T076: Evaluate a Lookup field for a source record with strict sensitive-field enforcement.
    pub async fn evaluate_lookup(
        &self,
        project_uid: &str,
        source_record_uid: &str,
        config: &LookupConfig,
        viewer: &ViewerFieldContext,
    ) -> Result<DerivedFieldResult, RelationError> {
        let project_uid = project_uid.to_owned();
        let source_record_uid = source_record_uid.to_owned();
        let config = config.clone();
        let viewer = viewer.clone();
        self.pool
            .read(move |conn| {
                Ok(evaluate_lookup_tx(
                    conn,
                    &project_uid,
                    &source_record_uid,
                    &config,
                    &viewer,
                ))
            })
            .await?
    }

    /// T076: Evaluate a Rollup field (`count`, `count_unique`, `sum`, `avg`, `min`, `max`)
    /// for a source record with exact decimal currency arithmetic and sensitive-column guard.
    pub async fn evaluate_rollup(
        &self,
        project_uid: &str,
        source_record_uid: &str,
        config: &RollupConfig,
        viewer: &ViewerFieldContext,
    ) -> Result<DerivedFieldResult, RelationError> {
        let project_uid = project_uid.to_owned();
        let source_record_uid = source_record_uid.to_owned();
        let config = config.clone();
        let viewer = viewer.clone();
        self.pool
            .read(move |conn| {
                Ok(evaluate_rollup_tx(
                    conn,
                    &project_uid,
                    &source_record_uid,
                    &config,
                    &viewer,
                ))
            })
            .await?
    }
}

// ============================================================================
// Core Transactional Implementations (usable directly in unit tests & services)
// ============================================================================

struct RelationDefRow {
    relation_field_id: i64,
    relation_field_uid: String,
    source_table_id: i64,
    target_table_id: i64,
    target_table_uid: String,
    cardinality: Cardinality,
    inverse_field_id: Option<i64>,
    inverse_field_uid: Option<String>,
}

fn resolve_project_id(conn: &Connection, project_uid: &str) -> Result<i64, RelationError> {
    conn.query_row(
        "SELECT id FROM projects WHERE project_uid = ?1 AND deleted_at_ms IS NULL",
        [project_uid],
        |r| r.get(0),
    )
    .optional()?
    .ok_or_else(|| RelationError::NotFound("project.not_found".to_owned()))
}

fn load_relation_def(
    conn: &Connection,
    project_id: i64,
    expected_source_table_uid: Option<&str>,
    relation_field_uid: &str,
) -> Result<RelationDefRow, RelationError> {
    let row = conn
        .query_row(
            "SELECT d.relation_field_id, d.relation_field_uid, d.project_id, d.source_table_id,
                    d.target_table_id, d.cardinality, d.is_bidirectional,
                    d.inverse_field_id, d.inverse_field_uid,
                    st.table_uid, tt.table_uid
             FROM tbl_relation_defs d
             JOIN tbl_tables st ON st.id = d.source_table_id
             JOIN tbl_tables tt ON tt.id = d.target_table_id
             JOIN tbl_fields f ON f.id = d.relation_field_id
             WHERE d.relation_field_uid = ?1 AND f.deleted_at_ms IS NULL",
            [relation_field_uid],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, i64>(6)? != 0,
                    r.get::<_, Option<i64>>(7)?,
                    r.get::<_, Option<String>>(8)?,
                    r.get::<_, String>(9)?,
                    r.get::<_, String>(10)?,
                ))
            },
        )
        .optional()?
        .ok_or_else(|| RelationError::NotFound("table.relation.not_found".to_owned()))?;

    if row.2 != project_id {
        return Err(RelationError::CrossProjectForbidden(
            "table.relation.cross_project_forbidden".to_owned(),
        ));
    }
    if let Some(expected_tbl) = expected_source_table_uid
        && row.9 != expected_tbl
    {
        return Err(RelationError::NotFound(
            "table.relation.not_found".to_owned(),
        ));
    }

    Ok(RelationDefRow {
        relation_field_id: row.0,
        relation_field_uid: row.1,
        source_table_id: row.3,
        target_table_id: row.4,
        target_table_uid: row.10,
        cardinality: Cardinality::from_str(&row.5)?,
        inverse_field_id: row.7,
        inverse_field_uid: row.8,
    })
}

/// Mirror the live (`stale_flag = 0`) target_record_uids array for a relation field into
/// `tbl_records.values_json` so Grid/detail queries see up-to-date relation values while
/// `tbl_relation_links` remains the authoritative source of truth.
fn sync_relation_values_json_in_tx(
    conn: &Connection,
    relation_field_id: i64,
    relation_field_uid: &str,
    source_record_id: i64,
) -> Result<(), RelationError> {
    let raw_json: Option<String> = conn
        .query_row(
            "SELECT values_json FROM tbl_records WHERE id = ?1",
            [source_record_id],
            |r| r.get(0),
        )
        .optional()?;
    let Some(raw) = raw_json else {
        return Ok(());
    };
    let mut stmt = conn.prepare(
        "SELECT target_record_uid FROM tbl_relation_links
         WHERE relation_field_id = ?1 AND source_record_id = ?2 AND stale_flag = 0
         ORDER BY position ASC, id ASC",
    )?;
    let live_uids: Vec<Value> = stmt
        .query_map(params![relation_field_id, source_record_id], |r| {
            r.get::<_, String>(0)
        })?
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .map(Value::String)
        .collect();
    drop(stmt);

    let mut map = match serde_json::from_str::<Value>(&raw) {
        Ok(Value::Object(m)) => m,
        _ => Map::new(),
    };
    if live_uids.is_empty() {
        map.remove(relation_field_uid);
    } else {
        map.insert(relation_field_uid.to_owned(), Value::Array(live_uids));
    }
    let next_json = serde_json::to_string(&Value::Object(map)).unwrap_or_else(|_| "{}".to_owned());
    conn.execute(
        "UPDATE tbl_records SET values_json = ?1 WHERE id = ?2",
        params![next_json, source_record_id],
    )?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub fn create_relation_field_tx(
    conn: &mut Connection,
    project_uid: &str,
    source_table_uid: &str,
    input: &CreateRelationFieldInput,
    src_field_uid: &str,
    inv_field_uid: Option<&str>,
    actor_uid: &str,
    now: i64,
) -> Result<RelationDefView, RelationError> {
    let tx = conn.transaction()?;
    let project_id = resolve_project_id(&tx, project_uid)?;

    let source_table_id: i64 = tx
        .query_row(
            "SELECT id FROM tbl_tables WHERE project_id = ?1 AND table_uid = ?2 AND deleted_at_ms IS NULL",
            params![project_id, source_table_uid],
            |r| r.get(0),
        )
        .optional()?
        .ok_or_else(|| RelationError::NotFound("table.source_not_found".to_owned()))?;

    // Check target table existence AND enforce strict same-project boundary.
    // Deliberately do NOT fetch target table name so zero metadata can ever leak on 403.
    let target_table_row: Option<(i64, i64)> = tx
        .query_row(
            "SELECT id, project_id FROM tbl_tables WHERE table_uid = ?1 AND deleted_at_ms IS NULL",
            [&input.target_table_uid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;

    let (target_table_id, target_project_id) = match target_table_row {
        Some(r) => r,
        None => {
            return Err(RelationError::NotFound("table.target_not_found".to_owned()));
        }
    };

    if target_project_id != project_id {
        return Err(RelationError::CrossProjectForbidden(
            "table.relation.cross_project_forbidden".to_owned(),
        ));
    }

    let src_next_pos: i64 = tx.query_row(
        "SELECT COALESCE(MAX(position), -1) + 1 FROM tbl_fields WHERE table_id = ?1 AND deleted_at_ms IS NULL",
        [source_table_id],
        |r| r.get(0),
    )?;

    let src_cfg = json!({
        "target_table_uid": input.target_table_uid,
        "cardinality": input.cardinality.as_str(),
        "is_bidirectional": input.is_bidirectional,
        "inverse_field_uid": inv_field_uid,
    });

    tx.execute(
        "INSERT INTO tbl_fields
            (field_uid, table_id, name, field_type, description, position,
             is_primary, is_required, is_unique, is_indexed, config_json, created_at_ms, updated_at_ms)
         VALUES (?1, ?2, ?3, 'relation', ?4, ?5, 0, 0, 0, 1, ?6, ?7, ?7)",
        params![
            src_field_uid,
            source_table_id,
            input.name.trim(),
            input.description.trim(),
            src_next_pos,
            src_cfg.to_string(),
            now,
        ],
    )?;
    let src_field_id = tx.last_insert_rowid();

    tx.execute(
        "UPDATE tbl_tables SET schema_version = schema_version + 1, updated_by_uid = ?1, updated_at_ms = ?2 WHERE id = ?3",
        params![actor_uid, now, source_table_id],
    )?;

    let mut inverse_field_id: Option<i64> = None;
    let mut resolved_inv_uid: Option<String> = None;
    let mut resolved_inv_name = String::new();

    if input.is_bidirectional {
        let inv_uid = inv_field_uid.ok_or_else(|| {
            RelationError::Validation("table.relation.inverse_uid_missing".to_owned())
        })?;
        let src_table_name: String = tx.query_row(
            "SELECT name FROM tbl_tables WHERE id = ?1",
            [source_table_id],
            |r| r.get(0),
        )?;
        let inv_name = input
            .inverse_field_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&src_table_name);
        if inv_name.chars().count() > 120 {
            return Err(RelationError::Validation(
                "table.field.invalid_name".to_owned(),
            ));
        }
        resolved_inv_name = inv_name.to_owned();

        let inv_next_pos: i64 = tx.query_row(
            "SELECT COALESCE(MAX(position), -1) + 1 FROM tbl_fields WHERE table_id = ?1 AND deleted_at_ms IS NULL",
            [target_table_id],
            |r| r.get(0),
        )?;

        let inv_cardinality = input.cardinality.inverse();
        let inv_cfg = json!({
            "target_table_uid": source_table_uid,
            "cardinality": inv_cardinality.as_str(),
            "is_bidirectional": true,
            "inverse_field_uid": src_field_uid,
        });

        tx.execute(
            "INSERT INTO tbl_fields
                (field_uid, table_id, name, field_type, description, position,
                 is_primary, is_required, is_unique, is_indexed, config_json, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?3, 'relation', '', ?4, 0, 0, 0, 1, ?5, ?6, ?6)",
            params![
                inv_uid,
                target_table_id,
                inv_name,
                inv_next_pos,
                inv_cfg.to_string(),
                now,
            ],
        )?;
        let inv_id = tx.last_insert_rowid();

        tx.execute(
            "UPDATE tbl_tables SET schema_version = schema_version + 1, updated_by_uid = ?1, updated_at_ms = ?2 WHERE id = ?3",
            params![actor_uid, now, target_table_id],
        )?;

        tx.execute(
            "INSERT INTO tbl_relation_defs
                (relation_field_id, relation_field_uid, project_id, source_table_id, target_table_id,
                 cardinality, is_bidirectional, inverse_field_id, inverse_field_uid, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7, ?8, ?9, ?9)",
            params![
                inv_id,
                inv_uid,
                project_id,
                target_table_id,
                source_table_id,
                inv_cardinality.as_str(),
                src_field_id,
                src_field_uid,
                now,
            ],
        )?;

        inverse_field_id = Some(inv_id);
        resolved_inv_uid = Some(inv_uid.to_owned());
    }

    tx.execute(
        "INSERT INTO tbl_relation_defs
            (relation_field_id, relation_field_uid, project_id, source_table_id, target_table_id,
             cardinality, is_bidirectional, inverse_field_id, inverse_field_uid, created_at_ms, updated_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)",
        params![
            src_field_id,
            src_field_uid,
            project_id,
            source_table_id,
            target_table_id,
            input.cardinality.as_str(),
            i64::from(input.is_bidirectional),
            inverse_field_id,
            resolved_inv_uid.as_deref(),
            now,
        ],
    )?;

    // Register relation field dependency in V033's `tbl_field_dependencies` registry.
    if let (Some(_inv_id), Some(inv_uid)) = (inverse_field_id, resolved_inv_uid.as_deref()) {
        register_field_dependency(
            &tx,
            source_table_id,
            src_field_uid,
            "relation",
            inv_uid,
            &resolved_inv_name,
            &json!({
                "target_table_uid": input.target_table_uid,
                "cardinality": input.cardinality.as_str(),
            }),
            now,
        )
        .map_err(|e| RelationError::Conflict(e.to_string()))?;
        register_field_dependency(
            &tx,
            target_table_id,
            inv_uid,
            "relation",
            src_field_uid,
            input.name.trim(),
            &json!({
                "target_table_uid": source_table_uid,
                "cardinality": input.cardinality.inverse().as_str(),
            }),
            now,
        )
        .map_err(|e| RelationError::Conflict(e.to_string()))?;
    }

    tx.commit()?;

    Ok(RelationDefView {
        relation_field_uid: src_field_uid.to_owned(),
        source_table_uid: source_table_uid.to_owned(),
        target_table_uid: input.target_table_uid.clone(),
        cardinality: input.cardinality,
        is_bidirectional: input.is_bidirectional,
        inverse_field_uid: resolved_inv_uid,
    })
}

#[allow(clippy::too_many_arguments)]
pub fn set_record_links_tx(
    conn: &mut Connection,
    project_uid: &str,
    relation_field_uid: &str,
    source_record_uid: &str,
    target_record_uids: &[String],
    replace_existing: bool,
    allow_transfer_on_target_max_one: bool,
    actor_uid: &str,
    now: i64,
) -> Result<LinkMutationReceipt, RelationError> {
    set_record_links_tx_scoped(
        conn,
        project_uid,
        None,
        relation_field_uid,
        source_record_uid,
        target_record_uids,
        replace_existing,
        Some(allow_transfer_on_target_max_one),
        actor_uid,
        now,
    )
}

#[allow(clippy::too_many_arguments)]
fn set_record_links_tx_scoped(
    conn: &mut Connection,
    project_uid: &str,
    expected_source_table_uid: Option<&str>,
    relation_field_uid: &str,
    source_record_uid: &str,
    target_record_uids: &[String],
    replace_existing: bool,
    allow_transfer_opt: Option<bool>,
    actor_uid: &str,
    now: i64,
) -> Result<LinkMutationReceipt, RelationError> {
    let tx = conn.transaction()?;
    let project_id = resolve_project_id(&tx, project_uid)?;
    let def = load_relation_def(
        &tx,
        project_id,
        expected_source_table_uid,
        relation_field_uid,
    )?;
    let allow_transfer_on_target_max_one =
        allow_transfer_opt.unwrap_or(def.cardinality == Cardinality::OneToMany);

    // Resolve source record and enforce it belongs to def.source_table_id (and active).
    let source_record_id: i64 = tx
        .query_row(
            "SELECT r.id
             FROM tbl_records r
             JOIN tbl_tables st ON st.id = r.table_id
             WHERE r.table_id = ?1
               AND r.record_uid = ?2
               AND r.deleted_at_ms IS NULL
               AND st.deleted_at_ms IS NULL",
            params![def.source_table_id, source_record_uid],
            |r| r.get(0),
        )
        .optional()?
        .ok_or_else(|| RelationError::NotFound("table.record.source_not_found".to_owned()))?;

    // Deduplicate incoming targets while preserving order.
    let mut unique_targets: Vec<String> = Vec::with_capacity(target_record_uids.len());
    let mut seen: HashSet<String> = HashSet::new();
    for uid in target_record_uids {
        if seen.insert(uid.clone()) {
            unique_targets.push(uid.clone());
        }
    }

    // Validate all target records exist in the SAME project and belong to def.target_table_id.
    let mut resolved_targets: Vec<(i64, String)> = Vec::with_capacity(unique_targets.len());
    for tgt_uid in &unique_targets {
        let row: Option<(i64, i64, i64, Option<i64>)> = tx
            .query_row(
                "SELECT r.id, r.table_id, t.project_id, COALESCE(r.deleted_at_ms, t.deleted_at_ms)
                 FROM tbl_records r
                 JOIN tbl_tables t ON t.id = r.table_id
                 WHERE r.record_uid = ?1",
                [tgt_uid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;

        let Some((tgt_id, tgt_table_id, tgt_project_id, deleted_at)) = row else {
            return Err(RelationError::NotFound(
                "table.record.target_not_found".to_owned(),
            ));
        };
        if tgt_project_id != project_id {
            return Err(RelationError::CrossProjectForbidden(
                "table.relation.cross_project_forbidden".to_owned(),
            ));
        }
        if tgt_table_id != def.target_table_id {
            return Err(RelationError::Validation(
                "table.relation.target_table_mismatch".to_owned(),
            ));
        }
        if deleted_at.is_some() {
            return Err(RelationError::Validation(
                "table.relation.target_deleted".to_owned(),
            ));
        }
        resolved_targets.push((tgt_id, tgt_uid.clone()));
    }

    let mut affected: BTreeSet<String> = BTreeSet::new();
    affected.insert(source_record_uid.to_owned());

    // Track (field_id, field_uid, record_id) pairs whose mirrored `values_json` needs syncing.
    let mut mirror_src_record_ids: HashSet<i64> = HashSet::new();
    let mut mirror_inv_record_ids: HashSet<i64> = HashSet::new();
    mirror_src_record_ids.insert(source_record_id);

    // Enforce source_max_one cardinality (1:1 or M:1).
    if def.cardinality.source_max_one() {
        if resolved_targets.len() > 1 {
            return Err(RelationError::CardinalityViolation(
                "table.relation.source_max_one".to_owned(),
            ));
        }
        if !replace_existing && !resolved_targets.is_empty() {
            let existing_other: Option<String> = tx
                .query_row(
                    "SELECT target_record_uid FROM tbl_relation_links
                     WHERE relation_field_id = ?1 AND source_record_id = ?2 AND stale_flag = 0
                       AND target_record_id != ?3
                     LIMIT 1",
                    params![
                        def.relation_field_id,
                        source_record_id,
                        resolved_targets[0].0
                    ],
                    |r| r.get(0),
                )
                .optional()?;
            if existing_other.is_some() {
                return Err(RelationError::CardinalityViolation(
                    "table.relation.source_already_linked".to_owned(),
                ));
            }
        }
    }

    // If replacing existing links on source, remove edges no longer present (and mirror inverse).
    if replace_existing {
        let keep_ids: HashSet<i64> = resolved_targets.iter().map(|(id, _)| *id).collect();
        let old_links: Vec<(i64, String)> = {
            let mut stmt = tx.prepare(
                "SELECT target_record_id, target_record_uid FROM tbl_relation_links
                 WHERE relation_field_id = ?1 AND source_record_id = ?2",
            )?;
            let rows = stmt
                .query_map(params![def.relation_field_id, source_record_id], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            drop(stmt);
            rows
        };

        for (old_tgt_id, old_tgt_uid) in old_links {
            if !keep_ids.contains(&old_tgt_id) {
                tx.execute(
                    "DELETE FROM tbl_relation_links
                     WHERE relation_field_id = ?1 AND source_record_id = ?2 AND target_record_id = ?3",
                    params![def.relation_field_id, source_record_id, old_tgt_id],
                )?;
                if let Some(inv_field_id) = def.inverse_field_id {
                    tx.execute(
                        "DELETE FROM tbl_relation_links
                         WHERE relation_field_id = ?1 AND source_record_id = ?2 AND target_record_id = ?3",
                        params![inv_field_id, old_tgt_id, source_record_id],
                    )?;
                    mirror_inv_record_ids.insert(old_tgt_id);
                }
                affected.insert(old_tgt_uid);
            }
        }
    }

    // Insert or update desired links, enforcing target_max_one (1:1 or 1:N) & syncing inverse.
    for (idx, (tgt_id, tgt_uid)) in resolved_targets.iter().enumerate() {
        if def.cardinality.target_max_one() {
            let existing_owners: Vec<(i64, String)> = {
                let mut stmt = tx.prepare(
                    "SELECT source_record_id, source_record_uid FROM tbl_relation_links
                     WHERE relation_field_id = ?1 AND target_record_id = ?2 AND stale_flag = 0
                       AND source_record_id != ?3",
                )?;
                let rows = stmt
                    .query_map(
                        params![def.relation_field_id, tgt_id, source_record_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )?
                    .collect::<Result<Vec<_>, _>>()?;
                drop(stmt);
                rows
            };

            if !existing_owners.is_empty() {
                if !allow_transfer_on_target_max_one {
                    return Err(RelationError::CardinalityViolation(
                        "table.relation.target_already_linked".to_owned(),
                    ));
                }
                // Atomic transfer: disconnect target from previous owner(s) on both sides.
                for (prev_src_id, prev_src_uid) in existing_owners {
                    tx.execute(
                        "DELETE FROM tbl_relation_links
                         WHERE relation_field_id = ?1 AND source_record_id = ?2 AND target_record_id = ?3",
                        params![def.relation_field_id, prev_src_id, tgt_id],
                    )?;
                    mirror_src_record_ids.insert(prev_src_id);
                    if let Some(inv_field_id) = def.inverse_field_id {
                        tx.execute(
                            "DELETE FROM tbl_relation_links
                             WHERE relation_field_id = ?1 AND source_record_id = ?2 AND target_record_id = ?3",
                            params![inv_field_id, tgt_id, prev_src_id],
                        )?;
                    }
                    affected.insert(prev_src_uid);
                }
            }
        }

        tx.execute(
            "INSERT INTO tbl_relation_links
                (project_id, relation_field_id, relation_field_uid,
                 source_table_id, source_record_id, source_record_uid,
                 target_table_id, target_record_id, target_record_uid,
                 stale_flag, stale_reason, position, created_by_uid, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, '', ?10, ?11, ?12, ?12)
             ON CONFLICT(relation_field_id, source_record_id, target_record_id)
             DO UPDATE SET stale_flag = 0, stale_reason = '', position = excluded.position, updated_at_ms = excluded.updated_at_ms",
            params![
                project_id,
                def.relation_field_id,
                def.relation_field_uid,
                def.source_table_id,
                source_record_id,
                source_record_uid,
                def.target_table_id,
                tgt_id,
                tgt_uid,
                idx as i64,
                actor_uid,
                now,
            ],
        )?;

        if let (Some(inv_field_id), Some(inv_field_uid)) =
            (def.inverse_field_id, def.inverse_field_uid.as_deref())
        {
            tx.execute(
                "INSERT INTO tbl_relation_links
                    (project_id, relation_field_id, relation_field_uid,
                     source_table_id, source_record_id, source_record_uid,
                     target_table_id, target_record_id, target_record_uid,
                     stale_flag, stale_reason, position, created_by_uid, created_at_ms, updated_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, '', 0, ?10, ?11, ?11)
                 ON CONFLICT(relation_field_id, source_record_id, target_record_id)
                 DO UPDATE SET stale_flag = 0, stale_reason = '', updated_at_ms = excluded.updated_at_ms",
                params![
                    project_id,
                    inv_field_id,
                    inv_field_uid,
                    def.target_table_id,
                    tgt_id,
                    tgt_uid,
                    def.source_table_id,
                    source_record_id,
                    source_record_uid,
                    actor_uid,
                    now,
                ],
            )?;
            mirror_inv_record_ids.insert(*tgt_id);
        }

        affected.insert(tgt_uid.clone());
    }

    let src_recalc_ids: Vec<i64> = mirror_src_record_ids.iter().copied().collect();
    for rec_id in mirror_src_record_ids {
        sync_relation_values_json_in_tx(
            &tx,
            def.relation_field_id,
            &def.relation_field_uid,
            rec_id,
        )?;
    }
    let inv_recalc_ids: Vec<i64> = mirror_inv_record_ids.iter().copied().collect();
    if let (Some(inv_field_id), Some(inv_field_uid)) =
        (def.inverse_field_id, def.inverse_field_uid.as_deref())
    {
        for rec_id in mirror_inv_record_ids {
            sync_relation_values_json_in_tx(&tx, inv_field_id, inv_field_uid, rec_id)?;
        }
    }

    if !src_recalc_ids.is_empty() {
        crate::table_formula::recalc_downstream_formulas_in_tx(
            &tx,
            project_id,
            def.source_table_id,
            std::slice::from_ref(&def.relation_field_uid),
            Some(&src_recalc_ids),
            false,
            now,
        )
        .map_err(|e| RelationError::Conflict(e.to_string()))?;
    }
    if let Some(inv_field_uid) = def.inverse_field_uid.as_deref()
        && !inv_recalc_ids.is_empty()
    {
        let inv_uid_owned = inv_field_uid.to_owned();
        crate::table_formula::recalc_downstream_formulas_in_tx(
            &tx,
            project_id,
            def.target_table_id,
            std::slice::from_ref(&inv_uid_owned),
            Some(&inv_recalc_ids),
            false,
            now,
        )
        .map_err(|e| RelationError::Conflict(e.to_string()))?;
    }

    let active_target_uids: Vec<String> = {
        let mut stmt = tx.prepare(
            "SELECT target_record_uid FROM tbl_relation_links
             WHERE relation_field_id = ?1 AND source_record_id = ?2 AND stale_flag = 0
             ORDER BY position ASC, id ASC",
        )?;
        let rows = stmt
            .query_map(params![def.relation_field_id, source_record_id], |r| {
                r.get(0)
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);
        rows
    };

    tx.commit()?;

    Ok(LinkMutationReceipt {
        relation_field_uid: def.relation_field_uid,
        source_record_uid: source_record_uid.to_owned(),
        active_target_uids,
        affected_record_uids: affected.into_iter().collect(),
    })
}

pub fn unlink_records_tx(
    conn: &mut Connection,
    project_uid: &str,
    relation_field_uid: &str,
    source_record_uid: &str,
    target_record_uids: &[String],
    now: i64,
) -> Result<LinkMutationReceipt, RelationError> {
    unlink_records_tx_scoped(
        conn,
        project_uid,
        None,
        relation_field_uid,
        source_record_uid,
        target_record_uids,
        now,
    )
}

fn unlink_records_tx_scoped(
    conn: &mut Connection,
    project_uid: &str,
    expected_source_table_uid: Option<&str>,
    relation_field_uid: &str,
    source_record_uid: &str,
    target_record_uids: &[String],
    now: i64,
) -> Result<LinkMutationReceipt, RelationError> {
    let tx = conn.transaction()?;
    let project_id = resolve_project_id(&tx, project_uid)?;
    let def = load_relation_def(
        &tx,
        project_id,
        expected_source_table_uid,
        relation_field_uid,
    )?;

    let source_record_id: i64 = tx
        .query_row(
            "SELECT id FROM tbl_records WHERE table_id = ?1 AND record_uid = ?2",
            params![def.source_table_id, source_record_uid],
            |r| r.get(0),
        )
        .optional()?
        .ok_or_else(|| RelationError::NotFound("table.record.source_not_found".to_owned()))?;

    let mut affected: BTreeSet<String> = BTreeSet::new();
    affected.insert(source_record_uid.to_owned());
    let mut mirror_inv_record_ids: HashSet<i64> = HashSet::new();

    if target_record_uids.is_empty() {
        // Unlink ALL links for this (relation_field, source_record) and keep inverse consistent.
        let all_links: Vec<(i64, String)> = {
            let mut stmt = tx.prepare(
                "SELECT target_record_id, target_record_uid FROM tbl_relation_links
                 WHERE relation_field_id = ?1 AND source_record_id = ?2",
            )?;
            let rows = stmt
                .query_map(params![def.relation_field_id, source_record_id], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            drop(stmt);
            rows
        };
        for (tgt_id, tgt_uid) in all_links {
            tx.execute(
                "DELETE FROM tbl_relation_links
                 WHERE relation_field_id = ?1 AND source_record_id = ?2 AND target_record_id = ?3",
                params![def.relation_field_id, source_record_id, tgt_id],
            )?;
            if let Some(inv_field_id) = def.inverse_field_id {
                tx.execute(
                    "DELETE FROM tbl_relation_links
                     WHERE relation_field_id = ?1 AND source_record_id = ?2 AND target_record_id = ?3",
                    params![inv_field_id, tgt_id, source_record_id],
                )?;
                mirror_inv_record_ids.insert(tgt_id);
            }
            affected.insert(tgt_uid);
        }
    } else {
        for tgt_uid in target_record_uids {
            let tgt_id: Option<i64> = tx
                .query_row(
                    "SELECT target_record_id FROM tbl_relation_links
                     WHERE relation_field_id = ?1 AND source_record_id = ?2 AND target_record_uid = ?3",
                    params![def.relation_field_id, source_record_id, tgt_uid],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(tgt_id) = tgt_id {
                tx.execute(
                    "DELETE FROM tbl_relation_links
                     WHERE relation_field_id = ?1 AND source_record_id = ?2 AND target_record_id = ?3",
                    params![def.relation_field_id, source_record_id, tgt_id],
                )?;
                if let Some(inv_field_id) = def.inverse_field_id {
                    tx.execute(
                        "DELETE FROM tbl_relation_links
                         WHERE relation_field_id = ?1 AND source_record_id = ?2 AND target_record_id = ?3",
                        params![inv_field_id, tgt_id, source_record_id],
                    )?;
                    mirror_inv_record_ids.insert(tgt_id);
                }
                affected.insert(tgt_uid.clone());
            }
        }
    }

    sync_relation_values_json_in_tx(
        &tx,
        def.relation_field_id,
        &def.relation_field_uid,
        source_record_id,
    )?;
    let inv_recalc_ids: Vec<i64> = mirror_inv_record_ids.iter().copied().collect();
    if let (Some(inv_field_id), Some(inv_field_uid)) =
        (def.inverse_field_id, def.inverse_field_uid.as_deref())
    {
        for rec_id in mirror_inv_record_ids {
            sync_relation_values_json_in_tx(&tx, inv_field_id, inv_field_uid, rec_id)?;
        }
    }

    crate::table_formula::recalc_downstream_formulas_in_tx(
        &tx,
        project_id,
        def.source_table_id,
        std::slice::from_ref(&def.relation_field_uid),
        Some(&[source_record_id]),
        false,
        now,
    )
    .map_err(|e| RelationError::Conflict(e.to_string()))?;
    if let Some(inv_field_uid) = def.inverse_field_uid.as_deref()
        && !inv_recalc_ids.is_empty()
    {
        let inv_uid_owned = inv_field_uid.to_owned();
        crate::table_formula::recalc_downstream_formulas_in_tx(
            &tx,
            project_id,
            def.target_table_id,
            std::slice::from_ref(&inv_uid_owned),
            Some(&inv_recalc_ids),
            false,
            now,
        )
        .map_err(|e| RelationError::Conflict(e.to_string()))?;
    }

    let active_target_uids: Vec<String> = {
        let mut stmt = tx.prepare(
            "SELECT target_record_uid FROM tbl_relation_links
             WHERE relation_field_id = ?1 AND source_record_id = ?2 AND stale_flag = 0
             ORDER BY position ASC, id ASC",
        )?;
        let rows = stmt
            .query_map(params![def.relation_field_id, source_record_id], |r| {
                r.get(0)
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);
        rows
    };

    tx.commit()?;

    Ok(LinkMutationReceipt {
        relation_field_uid: def.relation_field_uid,
        source_record_uid: source_record_uid.to_owned(),
        active_target_uids,
        affected_record_uids: affected.into_iter().collect(),
    })
}

/// T075: Preserve source link and mark stale when target record is soft-deleted.
/// Executes directly on the caller's active SQLite transaction (`&tx`).
pub fn mark_links_stale_on_soft_delete_tx(
    conn: &Connection,
    deleted_record_uid: &str,
    now: i64,
) -> Result<usize, RelationError> {
    let affected_sources: Vec<(i64, String, i64)> = {
        let mut stmt = conn.prepare(
            "SELECT DISTINCT relation_field_id, relation_field_uid, source_record_id
             FROM tbl_relation_links
             WHERE (target_record_uid = ?1 OR source_record_uid = ?1) AND stale_flag = 0",
        )?;
        let rows = stmt
            .query_map([deleted_record_uid], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);
        rows
    };

    let updated_targets = conn.execute(
        "UPDATE tbl_relation_links
         SET stale_flag = 1, stale_reason = 'target_deleted', updated_at_ms = ?1
         WHERE target_record_uid = ?2 AND stale_flag = 0",
        params![now, deleted_record_uid],
    )?;
    // Also mark outbound links from the deleted record as stale so they don't count in active queries.
    let updated_sources = conn.execute(
        "UPDATE tbl_relation_links
         SET stale_flag = 1, stale_reason = 'source_deleted', updated_at_ms = ?1
         WHERE source_record_uid = ?2 AND stale_flag = 0",
        params![now, deleted_record_uid],
    )?;

    for (field_id, field_uid, src_rec_id) in affected_sources {
        sync_relation_values_json_in_tx(conn, field_id, &field_uid, src_rec_id)?;
    }

    Ok(updated_targets + updated_sources)
}

/// T075: Automatically reconnect preserved links by stable `record_uid` when record is restored.
/// Enforces no duplicate rows and re-validates that the opposite endpoint is also not deleted.
/// Executes directly on the caller's active SQLite transaction (`&tx`).
pub fn reconnect_links_on_restore_tx(
    conn: &Connection,
    restored_record_uid: &str,
    now: i64,
) -> Result<usize, RelationError> {
    let candidates: Vec<(i64, i64, String, i64, i64, String)> = {
        let mut stmt = conn.prepare(
            "SELECT l.id, l.relation_field_id, l.relation_field_uid,
                    l.source_record_id, l.target_record_id, d.cardinality
             FROM tbl_relation_links l
             JOIN tbl_relation_defs d ON d.relation_field_id = l.relation_field_id
             WHERE (l.target_record_uid = ?1 OR l.source_record_uid = ?1)
               AND l.stale_flag = 1
               AND EXISTS (
                   SELECT 1 FROM tbl_records s WHERE s.id = l.source_record_id AND s.deleted_at_ms IS NULL
               )
               AND EXISTS (
                   SELECT 1 FROM tbl_records t WHERE t.id = l.target_record_id AND t.deleted_at_ms IS NULL
               )
             ORDER BY l.id ASC",
        )?;
        let rows = stmt
            .query_map([restored_record_uid], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);
        rows
    };

    let mut reconnected = 0usize;
    let mut affected_sources: Vec<(i64, String, i64)> = Vec::new();
    let mut seen_sources: HashSet<(i64, i64)> = HashSet::new();

    for (link_id, field_id, field_uid, src_rec_id, tgt_rec_id, card_str) in candidates {
        let card = Cardinality::from_str(&card_str)?;
        let source_conflict = if card.source_max_one() {
            let cnt: i64 = conn.query_row(
                "SELECT COUNT(1) FROM tbl_relation_links
                 WHERE relation_field_id = ?1 AND source_record_id = ?2 AND stale_flag = 0 AND id != ?3",
                params![field_id, src_rec_id, link_id],
                |r| r.get(0),
            )?;
            cnt > 0
        } else {
            false
        };
        let target_conflict = if card.target_max_one() {
            let cnt: i64 = conn.query_row(
                "SELECT COUNT(1) FROM tbl_relation_links
                 WHERE relation_field_id = ?1 AND target_record_id = ?2 AND stale_flag = 0 AND id != ?3",
                params![field_id, tgt_rec_id, link_id],
                |r| r.get(0),
            )?;
            cnt > 0
        } else {
            false
        };

        if source_conflict || target_conflict {
            conn.execute(
                "UPDATE tbl_relation_links
                 SET stale_flag = 1, stale_reason = 'cardinality_conflict', updated_at_ms = ?1
                 WHERE id = ?2",
                params![now, link_id],
            )?;
            continue;
        }

        conn.execute(
            "UPDATE tbl_relation_links
             SET stale_flag = 0, stale_reason = '', updated_at_ms = ?1
             WHERE id = ?2",
            params![now, link_id],
        )?;
        reconnected += 1;
        if seen_sources.insert((field_id, src_rec_id)) {
            affected_sources.push((field_id, field_uid, src_rec_id));
        }
    }

    for (field_id, field_uid, src_rec_id) in affected_sources {
        sync_relation_values_json_in_tx(conn, field_id, &field_uid, src_rec_id)?;
    }

    Ok(reconnected)
}

// ============================================================================
// Sensitive-Field Policy Resolution (PRD §3.2, T064, T076, T079)
// ============================================================================

fn evaluate_t064_sensitive_policy(
    field_uid: &str,
    cfg: &Value,
    policy: &SensitiveColumnPolicy,
    viewer: &ViewerFieldContext,
) -> FieldPolicy {
    let field_shell = FieldDef {
        field_uid: field_uid.to_owned(),
        name: String::new(),
        field_type: "text".to_owned(),
        description: String::new(),
        position: 0,
        is_primary: false,
        is_required: false,
        is_unique: false,
        is_indexed: false,
        default_value: None,
        config: cfg.clone(),
        created_at_ms: 0,
        updated_at_ms: 0,
    };
    let subject_kind = if viewer.is_agent {
        SubjectKind::Agent
    } else if viewer.channel == Channel::AiModelOutbound && viewer.subject_uid.is_none() {
        SubjectKind::Model
    } else {
        SubjectKind::Human
    };
    let make_ctx = |ch: FieldAccessChannel| FieldAccessContext {
        subject_uid: viewer.subject_uid.clone().unwrap_or_default(),
        subject_kind,
        project_role: viewer.project_role.clone(),
        team_role: viewer.team_role.clone(),
        channel: ch,
    };
    let export_ch = if viewer.access_channel == Some(FieldAccessChannel::Outbound) {
        FieldAccessChannel::Outbound
    } else {
        FieldAccessChannel::Export
    };
    FieldPolicy {
        sensitive: true,
        can_read: can_access_sensitive_field(&field_shell, &make_ctx(FieldAccessChannel::View)),
        can_edit: can_access_sensitive_field(&field_shell, &make_ctx(FieldAccessChannel::Edit)),
        can_export: can_access_sensitive_field(&field_shell, &make_ctx(export_ch)),
        can_send_to_model: policy.allow_model
            && can_access_sensitive_field(&field_shell, &make_ctx(FieldAccessChannel::Model)),
        visible_to_agent: can_access_sensitive_field(
            &field_shell,
            &make_ctx(FieldAccessChannel::Agent),
        ),
    }
}

fn resolve_field_policy(
    conn: &Connection,
    field_uid: &str,
    viewer: &ViewerFieldContext,
) -> Result<FieldPolicy, RelationError> {
    if let Some(override_pol) = viewer.field_policies.get(field_uid) {
        return Ok(override_pol.clone());
    }
    let config_json: Option<String> = conn
        .query_row(
            "SELECT config_json FROM tbl_fields WHERE field_uid = ?1 AND deleted_at_ms IS NULL",
            [field_uid],
            |r| r.get(0),
        )
        .optional()?;
    let Some(cfg_str) = config_json else {
        return Ok(FieldPolicy::restricted_sensitive());
    };
    let cfg: Value = serde_json::from_str(&cfg_str).unwrap_or_else(|_| Value::Object(Map::new()));

    // 1. Check T064 canonical `sensitive_policy` object (`table_fields::SensitiveColumnPolicy`).
    if let Some(sp_val) = cfg.get("sensitive_policy")
        && let Ok(sp) = serde_json::from_value::<SensitiveColumnPolicy>(sp_val.clone())
        && sp.enabled
    {
        return Ok(evaluate_t064_sensitive_policy(field_uid, &cfg, &sp, viewer));
    }

    // 2. Fallback to legacy/draft `sensitivity` object.
    let sens = cfg.get("sensitivity");
    let is_sensitive = sens
        .and_then(|s| s.get("sensitive"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if is_sensitive {
        if viewer.allow_sensitive_read
            && !viewer.is_agent
            && viewer.channel != Channel::AiModelOutbound
        {
            return Ok(FieldPolicy {
                sensitive: true,
                can_read: true,
                can_edit: true,
                can_export: true,
                can_send_to_model: sens
                    .and_then(|s| s.get("can_send_to_model"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                visible_to_agent: sens
                    .and_then(|s| s.get("visible_to_agent"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            });
        }
        return Ok(FieldPolicy {
            sensitive: true,
            can_read: sens
                .and_then(|s| s.get("can_read"))
                .and_then(Value::as_bool)
                .unwrap_or(false),
            can_edit: sens
                .and_then(|s| s.get("can_edit"))
                .and_then(Value::as_bool)
                .unwrap_or(false),
            can_export: sens
                .and_then(|s| s.get("can_export"))
                .and_then(Value::as_bool)
                .unwrap_or(false),
            can_send_to_model: sens
                .and_then(|s| s.get("can_send_to_model"))
                .and_then(Value::as_bool)
                .unwrap_or(false),
            visible_to_agent: sens
                .and_then(|s| s.get("visible_to_agent"))
                .and_then(Value::as_bool)
                .unwrap_or(false),
        });
    }

    // 3. Fallback to shorthand top-level `"sensitive": true` (used in table_views.rs).
    if cfg
        .get("sensitive")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        let is_agent_visible = cfg
            .get("agent_visible")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let is_model_allowed = cfg
            .get("model_allowed")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let is_outbound_allowed = cfg
            .get("allow_outbound")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let is_admin = viewer.allow_sensitive_read
            || viewer.project_role.as_deref() == Some("project_admin")
            || matches!(
                viewer.team_role.as_deref(),
                Some("root_admin" | "team_owner" | "team_admin")
            );
        let role_in = |key: &str| -> bool {
            cfg.get(key).and_then(Value::as_array).is_some_and(|arr| {
                arr.iter().filter_map(Value::as_str).any(|r| {
                    viewer.project_role.as_deref() == Some(r)
                        || viewer.team_role.as_deref() == Some(r)
                        || (matches!(
                            viewer.team_role.as_deref(),
                            Some("root_admin" | "team_owner")
                        ) && matches!(r, "root_admin" | "team_owner" | "team_admin"))
                })
            })
        };
        let can_read = !viewer.is_agent && (is_admin || role_in("view_roles"));
        let can_edit = !viewer.is_agent && (is_admin || role_in("edit_roles"));
        let can_export_base = !viewer.is_agent && (is_admin || role_in("export_roles"));
        let can_export = if viewer.access_channel == Some(FieldAccessChannel::Outbound) {
            is_outbound_allowed && can_export_base
        } else {
            can_export_base
        };
        return Ok(FieldPolicy {
            sensitive: true,
            can_read,
            can_edit,
            can_export,
            can_send_to_model: is_model_allowed && can_read,
            visible_to_agent: is_agent_visible,
        });
    }

    Ok(FieldPolicy::ordinary())
}

fn is_field_permitted(viewer: &ViewerFieldContext, policy: &FieldPolicy) -> bool {
    if (viewer.is_agent || viewer.access_channel == Some(FieldAccessChannel::Agent))
        && !policy.visible_to_agent
    {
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

pub(crate) fn is_field_config_sensitive(cfg: &Value) -> bool {
    if let Some(sp_val) = cfg.get("sensitive_policy")
        && let Ok(sp) = serde_json::from_value::<SensitiveColumnPolicy>(sp_val.clone())
        && sp.enabled
    {
        return true;
    }
    if cfg
        .get("sensitivity")
        .and_then(|s| s.get("sensitive"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return true;
    }
    cfg.get("sensitive")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

pub(crate) fn is_field_readable_by_viewer(
    conn: &Connection,
    field_uid: &str,
    viewer: &ViewerFieldContext,
) -> Result<bool, RelationError> {
    let policy = resolve_field_policy(conn, field_uid, viewer)?;
    Ok(is_field_permitted(viewer, &policy))
}

pub fn list_record_links_tx(
    conn: &Connection,
    project_uid: &str,
    relation_field_uid: &str,
    source_record_uid: &str,
    viewer: &ViewerFieldContext,
) -> Result<Vec<LinkedRecordView>, RelationError> {
    list_record_links_tx_scoped(
        conn,
        project_uid,
        None,
        relation_field_uid,
        source_record_uid,
        viewer,
    )
}

fn list_record_links_tx_scoped(
    conn: &Connection,
    project_uid: &str,
    expected_source_table_uid: Option<&str>,
    relation_field_uid: &str,
    source_record_uid: &str,
    viewer: &ViewerFieldContext,
) -> Result<Vec<LinkedRecordView>, RelationError> {
    let project_id = resolve_project_id(conn, project_uid)?;
    let def = load_relation_def(
        conn,
        project_id,
        expected_source_table_uid,
        relation_field_uid,
    )?;

    // Verify source record belongs to def.source_table_id.
    let src_exists: Option<i64> = conn
        .query_row(
            "SELECT id FROM tbl_records WHERE table_id = ?1 AND record_uid = ?2",
            params![def.source_table_id, source_record_uid],
            |r| r.get(0),
        )
        .optional()?;
    if src_exists.is_none() {
        return Err(RelationError::NotFound(
            "table.record.source_not_found".to_owned(),
        ));
    }

    let rel_policy = resolve_field_policy(conn, relation_field_uid, viewer)?;
    if !is_field_permitted(viewer, &rel_policy) {
        return Ok(Vec::new());
    }

    let (primary_field_uid, target_table_deleted_at_ms): (String, Option<i64>) = conn.query_row(
        "SELECT primary_field_uid, deleted_at_ms FROM tbl_tables WHERE id = ?1",
        [def.target_table_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let primary_permitted = if primary_field_uid.is_empty() {
        false
    } else {
        let p = resolve_field_policy(conn, &primary_field_uid, viewer)?;
        is_field_permitted(viewer, &p)
    };

    let mut stmt = conn.prepare(
        "SELECT l.target_record_uid, l.stale_flag, l.stale_reason, l.position,
                r.values_json, r.deleted_at_ms
         FROM tbl_relation_links l
         LEFT JOIN tbl_records r ON r.id = l.target_record_id
         WHERE l.relation_field_id = ?1 AND l.source_record_uid = ?2
         ORDER BY l.position ASC, l.id ASC",
    )?;

    let rows = stmt
        .query_map(params![def.relation_field_id, source_record_uid], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)? != 0,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, Option<i64>>(5)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;

    let mut out = Vec::with_capacity(rows.len());
    for (tgt_uid, stale_flag, stale_reason, position, values_json, deleted_at_ms) in rows {
        let is_stale =
            stale_flag || deleted_at_ms.is_some() || target_table_deleted_at_ms.is_some();
        // NEVER leak display_label when stale/deleted or primary field is restricted!
        let display_label = if is_stale || !primary_permitted {
            None
        } else {
            values_json.and_then(|vj| {
                serde_json::from_str::<Map<String, Value>>(&vj)
                    .ok()
                    .and_then(|m| m.get(&primary_field_uid).cloned())
                    .and_then(value_to_display_string)
            })
        };
        out.push(LinkedRecordView {
            target_record_uid: tgt_uid,
            target_table_uid: def.target_table_uid.clone(),
            display_label,
            stale: is_stale,
            stale_reason: if is_stale && stale_reason.is_empty() {
                "target_deleted".to_owned()
            } else {
                stale_reason
            },
            position,
        });
    }
    Ok(out)
}

fn value_to_display_string(v: Value) -> Option<String> {
    match v {
        Value::Null => None,
        Value::String(s) => Some(s),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Object(ref map) => {
            if let (Some(amt), Some(cur)) = (map.get("amount"), map.get("currency")) {
                Some(format!("{} {}", cur.as_str().unwrap_or(""), amt))
            } else {
                Some(v.to_string())
            }
        }
        other => Some(other.to_string()),
    }
}

// ============================================================================
// T076: Lookup & Rollup Evaluation
// ============================================================================

struct TargetFieldMeta {
    field_id: i64,
    field_type: String,
    default_currency: Option<String>,
}

fn load_target_field_meta(
    conn: &Connection,
    table_id: i64,
    field_uid: &str,
) -> Result<TargetFieldMeta, RelationError> {
    let row: Option<(i64, String, String)> = conn
        .query_row(
            "SELECT id, field_type, config_json FROM tbl_fields
             WHERE table_id = ?1 AND field_uid = ?2 AND deleted_at_ms IS NULL",
            params![table_id, field_uid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((field_id, field_type, cfg_json)) = row else {
        return Err(RelationError::NotFound(
            "table.lookup.target_field_not_found".to_owned(),
        ));
    };
    let cfg: Value = serde_json::from_str(&cfg_json).unwrap_or_else(|_| Value::Object(Map::new()));
    let default_currency = cfg
        .get("currency")
        .or_else(|| cfg.get("default_currency"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    Ok(TargetFieldMeta {
        field_id,
        field_type,
        default_currency,
    })
}

fn load_active_linked_target_values(
    conn: &Connection,
    relation_field_id: i64,
    source_record_uid: &str,
    target_field_uid: Option<&str>,
    target_meta: Option<&TargetFieldMeta>,
) -> Result<(Vec<Value>, usize), RelationError> {
    let mut stmt = conn.prepare(
        "SELECT l.stale_flag, COALESCE(r.deleted_at_ms, t.deleted_at_ms), r.values_json, l.target_record_id
         FROM tbl_relation_links l
         LEFT JOIN tbl_records r ON r.id = l.target_record_id
         LEFT JOIN tbl_tables t ON t.id = r.table_id
         WHERE l.relation_field_id = ?1 AND l.source_record_uid = ?2
         ORDER BY l.position ASC, l.id ASC",
    )?;
    let rows = stmt
        .query_map(params![relation_field_id, source_record_uid], |r| {
            Ok((
                r.get::<_, i64>(0)? != 0,
                r.get::<_, Option<i64>>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;

    let is_formula_target = target_meta.is_some_and(|m| m.field_type == "formula");
    let mut values = Vec::new();
    let mut stale_count = 0usize;
    for (stale_flag, deleted_at, values_json, target_record_id) in rows {
        if stale_flag || deleted_at.is_some() {
            stale_count += 1;
            continue;
        }
        match target_field_uid {
            Some(tf_uid) => {
                if is_formula_target && let Some(meta) = target_meta {
                    let val = crate::table_formula::read_computed_cell_guarded(
                        conn,
                        meta.field_id,
                        target_record_id,
                        true,
                    )?
                    .filter(|c| c.status == "ok")
                    .map(|c| c.value)
                    .unwrap_or(Value::Null);
                    values.push(val);
                } else {
                    let val = values_json
                        .and_then(|vj| serde_json::from_str::<Map<String, Value>>(&vj).ok())
                        .and_then(|m| m.get(tf_uid).cloned())
                        .unwrap_or(Value::Null);
                    values.push(val);
                }
            }
            None => values.push(Value::Bool(true)),
        }
    }
    Ok((values, stale_count))
}

pub fn evaluate_lookup_tx(
    conn: &Connection,
    project_uid: &str,
    source_record_uid: &str,
    config: &LookupConfig,
    viewer: &ViewerFieldContext,
) -> Result<DerivedFieldResult, RelationError> {
    let project_id = resolve_project_id(conn, project_uid)?;
    let def = load_relation_def(conn, project_id, None, &config.relation_field_uid)?;

    // Check sensitivity on BOTH the relation field AND the target field (including transitive deps)!
    let rel_policy = resolve_field_policy(conn, &config.relation_field_uid, viewer)?;
    if !is_field_permitted(viewer, &rel_policy) {
        return Ok(DerivedFieldResult::Redacted {
            reason: "sensitive_relation_restricted".to_owned(),
        });
    }
    let meta = load_target_field_meta(conn, def.target_table_id, &config.target_field_uid)?;
    let tgt_policy = resolve_field_policy(conn, &config.target_field_uid, viewer)?;
    if !is_field_permitted(viewer, &tgt_policy)
        || !crate::table_formula::viewer_can_read_transitive_deps_in_conn(
            conn,
            project_id,
            &config.target_field_uid,
            viewer,
        )?
    {
        return Ok(DerivedFieldResult::Redacted {
            reason: "sensitive_source_restricted".to_owned(),
        });
    }

    let (values, stale_link_count) = load_active_linked_target_values(
        conn,
        def.relation_field_id,
        source_record_uid,
        Some(&config.target_field_uid),
        Some(&meta),
    )?;

    Ok(DerivedFieldResult::LookupValues {
        values,
        stale_link_count,
    })
}

fn extract_decimal_and_currency(
    v: &Value,
    default_currency: Option<&str>,
    is_currency_field: bool,
) -> Result<Option<(ExactDec, Option<String>)>, DerivedFieldResult> {
    match v {
        Value::Null => Ok(None),
        Value::Number(n) => {
            let dec = ExactDec::parse(&n.to_string()).ok_or_else(|| DerivedFieldResult::Error {
                code: "rollup.invalid_number".to_owned(),
                detail: format!("invalid number value: {n}"),
            })?;
            let cur = if is_currency_field {
                default_currency.map(str::to_owned)
            } else {
                None
            };
            Ok(Some((dec, cur)))
        }
        Value::String(s) => {
            if s.trim().is_empty() {
                return Ok(None);
            }
            let dec = ExactDec::parse(s).ok_or_else(|| DerivedFieldResult::Error {
                code: "rollup.invalid_number".to_owned(),
                detail: format!("cannot parse decimal '{s}'"),
            })?;
            let cur = if is_currency_field {
                default_currency.map(str::to_owned)
            } else {
                None
            };
            Ok(Some((dec, cur)))
        }
        Value::Object(map) => {
            let amt_val = map.get("amount").ok_or_else(|| DerivedFieldResult::Error {
                code: "rollup.invalid_currency_object".to_owned(),
                detail: "currency object missing 'amount'".to_owned(),
            })?;
            let amt_str = match amt_val {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                _ => {
                    return Err(DerivedFieldResult::Error {
                        code: "rollup.invalid_currency_amount".to_owned(),
                        detail: "currency amount must be string or number".to_owned(),
                    });
                }
            };
            let dec = ExactDec::parse(&amt_str).ok_or_else(|| DerivedFieldResult::Error {
                code: "rollup.invalid_currency_amount".to_owned(),
                detail: format!("invalid currency amount '{amt_str}'"),
            })?;
            let cur = map
                .get("currency")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| default_currency.map(str::to_owned));
            Ok(Some((dec, cur)))
        }
        other => Err(DerivedFieldResult::Error {
            code: "rollup.type_mismatch".to_owned(),
            detail: format!("expected numeric or currency value, got {other}"),
        }),
    }
}

pub fn evaluate_rollup_tx(
    conn: &Connection,
    project_uid: &str,
    source_record_uid: &str,
    config: &RollupConfig,
    viewer: &ViewerFieldContext,
) -> Result<DerivedFieldResult, RelationError> {
    let project_id = resolve_project_id(conn, project_uid)?;
    let def = load_relation_def(conn, project_id, None, &config.relation_field_uid)?;

    // 1. Sensitive guard on relation field.
    let rel_policy = resolve_field_policy(conn, &config.relation_field_uid, viewer)?;
    if !is_field_permitted(viewer, &rel_policy) {
        return Ok(DerivedFieldResult::Redacted {
            reason: "sensitive_relation_restricted".to_owned(),
        });
    }

    // 2. Sensitive guard on target field + transitive dependencies (blocks even count/count_unique when target or its upstream deps are sensitive!).
    let target_meta = if let Some(ref tf_uid) = config.target_field_uid {
        let meta = load_target_field_meta(conn, def.target_table_id, tf_uid)?;
        let tgt_policy = resolve_field_policy(conn, tf_uid, viewer)?;
        if !is_field_permitted(viewer, &tgt_policy)
            || !crate::table_formula::viewer_can_read_transitive_deps_in_conn(
                conn, project_id, tf_uid, viewer,
            )?
        {
            return Ok(DerivedFieldResult::Redacted {
                reason: "sensitive_source_restricted".to_owned(),
            });
        }
        Some(meta)
    } else {
        if config.op != RollupOp::Count {
            return Err(RelationError::Validation(
                "table.rollup.target_field_required".to_owned(),
            ));
        }
        None
    };

    let (raw_values, _stale) = load_active_linked_target_values(
        conn,
        def.relation_field_id,
        source_record_uid,
        config.target_field_uid.as_deref(),
        target_meta.as_ref(),
    )?;

    match config.op {
        RollupOp::Count => {
            let cnt = if config.target_field_uid.is_some() {
                raw_values.iter().filter(|v| !v.is_null()).count() as i64
            } else {
                raw_values.len() as i64
            };
            Ok(DerivedFieldResult::Integer { value: cnt })
        }
        RollupOp::CountUnique => {
            let mut uniq: HashSet<String> = HashSet::new();
            for v in &raw_values {
                if !v.is_null() {
                    uniq.insert(v.to_string());
                }
            }
            Ok(DerivedFieldResult::Integer {
                value: uniq.len() as i64,
            })
        }
        RollupOp::Sum | RollupOp::Avg | RollupOp::Min | RollupOp::Max => {
            let meta = target_meta.as_ref().expect("validated above");
            let is_formula_numeric = meta.field_type == "formula"
                && (matches!(config.op, RollupOp::Sum | RollupOp::Avg)
                    || raw_values.iter().any(|v| {
                        v.is_number() || v.as_object().is_some_and(|m| m.contains_key("amount"))
                    }));
            let is_currency = meta.field_type == "currency"
                || (meta.field_type == "formula"
                    && raw_values
                        .iter()
                        .any(|v| v.as_object().is_some_and(|m| m.contains_key("amount"))));
            let is_numeric = matches!(
                meta.field_type.as_str(),
                "integer" | "decimal" | "currency" | "percent" | "duration"
            ) || is_formula_numeric;

            if !is_numeric && matches!(config.op, RollupOp::Sum | RollupOp::Avg) {
                return Ok(DerivedFieldResult::Error {
                    code: "rollup.non_numeric_field".to_owned(),
                    detail: format!("op {} requires numeric/currency field", config.op.as_str()),
                });
            }

            if !is_numeric {
                // Min / Max over text or date fields
                let non_null: Vec<&Value> = raw_values.iter().filter(|v| !v.is_null()).collect();
                if non_null.is_empty() {
                    return Ok(DerivedFieldResult::Null);
                }
                let mut best = non_null[0];
                for cand in &non_null[1..] {
                    let cmp = match (cand.as_str(), best.as_str()) {
                        (Some(a), Some(b)) => a.cmp(b),
                        _ => cand.to_string().cmp(&best.to_string()),
                    };
                    let replace = match config.op {
                        RollupOp::Min => cmp.is_lt(),
                        RollupOp::Max => cmp.is_gt(),
                        _ => false,
                    };
                    if replace {
                        best = cand;
                    }
                }
                return Ok(DerivedFieldResult::Scalar {
                    value: best.clone(),
                });
            }

            let mut parsed: Vec<ExactDec> = Vec::new();
            let mut active_currency: Option<String> = None;

            for v in &raw_values {
                match extract_decimal_and_currency(v, meta.default_currency.as_deref(), is_currency)
                {
                    Ok(None) => continue,
                    Ok(Some((dec, cur))) => {
                        if is_currency || cur.is_some() {
                            match (&active_currency, cur) {
                                (None, Some(c)) => active_currency = Some(c),
                                (Some(existing), Some(c)) if existing != &c => {
                                    // PRD §7.2: Reject mixed currencies when no FX rate is configured!
                                    return Ok(DerivedFieldResult::Error {
                                        code: "currency.mixed_without_fx".to_owned(),
                                        detail: format!(
                                            "cannot aggregate mixed currencies {existing} and {c} without FX rate"
                                        ),
                                    });
                                }
                                _ => {}
                            }
                        }
                        parsed.push(dec);
                    }
                    Err(err_res) => return Ok(err_res),
                }
            }

            if parsed.is_empty() {
                return if config.op == RollupOp::Sum {
                    if let Some(cur) = active_currency.or_else(|| meta.default_currency.clone()) {
                        Ok(DerivedFieldResult::Currency {
                            amount: "0.00".to_owned(),
                            currency: cur,
                        })
                    } else {
                        Ok(DerivedFieldResult::Decimal {
                            value: "0".to_owned(),
                        })
                    }
                } else {
                    Ok(DerivedFieldResult::Null)
                };
            }

            let result_dec = match config.op {
                RollupOp::Sum => {
                    let mut acc = ExactDec::zero(if is_currency { 2 } else { 0 });
                    for d in &parsed {
                        acc = match acc.add(*d) {
                            Some(v) => v,
                            None => {
                                return Ok(DerivedFieldResult::Error {
                                    code: "rollup.overflow".to_owned(),
                                    detail: "decimal overflow in sum".to_owned(),
                                });
                            }
                        };
                    }
                    acc
                }
                RollupOp::Avg => {
                    let mut acc = ExactDec::zero(if is_currency { 2 } else { 0 });
                    for d in &parsed {
                        acc = match acc.add(*d) {
                            Some(v) => v,
                            None => {
                                return Ok(DerivedFieldResult::Error {
                                    code: "rollup.overflow".to_owned(),
                                    detail: "decimal overflow in avg".to_owned(),
                                });
                            }
                        };
                    }
                    let target_scale = config.precision.unwrap_or(if is_currency { 2 } else { 6 });
                    match acc.div_i128(parsed.len() as i128, target_scale) {
                        Some(v) => v,
                        None => {
                            return Ok(DerivedFieldResult::Error {
                                code: "rollup.overflow".to_owned(),
                                detail: "decimal overflow in avg division".to_owned(),
                            });
                        }
                    }
                }
                RollupOp::Min => {
                    let mut best = parsed[0];
                    for d in &parsed[1..] {
                        if d.cmp_exact(best).is_lt() {
                            best = *d;
                        }
                    }
                    best
                }
                RollupOp::Max => {
                    let mut best = parsed[0];
                    for d in &parsed[1..] {
                        if d.cmp_exact(best).is_gt() {
                            best = *d;
                        }
                    }
                    best
                }
                _ => unreachable!(),
            };

            if is_currency {
                let cur = active_currency
                    .or_else(|| meta.default_currency.clone())
                    .unwrap_or_else(|| "USD".to_owned());
                let fixed = result_dec
                    .rescale(config.precision.unwrap_or(2))
                    .unwrap_or(result_dec);
                Ok(DerivedFieldResult::Currency {
                    amount: fixed.format_fixed(),
                    currency: cur,
                })
            } else {
                Ok(DerivedFieldResult::Decimal {
                    value: result_dec.format_trimmed(),
                })
            }
        }
    }
}

// ============================================================================
// T076: Lookup/Rollup Field Validation, Dependency Registration & Materialization
// ============================================================================

#[derive(Debug, Clone)]
pub(crate) struct ResolvedDerivedRelationSpec {
    pub relation_field_id: i64,
    pub relation_field_uid: String,
    pub target_table_id: i64,
    pub target_field_id: Option<i64>,
    pub target_field_uid: Option<String>,
    pub op: Option<RollupOp>,
}

/// Validate `lookup` or `rollup` field config against active same-project `tbl_relation_defs`
/// and target table's active `tbl_fields`. Returns `TableError::Validation` (HTTP 400) if invalid.
pub(crate) fn validate_derived_relation_field_config_tx(
    conn: &Connection,
    project_id: i64,
    table_id: i64,
    field_type: &str,
    config: &Value,
) -> Result<ResolvedDerivedRelationSpec, TableError> {
    let (relation_field_uid, target_field_uid, op) = match field_type {
        "lookup" => {
            let cfg: LookupConfig = serde_json::from_value(config.clone())
                .map_err(|_| TableError::Validation("table.lookup.invalid_config".to_owned()))?;
            let rel_uid = cfg.relation_field_uid.trim().to_owned();
            let tgt_uid = cfg.target_field_uid.trim().to_owned();
            if rel_uid.is_empty() {
                return Err(TableError::Validation(
                    "table.lookup.relation_field_required".to_owned(),
                ));
            }
            if tgt_uid.is_empty() {
                return Err(TableError::Validation(
                    "table.lookup.target_field_required".to_owned(),
                ));
            }
            (rel_uid, Some(tgt_uid), None)
        }
        "rollup" => {
            let cfg: RollupConfig = serde_json::from_value(config.clone())
                .map_err(|_| TableError::Validation("table.rollup.invalid_config".to_owned()))?;
            let rel_uid = cfg.relation_field_uid.trim().to_owned();
            if rel_uid.is_empty() {
                return Err(TableError::Validation(
                    "table.rollup.relation_field_required".to_owned(),
                ));
            }
            let tgt_opt = match cfg.target_field_uid {
                Some(raw) => {
                    let trimmed = raw.trim().to_owned();
                    if trimmed.is_empty() {
                        return Err(TableError::Validation(
                            "table.rollup.target_field_invalid".to_owned(),
                        ));
                    }
                    Some(trimmed)
                }
                None => {
                    if cfg.op != RollupOp::Count {
                        return Err(TableError::Validation(
                            "table.rollup.target_field_required".to_owned(),
                        ));
                    }
                    None
                }
            };
            (rel_uid, tgt_opt, Some(cfg.op))
        }
        _ => {
            return Err(TableError::Validation(
                "table.field.invalid_derived_type".to_owned(),
            ));
        }
    };

    // Verify `relation_field_uid` is an active relation field on `table_id` in `project_id`,
    // and its target table is active in the SAME `project_id`.
    let rel_row: Option<(i64, i64)> = conn
        .query_row(
            "SELECT d.relation_field_id, d.target_table_id
             FROM tbl_relation_defs d
             JOIN tbl_fields f ON f.id = d.relation_field_id
             JOIN tbl_tables tt ON tt.id = d.target_table_id
             WHERE d.relation_field_uid = ?1
               AND d.source_table_id = ?2
               AND d.project_id = ?3
               AND f.deleted_at_ms IS NULL
               AND f.field_type = 'relation'
               AND tt.deleted_at_ms IS NULL
               AND tt.project_id = ?3",
            params![relation_field_uid, table_id, project_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((relation_field_id, target_table_id)) = rel_row else {
        return Err(TableError::Validation(
            "table.relation.invalid_source_relation".to_owned(),
        ));
    };

    let target_field_id = if let Some(ref tf_uid) = target_field_uid {
        let tf_id: Option<i64> = conn
            .query_row(
                "SELECT id FROM tbl_fields
                 WHERE table_id = ?1 AND field_uid = ?2 AND deleted_at_ms IS NULL",
                params![target_table_id, tf_uid],
                |r| r.get(0),
            )
            .optional()?;
        let Some(id) = tf_id else {
            return Err(TableError::Validation(
                "table.lookup.target_field_not_found".to_owned(),
            ));
        };
        Some(id)
    } else {
        None
    };

    Ok(ResolvedDerivedRelationSpec {
        relation_field_id,
        relation_field_uid,
        target_table_id,
        target_field_id,
        target_field_uid,
        op,
    })
}

/// Register Lookup/Rollup dependencies in BOTH V033 `tbl_field_dependencies` and V036 `tbl_formula_deps`
/// for both the relation field on the source table and the target field on the target table.
#[allow(clippy::too_many_arguments)]
pub(crate) fn register_derived_relation_deps_in_tx(
    conn: &Connection,
    project_id: i64,
    table_id: i64,
    table_uid: &str,
    consumer_field_id: i64,
    consumer_field_uid: &str,
    consumer_field_name: &str,
    field_type: &str,
    spec: &ResolvedDerivedRelationSpec,
    now_ms: i64,
) -> Result<(), TableError> {
    let target_table_uid: String = conn
        .query_row(
            "SELECT table_uid FROM tbl_tables WHERE id = ?1",
            [spec.target_table_id],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or_default();
    let detail = json!({
        "source_table_uid": table_uid,
        "target_table_uid": target_table_uid,
        "relation_field_uid": spec.relation_field_uid,
        "target_field_uid": spec.target_field_uid,
        "op": spec.op.map(RollupOp::as_str),
    });

    // 1. Register relation field dependency in V033 `tbl_field_dependencies` & V036 `tbl_formula_deps`.
    register_field_dependency(
        conn,
        table_id,
        &spec.relation_field_uid,
        field_type,
        consumer_field_uid,
        consumer_field_name,
        &detail,
        now_ms,
    )?;
    conn.execute(
        "INSERT INTO tbl_formula_deps
            (project_id, consumer_table_id, consumer_field_id, consumer_field_uid,
             dependency_table_id, dependency_field_id, dependency_field_uid,
             dep_kind, via_relation_field_id, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'relation', NULL, ?8)
         ON CONFLICT(consumer_field_id, dependency_field_id, dep_kind)
         DO UPDATE SET dependency_field_uid = excluded.dependency_field_uid",
        params![
            project_id,
            table_id,
            consumer_field_id,
            consumer_field_uid,
            table_id,
            spec.relation_field_id,
            spec.relation_field_uid,
            now_ms,
        ],
    )?;

    // 2. Register target field dependency on target table in BOTH V033 and V036 tables.
    if let (Some(target_field_id), Some(target_field_uid)) =
        (spec.target_field_id, spec.target_field_uid.as_deref())
    {
        register_field_dependency(
            conn,
            spec.target_table_id,
            target_field_uid,
            field_type,
            consumer_field_uid,
            consumer_field_name,
            &detail,
            now_ms,
        )?;
        conn.execute(
            "INSERT INTO tbl_formula_deps
                (project_id, consumer_table_id, consumer_field_id, consumer_field_uid,
                 dependency_table_id, dependency_field_id, dependency_field_uid,
                 dep_kind, via_relation_field_id, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(consumer_field_id, dependency_field_id, dep_kind)
             DO UPDATE SET dependency_field_uid = excluded.dependency_field_uid,
                           via_relation_field_id = excluded.via_relation_field_id",
            params![
                project_id,
                table_id,
                consumer_field_id,
                consumer_field_uid,
                spec.target_table_id,
                target_field_id,
                target_field_uid,
                field_type,
                spec.relation_field_id,
                now_ms,
            ],
        )?;
    }

    Ok(())
}

fn apply_derived_field_result(
    values: &mut Map<String, Value>,
    field_uid: &str,
    result: DerivedFieldResult,
    omit_redacted: bool,
) {
    match result {
        DerivedFieldResult::LookupValues { values: items, .. } => {
            values.insert(field_uid.to_owned(), Value::Array(items));
        }
        DerivedFieldResult::Integer { value } => {
            values.insert(field_uid.to_owned(), Value::Number(value.into()));
        }
        DerivedFieldResult::Decimal { value } => {
            values.insert(field_uid.to_owned(), Value::String(value));
        }
        DerivedFieldResult::Currency { amount, currency } => {
            values.insert(
                field_uid.to_owned(),
                json!({
                    "amount": amount,
                    "currency": currency,
                }),
            );
        }
        DerivedFieldResult::Scalar { value } => {
            values.insert(field_uid.to_owned(), value);
        }
        DerivedFieldResult::Null => {
            values.insert(field_uid.to_owned(), Value::Null);
        }
        DerivedFieldResult::Error { code, detail } => {
            values.insert(
                field_uid.to_owned(),
                json!({
                    "__error": true,
                    "code": code,
                    "message": detail,
                }),
            );
        }
        DerivedFieldResult::Redacted { .. } => {
            if omit_redacted {
                values.remove(field_uid);
            } else {
                values.insert(
                    field_uid.to_owned(),
                    json!({
                        "__redacted": true,
                        "reason": "sensitive_source",
                    }),
                );
            }
        }
    }
}

fn relation_error_code(err: &RelationError) -> &str {
    match err {
        RelationError::NotFound(code)
        | RelationError::Validation(code)
        | RelationError::CrossProjectForbidden(code)
        | RelationError::CardinalityViolation(code)
        | RelationError::Conflict(code) => code.as_str(),
        RelationError::Db(_) | RelationError::Sql(_) => "table.derived.internal_error",
    }
}

/// Live viewer-guarded materialization of `lookup` and `rollup` fields onto `records`.
///
/// SECURITY INVARIANT (PRD §3.2, T076):
/// Evaluates sensitive-column permissions for `viewer` BEFORE touching/counting/aggregating any
/// target records. Unauthorized viewers receive `{ "__redacted": true, "reason": "sensitive_source" }`
/// when `omit_redacted == false`, or complete key omission when `omit_redacted == true`
/// (export/outbound/model/agent channels).
pub(crate) fn populate_derived_relation_fields_in_tx(
    conn: &Connection,
    table_id: i64,
    fields: &[FieldDef],
    records: &mut [RecordItem],
    viewer: &ViewerFieldContext,
    omit_redacted: bool,
) -> Result<(), TableError> {
    if records.is_empty() {
        return Ok(());
    }
    let derived_fields: Vec<&FieldDef> = fields
        .iter()
        .filter(|f| matches!(f.field_type.as_str(), "lookup" | "rollup"))
        .collect();
    if derived_fields.is_empty() {
        return Ok(());
    }

    let project_uid: String = conn.query_row(
        "SELECT p.project_uid
         FROM tbl_tables t
         JOIN projects p ON p.id = t.project_id
         WHERE t.id = ?1",
        [table_id],
        |r| r.get(0),
    )?;

    for field in derived_fields {
        match field.field_type.as_str() {
            "lookup" => {
                let Ok(cfg) = serde_json::from_value::<LookupConfig>(field.config.clone()) else {
                    for rec in records.iter_mut() {
                        apply_derived_field_result(
                            &mut rec.values,
                            &field.field_uid,
                            DerivedFieldResult::Error {
                                code: "table.lookup.invalid_config".to_owned(),
                                detail: "invalid lookup field configuration".to_owned(),
                            },
                            omit_redacted,
                        );
                    }
                    continue;
                };
                for rec in records.iter_mut() {
                    match evaluate_lookup_tx(conn, &project_uid, &rec.record_uid, &cfg, viewer) {
                        Ok(res) => {
                            apply_derived_field_result(
                                &mut rec.values,
                                &field.field_uid,
                                res,
                                omit_redacted,
                            );
                        }
                        Err(RelationError::Sql(e)) => return Err(TableError::Sql(e)),
                        Err(RelationError::Db(e)) => return Err(TableError::Db(e)),
                        Err(other) => {
                            apply_derived_field_result(
                                &mut rec.values,
                                &field.field_uid,
                                DerivedFieldResult::Error {
                                    code: relation_error_code(&other).to_owned(),
                                    detail: other.to_string(),
                                },
                                omit_redacted,
                            );
                        }
                    }
                }
            }
            "rollup" => {
                let Ok(cfg) = serde_json::from_value::<RollupConfig>(field.config.clone()) else {
                    for rec in records.iter_mut() {
                        apply_derived_field_result(
                            &mut rec.values,
                            &field.field_uid,
                            DerivedFieldResult::Error {
                                code: "table.rollup.invalid_config".to_owned(),
                                detail: "invalid rollup field configuration".to_owned(),
                            },
                            omit_redacted,
                        );
                    }
                    continue;
                };
                for rec in records.iter_mut() {
                    match evaluate_rollup_tx(conn, &project_uid, &rec.record_uid, &cfg, viewer) {
                        Ok(res) => {
                            apply_derived_field_result(
                                &mut rec.values,
                                &field.field_uid,
                                res,
                                omit_redacted,
                            );
                        }
                        Err(RelationError::Sql(e)) => return Err(TableError::Sql(e)),
                        Err(RelationError::Db(e)) => return Err(TableError::Db(e)),
                        Err(other) => {
                            apply_derived_field_result(
                                &mut rec.values,
                                &field.field_uid,
                                DerivedFieldResult::Error {
                                    code: relation_error_code(&other).to_owned(),
                                    detail: other.to_string(),
                                },
                                omit_redacted,
                            );
                        }
                    }
                }
            }
            _ => {}
        }
    }

    Ok(())
}

// ============================================================================
// Unit Tests (T075 & T076 against Real V001..V036 Migrations)
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{MIGRATIONS, run_migrations};

    fn setup_test_db() -> Connection {
        let mut conn = Connection::open_in_memory().expect("in-memory sqlite");
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        run_migrations(&mut conn, MIGRATIONS, None).expect("run all migrations including V036");
        conn.execute(
            "INSERT INTO users (user_uid, username_raw, username_norm, password_hash, created_at, updated_at)
             VALUES ('u_admin', 'admin', 'admin', 'hash', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
        conn
    }

    fn seed_project_and_table(
        conn: &Connection,
        proj_uid: &str,
        table_uid: &str,
        name: &str,
        primary_field_uid: &str,
    ) -> i64 {
        let uid: i64 = conn
            .query_row("SELECT id FROM users WHERE user_uid = 'u_admin'", [], |r| {
                r.get(0)
            })
            .unwrap();
        conn.execute(
            "INSERT OR IGNORE INTO projects(project_uid, name, created_by_user_id, created_at_ms)
             VALUES (?1, ?2, ?3, 1000)",
            params![proj_uid, proj_uid, uid],
        )
        .unwrap();
        let pid: i64 = conn
            .query_row(
                "SELECT id FROM projects WHERE project_uid = ?1",
                [proj_uid],
                |r| r.get(0),
            )
            .unwrap();
        conn.execute(
            "INSERT INTO tbl_tables(table_uid, project_id, name, primary_field_uid, created_by_uid, updated_by_uid, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, 'u_admin', 'u_admin', 1000, 1000)",
            params![table_uid, pid, name, primary_field_uid],
        )
        .unwrap();
        let tid = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO tbl_fields(field_uid, table_id, name, field_type, is_primary, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, 'Name', 'text', 1, 1000, 1000)",
            params![primary_field_uid, tid],
        )
        .unwrap();
        tid
    }

    #[test]
    fn t075_cross_project_strictly_forbidden() {
        let mut conn = setup_test_db();
        seed_project_and_table(&conn, "prj_a", "tbl_a", "Table A", "fld_a_name");
        seed_project_and_table(&conn, "prj_b", "tbl_b", "Table B", "fld_b_name");

        let err = create_relation_field_tx(
            &mut conn,
            "prj_a",
            "tbl_a",
            &CreateRelationFieldInput {
                name: "Cross Link".to_owned(),
                target_table_uid: "tbl_b".to_owned(),
                cardinality: Cardinality::ManyToMany,
                is_bidirectional: true,
                inverse_field_name: None,
                description: String::new(),
            },
            "fld_rel_bad",
            Some("fld_rel_bad_inv"),
            "u_admin",
            1000,
        )
        .unwrap_err();
        assert!(matches!(err, RelationError::CrossProjectForbidden(_)));
    }

    #[test]
    fn t075_soft_delete_preserves_stale_link_and_restore_reconnects_without_duplicates() {
        let mut conn = setup_test_db();
        let sup_tid =
            seed_project_and_table(&conn, "prj_1", "tbl_sup", "Suppliers", "fld_sup_name");
        let ast_tid = seed_project_and_table(&conn, "prj_1", "tbl_ast", "Assets", "fld_ast_name");

        conn.execute(
            "INSERT INTO tbl_records(record_uid, table_id, values_json, created_by_uid, updated_by_uid, created_at_ms, updated_at_ms)
             VALUES ('rec_s1', ?1, '{\"fld_sup_name\":\"Alpha Cloud\"}', 'u_admin', 'u_admin', 1000, 1000)",
            [sup_tid],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tbl_records(record_uid, table_id, values_json, created_by_uid, updated_by_uid, created_at_ms, updated_at_ms)
             VALUES ('rec_a1', ?1, '{\"fld_ast_name\":\"Server-01\"}', 'u_admin', 'u_admin', 1000, 1000)",
            [ast_tid],
        )
        .unwrap();

        let rel = create_relation_field_tx(
            &mut conn,
            "prj_1",
            "tbl_sup",
            &CreateRelationFieldInput {
                name: "Assets".to_owned(),
                target_table_uid: "tbl_ast".to_owned(),
                cardinality: Cardinality::OneToMany,
                is_bidirectional: true,
                inverse_field_name: Some("Supplier".to_owned()),
                description: String::new(),
            },
            "fld_sup_assets",
            Some("fld_ast_supplier"),
            "u_admin",
            1000,
        )
        .unwrap();

        set_record_links_tx(
            &mut conn,
            "prj_1",
            &rel.relation_field_uid,
            "rec_s1",
            &["rec_a1".to_owned()],
            false,
            false,
            "u_admin",
            1100,
        )
        .unwrap();

        // Soft-delete target asset rec_a1
        conn.execute(
            "UPDATE tbl_records SET deleted_at_ms = 2000 WHERE record_uid = 'rec_a1'",
            [],
        )
        .unwrap();
        mark_links_stale_on_soft_delete_tx(&conn, "rec_a1", 2000).unwrap();

        let links_after_delete = list_record_links_tx(
            &conn,
            "prj_1",
            "fld_sup_assets",
            "rec_s1",
            &ViewerFieldContext::admin_web_read(),
        )
        .unwrap();
        assert_eq!(links_after_delete.len(), 1);
        assert!(links_after_delete[0].stale);
        assert_eq!(links_after_delete[0].display_label, None);
        assert_eq!(links_after_delete[0].target_table_uid, "tbl_ast");

        // Restore rec_a1 -> reconnects automatically by stable record_uid, zero duplicates!
        conn.execute(
            "UPDATE tbl_records SET deleted_at_ms = NULL WHERE record_uid = 'rec_a1'",
            [],
        )
        .unwrap();
        let reconnected = reconnect_links_on_restore_tx(&conn, "rec_a1", 3000).unwrap();
        assert!(reconnected >= 1);

        let links_after_restore = list_record_links_tx(
            &conn,
            "prj_1",
            "fld_sup_assets",
            "rec_s1",
            &ViewerFieldContext::admin_web_read(),
        )
        .unwrap();
        assert_eq!(links_after_restore.len(), 1);
        assert!(!links_after_restore[0].stale);
        assert_eq!(
            links_after_restore[0].display_label.as_deref(),
            Some("Server-01")
        );
    }

    #[test]
    fn t076_prd_7_4_supplier_asset_30_usd_transfer_and_sensitive_anti_leak() {
        let mut conn = setup_test_db();
        let sup_tid =
            seed_project_and_table(&conn, "prj_1", "tbl_sup", "Suppliers", "fld_sup_name");
        let ast_tid = seed_project_and_table(&conn, "prj_1", "tbl_ast", "Assets", "fld_ast_name");

        conn.execute(
            "INSERT INTO tbl_fields(field_uid, table_id, name, field_type, config_json, created_at_ms, updated_at_ms)
             VALUES ('fld_ast_cost', ?1, 'Monthly Cost', 'currency', '{\"currency\":\"USD\"}', 1000, 1000)",
            [ast_tid],
        )
        .unwrap();

        conn.execute(
            "INSERT INTO tbl_fields(field_uid, table_id, name, field_type, config_json, created_at_ms, updated_at_ms)
             VALUES ('fld_ast_secret', ?1, 'Internal Cost', 'currency',
                     '{\"currency\":\"USD\",\"sensitive_policy\":{\"enabled\":true,\"allow_view_roles\":[\"project_admin\",\"team_owner\"],\"allow_agent\":false,\"allow_model\":false}}',
                     1000, 1000)",
            [ast_tid],
        )
        .unwrap();

        conn.execute(
            "INSERT INTO tbl_records(record_uid, table_id, values_json, created_by_uid, updated_by_uid, created_at_ms, updated_at_ms)
             VALUES ('rec_sup_a', ?1, '{\"fld_sup_name\":\"Alpha Cloud\"}', 'u_admin', 'u_admin', 1000, 1000),
                    ('rec_sup_b', ?1, '{\"fld_sup_name\":\"Beta Cloud\"}', 'u_admin', 'u_admin', 1000, 1000)",
            [sup_tid],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tbl_records(record_uid, table_id, values_json, created_by_uid, updated_by_uid, created_at_ms, updated_at_ms)
             VALUES ('rec_ast_1', ?1, '{\"fld_ast_name\":\"VPS-1\",\"fld_ast_cost\":{\"amount\":\"30.00\",\"currency\":\"USD\"},\"fld_ast_secret\":{\"amount\":\"12.50\",\"currency\":\"USD\"}}', 'u_admin', 'u_admin', 1000, 1000),
                    ('rec_ast_2', ?1, '{\"fld_ast_name\":\"VPS-2\",\"fld_ast_cost\":{\"amount\":\"50.00\",\"currency\":\"USD\"},\"fld_ast_secret\":{\"amount\":\"20.00\",\"currency\":\"USD\"}}', 'u_admin', 'u_admin', 1000, 1000)",
            [ast_tid],
        )
        .unwrap();

        create_relation_field_tx(
            &mut conn,
            "prj_1",
            "tbl_sup",
            &CreateRelationFieldInput {
                name: "Assets".to_owned(),
                target_table_uid: "tbl_ast".to_owned(),
                cardinality: Cardinality::OneToMany,
                is_bidirectional: true,
                inverse_field_name: Some("Supplier".to_owned()),
                description: String::new(),
            },
            "fld_sup_assets",
            Some("fld_ast_supplier"),
            "u_admin",
            1000,
        )
        .unwrap();

        set_record_links_tx(
            &mut conn,
            "prj_1",
            "fld_sup_assets",
            "rec_sup_a",
            &["rec_ast_1".to_owned(), "rec_ast_2".to_owned()],
            true,
            false,
            "u_admin",
            1100,
        )
        .unwrap();

        let admin = ViewerFieldContext::admin_web_read();
        let sum_a = evaluate_rollup_tx(
            &conn,
            "prj_1",
            "rec_sup_a",
            &RollupConfig {
                relation_field_uid: "fld_sup_assets".to_owned(),
                target_field_uid: Some("fld_ast_cost".to_owned()),
                op: RollupOp::Sum,
                precision: Some(2),
            },
            &admin,
        )
        .unwrap();
        assert_eq!(
            sum_a,
            DerivedFieldResult::Currency {
                amount: "80.00".to_owned(),
                currency: "USD".to_owned()
            }
        );

        // Transfer $30 asset from Supplier A to Supplier B
        set_record_links_tx(
            &mut conn,
            "prj_1",
            "fld_sup_assets",
            "rec_sup_b",
            &["rec_ast_1".to_owned()],
            false,
            true,
            "u_admin",
            1200,
        )
        .unwrap();

        let sum_a_after = evaluate_rollup_tx(
            &conn,
            "prj_1",
            "rec_sup_a",
            &RollupConfig {
                relation_field_uid: "fld_sup_assets".to_owned(),
                target_field_uid: Some("fld_ast_cost".to_owned()),
                op: RollupOp::Sum,
                precision: Some(2),
            },
            &admin,
        )
        .unwrap();
        let sum_b_after = evaluate_rollup_tx(
            &conn,
            "prj_1",
            "rec_sup_b",
            &RollupConfig {
                relation_field_uid: "fld_sup_assets".to_owned(),
                target_field_uid: Some("fld_ast_cost".to_owned()),
                op: RollupOp::Sum,
                precision: Some(2),
            },
            &admin,
        )
        .unwrap();
        assert_eq!(
            sum_a_after,
            DerivedFieldResult::Currency {
                amount: "50.00".to_owned(),
                currency: "USD".to_owned()
            }
        );
        assert_eq!(
            sum_b_after,
            DerivedFieldResult::Currency {
                amount: "30.00".to_owned(),
                currency: "USD".to_owned()
            }
        );

        // Sensitive anti-leak check for restricted viewer & Agent across Lookup and ALL 6 Rollup ops
        let viewer = ViewerFieldContext::restricted_viewer(OperationMode::Read);
        let agent = ViewerFieldContext::agent_context(Channel::Mcp, OperationMode::Read);
        for ctx in [&viewer, &agent] {
            let lkp = evaluate_lookup_tx(
                &conn,
                "prj_1",
                "rec_sup_b",
                &LookupConfig {
                    relation_field_uid: "fld_sup_assets".to_owned(),
                    target_field_uid: "fld_ast_secret".to_owned(),
                },
                ctx,
            )
            .unwrap();
            assert!(matches!(lkp, DerivedFieldResult::Redacted { .. }));

            for op in [
                RollupOp::Count,
                RollupOp::CountUnique,
                RollupOp::Sum,
                RollupOp::Avg,
                RollupOp::Min,
                RollupOp::Max,
            ] {
                let r = evaluate_rollup_tx(
                    &conn,
                    "prj_1",
                    "rec_sup_b",
                    &RollupConfig {
                        relation_field_uid: "fld_sup_assets".to_owned(),
                        target_field_uid: Some("fld_ast_secret".to_owned()),
                        op,
                        precision: Some(2),
                    },
                    ctx,
                )
                .unwrap();
                assert!(matches!(r, DerivedFieldResult::Redacted { .. }));
            }
        }
    }

    #[test]
    fn t075_soft_deleted_target_table_marks_links_and_derived_stale_and_recovers_on_restore() {
        let mut conn = setup_test_db();
        let sup_tid =
            seed_project_and_table(&conn, "prj_1", "tbl_sup", "Suppliers", "fld_sup_name");
        let ast_tid = seed_project_and_table(&conn, "prj_1", "tbl_ast", "Assets", "fld_ast_name");

        conn.execute(
            "INSERT INTO tbl_fields(field_uid, table_id, name, field_type, config_json, created_at_ms, updated_at_ms)
             VALUES ('fld_ast_cost', ?1, 'Monthly Cost', 'currency', '{\"currency\":\"USD\"}', 1000, 1000)",
            [ast_tid],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tbl_records(record_uid, table_id, values_json, created_by_uid, updated_by_uid, created_at_ms, updated_at_ms)
             VALUES ('rec_s1', ?1, '{\"fld_sup_name\":\"Alpha Cloud\"}', 'u_admin', 'u_admin', 1000, 1000)",
            [sup_tid],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tbl_records(record_uid, table_id, values_json, created_by_uid, updated_by_uid, created_at_ms, updated_at_ms)
             VALUES ('rec_a1', ?1, '{\"fld_ast_name\":\"Server-01\",\"fld_ast_cost\":{\"amount\":\"30.00\",\"currency\":\"USD\"}}', 'u_admin', 'u_admin', 1000, 1000),
                    ('rec_a2', ?1, '{\"fld_ast_name\":\"Server-02\",\"fld_ast_cost\":{\"amount\":\"20.00\",\"currency\":\"USD\"}}', 'u_admin', 'u_admin', 1000, 1000)",
            [ast_tid],
        )
        .unwrap();

        create_relation_field_tx(
            &mut conn,
            "prj_1",
            "tbl_sup",
            &CreateRelationFieldInput {
                name: "Assets".to_owned(),
                target_table_uid: "tbl_ast".to_owned(),
                cardinality: Cardinality::OneToMany,
                is_bidirectional: true,
                inverse_field_name: Some("Supplier".to_owned()),
                description: String::new(),
            },
            "fld_sup_assets",
            Some("fld_ast_supplier"),
            "u_admin",
            1000,
        )
        .unwrap();

        set_record_links_tx(
            &mut conn,
            "prj_1",
            "fld_sup_assets",
            "rec_s1",
            &["rec_a1".to_owned()],
            false,
            false,
            "u_admin",
            1100,
        )
        .unwrap();

        // Soft-delete the entire target table `tbl_ast`.
        conn.execute(
            "UPDATE tbl_tables SET deleted_at_ms = 2000 WHERE id = ?1",
            [ast_tid],
        )
        .unwrap();

        // Linking a new record from the soft-deleted target table must fail with target_deleted.
        let err = set_record_links_tx(
            &mut conn,
            "prj_1",
            "fld_sup_assets",
            "rec_s1",
            &["rec_a2".to_owned()],
            false,
            false,
            "u_admin",
            2100,
        )
        .unwrap_err();
        match err {
            RelationError::Validation(code) => assert_eq!(code, "table.relation.target_deleted"),
            other => panic!("expected target_deleted validation error, got {other:?}"),
        }

        let admin = ViewerFieldContext::admin_web_read();

        // Listing links marks existing link stale and redacts display_label.
        let links_deleted =
            list_record_links_tx(&conn, "prj_1", "fld_sup_assets", "rec_s1", &admin).unwrap();
        assert_eq!(links_deleted.len(), 1);
        assert!(links_deleted[0].stale);
        assert_eq!(links_deleted[0].stale_reason, "target_deleted");
        assert_eq!(links_deleted[0].display_label, None);

        // Lookup & Rollup treat soft-deleted target table links as stale without leaking values.
        let lookup_deleted = evaluate_lookup_tx(
            &conn,
            "prj_1",
            "rec_s1",
            &LookupConfig {
                relation_field_uid: "fld_sup_assets".to_owned(),
                target_field_uid: "fld_ast_name".to_owned(),
            },
            &admin,
        )
        .unwrap();
        assert_eq!(
            lookup_deleted,
            DerivedFieldResult::LookupValues {
                values: vec![],
                stale_link_count: 1,
            }
        );

        let rollup_deleted = evaluate_rollup_tx(
            &conn,
            "prj_1",
            "rec_s1",
            &RollupConfig {
                relation_field_uid: "fld_sup_assets".to_owned(),
                target_field_uid: Some("fld_ast_cost".to_owned()),
                op: RollupOp::Sum,
                precision: Some(2),
            },
            &admin,
        )
        .unwrap();
        assert_eq!(
            rollup_deleted,
            DerivedFieldResult::Currency {
                amount: "0.00".to_owned(),
                currency: "USD".to_owned(),
            }
        );

        // Restoring the target table recovers links, lookup, and rollup automatically.
        conn.execute(
            "UPDATE tbl_tables SET deleted_at_ms = NULL WHERE id = ?1",
            [ast_tid],
        )
        .unwrap();

        let links_restored =
            list_record_links_tx(&conn, "prj_1", "fld_sup_assets", "rec_s1", &admin).unwrap();
        assert_eq!(links_restored.len(), 1);
        assert!(!links_restored[0].stale);
        assert_eq!(
            links_restored[0].display_label.as_deref(),
            Some("Server-01")
        );

        let lookup_restored = evaluate_lookup_tx(
            &conn,
            "prj_1",
            "rec_s1",
            &LookupConfig {
                relation_field_uid: "fld_sup_assets".to_owned(),
                target_field_uid: "fld_ast_name".to_owned(),
            },
            &admin,
        )
        .unwrap();
        assert_eq!(
            lookup_restored,
            DerivedFieldResult::LookupValues {
                values: vec![json!("Server-01")],
                stale_link_count: 0,
            }
        );

        let rollup_restored = evaluate_rollup_tx(
            &conn,
            "prj_1",
            "rec_s1",
            &RollupConfig {
                relation_field_uid: "fld_sup_assets".to_owned(),
                target_field_uid: Some("fld_ast_cost".to_owned()),
                op: RollupOp::Sum,
                precision: Some(2),
            },
            &admin,
        )
        .unwrap();
        assert_eq!(
            rollup_restored,
            DerivedFieldResult::Currency {
                amount: "30.00".to_owned(),
                currency: "USD".to_owned(),
            }
        );
    }
}

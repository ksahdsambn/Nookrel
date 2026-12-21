//! Built-in AI Table Blueprint Creation, Cross-Table Relations, Formulas,
//! Cycle Detection, Default Views, Idempotent Commit, and Physically Isolated
//! Sample Records (`tbl_sample_records` separate from `tbl_records`) (T124).
//!
//! Guarantees:
//! - Preview (`preview_blueprint`) validates every field type against
//!   `ALLOWED_FIELD_TYPES`, compiles every formula with `table_formula::compile_formula`,
//!   and runs same-table & cross-table DFS cycle detection (`detect_dependency_cycle`)
//!   BEFORE persisting any blueprint or creating any table. Circular formulas are
//!   rejected with `CircularFormula { cycle_path, cycle_display }` (HTTP 400
//!   `CIRCULAR_FORMULA_DETECTED`) and ZERO business writes.
//! - Commit (`commit_blueprint`) enforces idempotency on `(project_id, idempotency_key)`
//!   so duplicate submissions produce ZERO duplicate tables/fields/relations/views/samples.
//! - Sample records live strictly in `tbl_sample_records` (physically isolated from
//!   `tbl_records`), so real `tbl_records` count is ALWAYS `0` immediately after AI
//!   table creation and samples never contaminate real views, formulas, or rollups
//!   unless explicitly promoted via `promote_sample_record`.

use crate::ai_approvals::{RequiredPermissionSpec, load_active_project, load_subject_live_access};
use crate::ai_change_plans::{
    AiChangePlanError, AiChangePlanService, ChangePlanDetail, ChangePlanItemRecord,
    CreateChangePlanInput, CreateChangePlanItemInput, ListChangePlanItemsFilter,
};
use crate::db::{DbError, DbPool};
use crate::table_formula::{FieldSchemaRef, compile_formula, detect_dependency_cycle};
use crate::table_relations::{
    Cardinality, CreateRelationFieldInput, RelationError, RelationService,
};
use crate::table_views::{
    ActorContext, CreateViewInput, FilterCondition, FilterGroup, FilterLogic, FilterNode,
    FilterOperator, GroupLevelSpec, SortDirection, SortSpec, TableViewError, TableViewsService,
    ViewConfig,
};
use crate::tables::{ALLOWED_FIELD_TYPES, CreateFieldInput, RecordItem, TableError, TableService};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;

const READONLY_PROMOTE_FIELD_TYPES: &[&str] = &[
    "formula",
    "lookup",
    "rollup",
    "relation",
    "auto_number",
    "created_at",
    "created_by",
    "updated_at",
    "updated_by",
];

#[derive(Debug, Error)]
pub enum AiTableBlueprintError {
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("circular formula detected: {cycle_display}")]
    CircularFormula {
        cycle_path: Vec<String>,
        cycle_display: String,
        message: String,
    },
    #[error("formula invalid on '{field_key}' ({code}): {message}")]
    FormulaInvalid {
        field_key: String,
        code: String,
        message: String,
    },
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("change plan error: {0}")]
    ChangePlan(#[from] AiChangePlanError),
    #[error("table error: {0}")]
    Table(#[from] TableError),
    #[error("relation error: {0}")]
    Relation(#[from] RelationError),
    #[error("view error: {0}")]
    View(#[from] TableViewError),
    #[error("database error: {0}")]
    Db(#[from] DbError),
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlueprintRelationSpec {
    pub target_table_key: String,
    #[serde(default)]
    pub cardinality: Option<String>,
    #[serde(default)]
    pub is_bidirectional: Option<bool>,
    #[serde(default)]
    pub inverse_field_name: Option<String>,
    #[serde(default)]
    pub inverse_field_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlueprintRollupSpec {
    pub relation_field_key: String,
    #[serde(default)]
    pub target_field_key: Option<String>,
    pub op: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlueprintLookupSpec {
    pub relation_field_key: String,
    pub target_field_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlueprintFieldDraft {
    #[serde(default)]
    pub field_key: String,
    pub name: String,
    pub field_type: String,
    #[serde(default)]
    pub purpose: String,
    #[serde(default)]
    pub is_primary: bool,
    #[serde(default)]
    pub is_required: bool,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default = "default_empty_obj")]
    pub config: Value,
    #[serde(default, alias = "formula_expr")]
    pub formula_expression: Option<String>,
    #[serde(default)]
    pub relation_target_table_key: Option<String>,
    #[serde(default)]
    pub relation: Option<BlueprintRelationSpec>,
    #[serde(default)]
    pub rollup: Option<BlueprintRollupSpec>,
    #[serde(default)]
    pub lookup: Option<BlueprintLookupSpec>,
}

fn default_empty_obj() -> Value {
    json!({})
}

fn default_grid_view_type() -> String {
    "grid".to_owned()
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlueprintViewDraft {
    #[serde(default)]
    pub view_key: String,
    pub name: String,
    #[serde(default = "default_grid_view_type")]
    pub view_type: String,
    #[serde(default)]
    pub scope: Option<String>,
    #[serde(default)]
    pub is_default: bool,
    #[serde(default)]
    pub group_by_field_key: Option<String>,
    #[serde(default)]
    pub sort_field_key: Option<String>,
    #[serde(default)]
    pub sort_direction: Option<String>,
    #[serde(default)]
    pub filter_field_key: Option<String>,
    #[serde(default)]
    pub filter_op: Option<String>,
    #[serde(default)]
    pub filter_value: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlueprintSampleRowDraft {
    #[serde(default)]
    pub sample_key: Option<String>,
    #[serde(default)]
    pub values: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlueprintTableDraft {
    #[serde(default)]
    pub table_key: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub fields: Vec<BlueprintFieldDraft>,
    #[serde(default)]
    pub views: Vec<BlueprintViewDraft>,
    #[serde(default)]
    pub sample_records: Vec<BlueprintSampleRowDraft>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BlueprintDraftSchema {
    #[serde(default)]
    pub tables: Vec<BlueprintTableDraft>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlueprintConflict {
    pub severity: String, // "warning" | "error"
    pub kind: String,
    #[serde(default)]
    pub table_key: Option<String>,
    #[serde(default)]
    pub field_key: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FormulaValidationSummary {
    pub table_key: String,
    pub field_key: String,
    pub field_name: String,
    pub expression: String,
    pub valid: bool,
    pub inferred_type: String,
    pub dependencies: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreatedTableSummary {
    pub table_key: String,
    pub table_uid: String,
    pub name: String,
    pub field_uids: HashMap<String, String>,
    pub view_uids: HashMap<String, String>,
    pub sample_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TableBlueprintDetail {
    pub blueprint_uid: String,
    pub plan_uid: Option<String>,
    pub project_uid: String,
    pub initiator_uid: String,
    pub idempotency_key: Option<String>,
    pub prompt: String,
    pub status: String,
    pub tables: Vec<BlueprintTableDraft>,
    pub draft_schema: BlueprintDraftSchema,
    pub conflicts: Vec<BlueprintConflict>,
    pub formula_validations: Vec<FormulaValidationSummary>,
    pub created_table_uids: Vec<String>,
    pub created_tables: Vec<CreatedTableSummary>,
    pub created_sample_count: usize,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PreviewTableBlueprintInput {
    pub prompt: String,
    #[serde(default)]
    pub preset: Option<String>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
    #[serde(default = "default_true")]
    pub include_samples: bool,
    #[serde(default)]
    pub tables: Vec<BlueprintTableDraft>,
}

impl Default for PreviewTableBlueprintInput {
    fn default() -> Self {
        Self {
            prompt: String::new(),
            preset: None,
            idempotency_key: None,
            include_samples: true,
            tables: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreviewTableBlueprintResult {
    pub blueprint: TableBlueprintDetail,
    pub plan: ChangePlanDetail,
    pub items: Vec<ChangePlanItemRecord>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct CommitTableBlueprintInput {
    #[serde(default)]
    pub approval_uid: Option<String>,
    #[serde(default)]
    pub confirmed: bool,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommitTableBlueprintResult {
    pub blueprint: TableBlueprintDetail,
    pub idempotent_replay: bool,
    pub created_tables: Vec<CreatedTableSummary>,
    pub created_table_uids: Vec<String>,
    pub created_sample_count: usize,
    pub real_record_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SampleRecordItem {
    pub sample_uid: String,
    pub table_uid: String,
    pub values: Map<String, Value>,
    pub created_by_uid: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SampleRecordsListResult {
    pub table_uid: String,
    pub is_sample_isolated: bool,
    pub items: Vec<SampleRecordItem>,
    pub sample_records: Vec<SampleRecordItem>,
    pub total: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PromoteSampleResult {
    pub record: RecordItem,
    pub promoted_record: RecordItem,
    pub sample_uid: String,
    pub sample_deleted: bool,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn new_uid(prefix: &str) -> Result<String, AiTableBlueprintError> {
    let mut buf = [0u8; 8];
    getrandom::fill(&mut buf)
        .map_err(|e| AiTableBlueprintError::InvalidInput(format!("entropy error: {e}")))?;
    let mut out = String::with_capacity(prefix.len() + 17);
    out.push_str(prefix);
    out.push('_');
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

fn slugify_key(raw: &str, fallback_prefix: &str, idx: usize) -> String {
    let mut out = String::new();
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if (ch == ' ' || ch == '-' || ch == '_') && !out.ends_with('_') {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_').to_owned();
    if trimmed.is_empty() {
        format!("{fallback_prefix}_{}", idx + 1)
    } else {
        trimmed
    }
}

fn build_asset_vendor_blueprint(include_samples: bool) -> Vec<BlueprintTableDraft> {
    let vendor_samples = if include_samples {
        vec![
            BlueprintSampleRowDraft {
                sample_key: Some("smp_vendor_1".to_owned()),
                values: serde_json::from_value(json!({
                    "vendor_name": "Alpha Cloud",
                    "category": "Cloud",
                    "support_email": "support@alphacloud.example",
                    "status": "Active"
                }))
                .unwrap_or_default(),
            },
            BlueprintSampleRowDraft {
                sample_key: Some("smp_vendor_2".to_owned()),
                values: serde_json::from_value(json!({
                    "vendor_name": "Beta Networks",
                    "category": "Network",
                    "support_email": "noc@betanet.example",
                    "status": "Active"
                }))
                .unwrap_or_default(),
            },
        ]
    } else {
        Vec::new()
    };

    let asset_samples = if include_samples {
        vec![
            BlueprintSampleRowDraft {
                sample_key: Some("smp_asset_1".to_owned()),
                values: serde_json::from_value(json!({
                    "asset_name": "Prod VPS-01",
                    "status": "Active",
                    "monthly_fee": { "amount": 40, "currency": "USD" },
                    "due_date": "2026-12-28"
                }))
                .unwrap_or_default(),
            },
            BlueprintSampleRowDraft {
                sample_key: Some("smp_asset_2".to_owned()),
                values: serde_json::from_value(json!({
                    "asset_name": "CDN Edge Node",
                    "status": "Expiring Soon",
                    "monthly_fee": { "amount": 25, "currency": "USD" },
                    "due_date": "2026-12-20"
                }))
                .unwrap_or_default(),
            },
            BlueprintSampleRowDraft {
                sample_key: Some("smp_asset_3".to_owned()),
                values: serde_json::from_value(json!({
                    "asset_name": "Backup Storage",
                    "status": "Active",
                    "monthly_fee": { "amount": 15, "currency": "USD" },
                    "due_date": "2027-01-15"
                }))
                .unwrap_or_default(),
            },
        ]
    } else {
        Vec::new()
    };

    vec![
        BlueprintTableDraft {
            table_key: "vendors".to_owned(),
            name: "Vendors".to_owned(),
            description: "Infrastructure and SaaS vendors linked to team assets".to_owned(),
            fields: vec![
                BlueprintFieldDraft {
                    field_key: "vendor_name".to_owned(),
                    name: "Vendor Name".to_owned(),
                    field_type: "text".to_owned(),
                    purpose: "Primary vendor display name".to_owned(),
                    is_primary: true,
                    is_required: true,
                    options: Vec::new(),
                    config: json!({}),
                    formula_expression: None,
                    relation_target_table_key: None,
                    relation: None,
                    rollup: None,
                    lookup: None,
                },
                BlueprintFieldDraft {
                    field_key: "category".to_owned(),
                    name: "Category".to_owned(),
                    field_type: "single_select".to_owned(),
                    purpose: "Vendor service category".to_owned(),
                    is_primary: false,
                    is_required: false,
                    options: vec![
                        "Cloud".to_owned(),
                        "SaaS".to_owned(),
                        "Hardware".to_owned(),
                        "Network".to_owned(),
                    ],
                    config: json!({}),
                    formula_expression: None,
                    relation_target_table_key: None,
                    relation: None,
                    rollup: None,
                    lookup: None,
                },
                BlueprintFieldDraft {
                    field_key: "support_email".to_owned(),
                    name: "Support Email".to_owned(),
                    field_type: "email".to_owned(),
                    purpose: "Vendor billing or support contact email".to_owned(),
                    is_primary: false,
                    is_required: false,
                    options: Vec::new(),
                    config: json!({}),
                    formula_expression: None,
                    relation_target_table_key: None,
                    relation: None,
                    rollup: None,
                    lookup: None,
                },
                BlueprintFieldDraft {
                    field_key: "status".to_owned(),
                    name: "Status".to_owned(),
                    field_type: "single_select".to_owned(),
                    purpose: "Vendor contract status".to_owned(),
                    is_primary: false,
                    is_required: false,
                    options: vec![
                        "Active".to_owned(),
                        "Review".to_owned(),
                        "Inactive".to_owned(),
                    ],
                    config: json!({}),
                    formula_expression: None,
                    relation_target_table_key: None,
                    relation: None,
                    rollup: None,
                    lookup: None,
                },
                BlueprintFieldDraft {
                    field_key: "total_monthly_fee".to_owned(),
                    name: "Total Monthly Fee".to_owned(),
                    field_type: "rollup".to_owned(),
                    purpose: "Exact currency rollup of linked assets' monthly_fee".to_owned(),
                    is_primary: false,
                    is_required: false,
                    options: Vec::new(),
                    config: json!({}),
                    formula_expression: None,
                    relation_target_table_key: None,
                    relation: None,
                    rollup: Some(BlueprintRollupSpec {
                        relation_field_key: "assets".to_owned(),
                        target_field_key: Some("monthly_fee".to_owned()),
                        op: "sum".to_owned(),
                    }),
                    lookup: None,
                },
                BlueprintFieldDraft {
                    field_key: "asset_count".to_owned(),
                    name: "Asset Count".to_owned(),
                    field_type: "rollup".to_owned(),
                    purpose: "Count of active linked assets per vendor".to_owned(),
                    is_primary: false,
                    is_required: false,
                    options: Vec::new(),
                    config: json!({}),
                    formula_expression: None,
                    relation_target_table_key: None,
                    relation: None,
                    rollup: Some(BlueprintRollupSpec {
                        relation_field_key: "assets".to_owned(),
                        target_field_key: None,
                        op: "count".to_owned(),
                    }),
                    lookup: None,
                },
            ],
            views: vec![BlueprintViewDraft {
                view_key: "vendors_all".to_owned(),
                name: "All Vendors".to_owned(),
                view_type: "grid".to_owned(),
                scope: None,
                is_default: true,
                group_by_field_key: None,
                sort_field_key: Some("vendor_name".to_owned()),
                sort_direction: Some("asc".to_owned()),
                filter_field_key: None,
                filter_op: None,
                filter_value: None,
            }],
            sample_records: vendor_samples,
        },
        BlueprintTableDraft {
            table_key: "assets".to_owned(),
            name: "Assets".to_owned(),
            description:
                "Servers, domains, and recurring subscriptions with monthly fees and renewal dates"
                    .to_owned(),
            fields: vec![
                BlueprintFieldDraft {
                    field_key: "asset_name".to_owned(),
                    name: "Asset Name".to_owned(),
                    field_type: "text".to_owned(),
                    purpose: "Primary asset or subscription name".to_owned(),
                    is_primary: true,
                    is_required: true,
                    options: Vec::new(),
                    config: json!({}),
                    formula_expression: None,
                    relation_target_table_key: None,
                    relation: None,
                    rollup: None,
                    lookup: None,
                },
                BlueprintFieldDraft {
                    field_key: "status".to_owned(),
                    name: "Status".to_owned(),
                    field_type: "single_select".to_owned(),
                    purpose: "Lifecycle status of the asset".to_owned(),
                    is_primary: false,
                    is_required: false,
                    options: vec![
                        "Active".to_owned(),
                        "Expiring Soon".to_owned(),
                        "Paused".to_owned(),
                        "Retired".to_owned(),
                    ],
                    config: json!({}),
                    formula_expression: None,
                    relation_target_table_key: None,
                    relation: None,
                    rollup: None,
                    lookup: None,
                },
                BlueprintFieldDraft {
                    field_key: "monthly_fee".to_owned(),
                    name: "Monthly Fee".to_owned(),
                    field_type: "currency".to_owned(),
                    purpose: "Recurring monthly cost in ISO currency".to_owned(),
                    is_primary: false,
                    is_required: false,
                    options: Vec::new(),
                    config: json!({ "default_currency": "USD", "currency": "USD" }),
                    formula_expression: None,
                    relation_target_table_key: None,
                    relation: None,
                    rollup: None,
                    lookup: None,
                },
                BlueprintFieldDraft {
                    field_key: "due_date".to_owned(),
                    name: "Due Date".to_owned(),
                    field_type: "date".to_owned(),
                    purpose: "Next renewal or expiration date".to_owned(),
                    is_primary: false,
                    is_required: false,
                    options: Vec::new(),
                    config: json!({}),
                    formula_expression: None,
                    relation_target_table_key: None,
                    relation: None,
                    rollup: None,
                    lookup: None,
                },
                BlueprintFieldDraft {
                    field_key: "vendor".to_owned(),
                    name: "Vendor".to_owned(),
                    field_type: "relation".to_owned(),
                    purpose: "Bidirectional link to owning Vendor record".to_owned(),
                    is_primary: false,
                    is_required: false,
                    options: Vec::new(),
                    config: json!({}),
                    formula_expression: None,
                    relation_target_table_key: Some("vendors".to_owned()),
                    relation: Some(BlueprintRelationSpec {
                        target_table_key: "vendors".to_owned(),
                        cardinality: Some("many_to_one".to_owned()),
                        is_bidirectional: Some(true),
                        inverse_field_name: Some("Assets".to_owned()),
                        inverse_field_key: Some("assets".to_owned()),
                    }),
                    rollup: None,
                    lookup: None,
                },
                BlueprintFieldDraft {
                    field_key: "annual_fee".to_owned(),
                    name: "Annual Fee".to_owned(),
                    field_type: "formula".to_owned(),
                    purpose: "Calculated annualized fee (monthly_fee * 12)".to_owned(),
                    is_primary: false,
                    is_required: false,
                    options: Vec::new(),
                    config: json!({}),
                    formula_expression: Some("{monthly_fee} * 12".to_owned()),
                    relation_target_table_key: None,
                    relation: None,
                    rollup: None,
                    lookup: None,
                },
                BlueprintFieldDraft {
                    field_key: "billing_month".to_owned(),
                    name: "Billing Month".to_owned(),
                    field_type: "formula".to_owned(),
                    purpose: "YYYY-MM bucket derived from due_date for monthly grouping".to_owned(),
                    is_primary: false,
                    is_required: false,
                    options: Vec::new(),
                    config: json!({}),
                    formula_expression: Some("FORMAT_DATE({due_date}, \"YYYY-MM\")".to_owned()),
                    relation_target_table_key: None,
                    relation: None,
                    rollup: None,
                    lookup: None,
                },
            ],
            views: vec![
                BlueprintViewDraft {
                    view_key: "assets_all".to_owned(),
                    name: "All Assets".to_owned(),
                    view_type: "grid".to_owned(),
                    scope: None,
                    is_default: true,
                    group_by_field_key: None,
                    sort_field_key: Some("due_date".to_owned()),
                    sort_direction: Some("asc".to_owned()),
                    filter_field_key: None,
                    filter_op: None,
                    filter_value: None,
                },
                BlueprintViewDraft {
                    view_key: "assets_monthly".to_owned(),
                    name: "Monthly Fee Breakdown".to_owned(),
                    view_type: "grid".to_owned(),
                    scope: None,
                    is_default: false,
                    group_by_field_key: Some("billing_month".to_owned()),
                    sort_field_key: Some("monthly_fee".to_owned()),
                    sort_direction: Some("desc".to_owned()),
                    filter_field_key: None,
                    filter_op: None,
                    filter_value: None,
                },
                BlueprintViewDraft {
                    view_key: "assets_due_soon".to_owned(),
                    name: "Due Soon".to_owned(),
                    view_type: "grid".to_owned(),
                    scope: None,
                    is_default: false,
                    group_by_field_key: None,
                    sort_field_key: Some("due_date".to_owned()),
                    sort_direction: Some("asc".to_owned()),
                    filter_field_key: Some("status".to_owned()),
                    filter_op: Some("neq".to_owned()),
                    filter_value: Some(json!("Retired")),
                },
            ],
            sample_records: asset_samples,
        },
    ]
}

fn normalize_blueprint_tables(
    raw_tables: Vec<BlueprintTableDraft>,
    include_samples: bool,
) -> Vec<BlueprintTableDraft> {
    let mut tables = if raw_tables.is_empty() {
        build_asset_vendor_blueprint(include_samples)
    } else {
        raw_tables
    };

    for (t_idx, tbl) in tables.iter_mut().enumerate() {
        if tbl.table_key.trim().is_empty() {
            tbl.table_key = slugify_key(&tbl.name, "tbl", t_idx);
        } else {
            tbl.table_key = tbl.table_key.trim().to_owned();
        }
        tbl.name = tbl.name.trim().to_owned();
        if !include_samples {
            tbl.sample_records.clear();
        }
        if tbl.fields.is_empty() {
            tbl.fields.push(BlueprintFieldDraft {
                field_key: "name".to_owned(),
                name: "Name".to_owned(),
                field_type: "text".to_owned(),
                purpose: "Primary display field".to_owned(),
                is_primary: true,
                is_required: true,
                options: Vec::new(),
                config: json!({}),
                formula_expression: None,
                relation_target_table_key: None,
                relation: None,
                rollup: None,
                lookup: None,
            });
        }
        for (f_idx, f) in tbl.fields.iter_mut().enumerate() {
            if f.field_key.trim().is_empty() {
                f.field_key = slugify_key(&f.name, "fld", f_idx);
            } else {
                f.field_key = f.field_key.trim().to_owned();
            }
            f.name = f.name.trim().to_owned();
            f.field_type = f.field_type.trim().to_ascii_lowercase();
            // Support convenience shorthand `relation_target_table_key` when `relation` is omitted.
            if f.field_type == "relation"
                && f.relation.is_none()
                && let Some(ref target_key) = f.relation_target_table_key
                && !target_key.trim().is_empty()
            {
                f.relation = Some(BlueprintRelationSpec {
                    target_table_key: target_key.trim().to_owned(),
                    cardinality: Some("many_to_one".to_owned()),
                    is_bidirectional: Some(true),
                    inverse_field_name: Some(tbl.name.clone()),
                    inverse_field_key: Some(tbl.table_key.clone()),
                });
            }
            if let Some(ref rel) = f.relation
                && f.relation_target_table_key.is_none()
            {
                f.relation_target_table_key = Some(rel.target_table_key.clone());
            }
        }
        if !tbl.fields.iter().any(|f| f.is_primary)
            && let Some(first_base) = tbl.fields.iter_mut().find(|f| {
                !matches!(
                    f.field_type.as_str(),
                    "relation" | "lookup" | "rollup" | "formula"
                )
            })
        {
            first_base.is_primary = true;
        }
        if tbl.views.is_empty() {
            tbl.views.push(BlueprintViewDraft {
                view_key: format!("{}_default", tbl.table_key),
                name: format!("All {}", tbl.name),
                view_type: "grid".to_owned(),
                scope: None,
                is_default: true,
                group_by_field_key: None,
                sort_field_key: None,
                sort_direction: None,
                filter_field_key: None,
                filter_op: None,
                filter_value: None,
            });
        } else {
            for (v_idx, vw) in tbl.views.iter_mut().enumerate() {
                if vw.view_key.trim().is_empty() {
                    vw.view_key = slugify_key(&vw.name, "vw", v_idx);
                }
                if vw.view_type.trim().is_empty() {
                    vw.view_type = "grid".to_owned();
                }
            }
        }
    }

    tables
}

struct ValidatedBlueprintMeta {
    conflicts: Vec<BlueprintConflict>,
    formula_validations: Vec<FormulaValidationSummary>,
    /// Topological creation order of formula fields per table: `table_key -> Vec<field_key>`.
    formula_order_by_table: HashMap<String, Vec<String>>,
}

fn validate_blueprint_tables(
    tables: &[BlueprintTableDraft],
    existing_table_names: &BTreeSet<String>,
) -> Result<ValidatedBlueprintMeta, AiTableBlueprintError> {
    if tables.is_empty() {
        return Err(AiTableBlueprintError::InvalidInput(
            "at least one table is required in blueprint".to_owned(),
        ));
    }

    let mut conflicts = Vec::new();
    let mut table_keys = BTreeSet::new();
    let mut table_map: HashMap<&str, &BlueprintTableDraft> = HashMap::new();

    for tbl in tables {
        if tbl.name.trim().is_empty() {
            return Err(AiTableBlueprintError::InvalidInput(format!(
                "table '{}' must have a non-empty name",
                tbl.table_key
            )));
        }
        if !table_keys.insert(tbl.table_key.clone()) {
            return Err(AiTableBlueprintError::InvalidInput(format!(
                "duplicate table_key '{}'",
                tbl.table_key
            )));
        }
        table_map.insert(tbl.table_key.as_str(), tbl);
        if existing_table_names.contains(&tbl.name.to_ascii_lowercase()) {
            conflicts.push(BlueprintConflict {
                severity: "warning".to_owned(),
                kind: "duplicate_table_name".to_owned(),
                table_key: Some(tbl.table_key.clone()),
                field_key: None,
                message: format!(
                    "A table named '{}' already exists in this project; committing will create a separate table.",
                    tbl.name
                ),
            });
        }
    }

    // Collect synthetic inverse relation fields declared on target tables by bidirectional relations.
    let mut synthetic_inverse_fields: HashMap<String, Vec<(String, String, String)>> =
        HashMap::new();
    for tbl in tables {
        let mut field_keys = BTreeSet::new();
        for f in &tbl.fields {
            if f.name.trim().is_empty() {
                return Err(AiTableBlueprintError::InvalidInput(format!(
                    "field '{}' in table '{}' must have a non-empty name",
                    f.field_key, tbl.table_key
                )));
            }
            if !field_keys.insert(f.field_key.clone()) {
                return Err(AiTableBlueprintError::InvalidInput(format!(
                    "duplicate field_key '{}' in table '{}'",
                    f.field_key, tbl.table_key
                )));
            }
            if !ALLOWED_FIELD_TYPES.contains(&f.field_type.as_str()) {
                return Err(AiTableBlueprintError::InvalidInput(format!(
                    "unsupported field_type '{}' on '{}.{}'",
                    f.field_type, tbl.table_key, f.field_key
                )));
            }
            if f.field_type == "relation" {
                let Some(ref rel) = f.relation else {
                    return Err(AiTableBlueprintError::InvalidInput(format!(
                        "relation field '{}.{}' requires relation spec",
                        tbl.table_key, f.field_key
                    )));
                };
                if !table_map.contains_key(rel.target_table_key.as_str()) {
                    return Err(AiTableBlueprintError::InvalidInput(format!(
                        "relation field '{}.{}' references unknown target table '{}'",
                        tbl.table_key, f.field_key, rel.target_table_key
                    )));
                }
                if rel.is_bidirectional.unwrap_or(false) {
                    let inv_key = rel
                        .inverse_field_key
                        .clone()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| tbl.table_key.clone());
                    let inv_name = rel
                        .inverse_field_name
                        .clone()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| tbl.name.clone());
                    synthetic_inverse_fields
                        .entry(rel.target_table_key.clone())
                        .or_default()
                        .push((inv_key, inv_name, tbl.table_key.clone()));
                }
            }
        }
    }

    // Build per-table FieldSchemaRef lists and global node metadata for formula compilation & DFS cycle detection.
    let mut schemas_by_table: HashMap<String, Vec<FieldSchemaRef>> = HashMap::new();
    let mut relation_target_by_node: HashMap<String, String> = HashMap::new();
    let mut node_labels: HashMap<String, String> = HashMap::new();

    for tbl in tables {
        let mut refs = Vec::new();
        for f in &tbl.fields {
            let node_id = format!("{}::{}", tbl.table_key, f.field_key);
            node_labels.insert(node_id.clone(), format!("{}.{}", tbl.name, f.name));
            let mut target_table_fields = HashMap::new();
            if f.field_type == "relation"
                && let Some(ref rel) = f.relation
                && let Some(target_tbl) = table_map.get(rel.target_table_key.as_str())
            {
                relation_target_by_node.insert(node_id, rel.target_table_key.clone());
                for tf in &target_tbl.fields {
                    target_table_fields.insert(
                        tf.field_key.clone(),
                        (tf.name.clone(), tf.field_type.clone(), false),
                    );
                }
            }
            let currency_code = f
                .config
                .get("currency")
                .and_then(Value::as_str)
                .map(str::to_owned);
            refs.push(FieldSchemaRef {
                field_uid: f.field_key.clone(),
                name: f.name.clone(),
                field_type: f.field_type.clone(),
                is_sensitive: false,
                currency_code,
                target_table_fields,
            });
        }
        if let Some(inv_list) = synthetic_inverse_fields.get(&tbl.table_key) {
            for (inv_key, inv_name, src_tkey) in inv_list {
                let node_id = format!("{}::{}", tbl.table_key, inv_key);
                node_labels.insert(node_id.clone(), format!("{}.{}", tbl.name, inv_name));
                relation_target_by_node.insert(node_id, src_tkey.clone());
                let mut target_table_fields = HashMap::new();
                if let Some(src_tbl) = table_map.get(src_tkey.as_str()) {
                    for sf in &src_tbl.fields {
                        target_table_fields.insert(
                            sf.field_key.clone(),
                            (sf.name.clone(), sf.field_type.clone(), false),
                        );
                    }
                }
                refs.push(FieldSchemaRef {
                    field_uid: inv_key.clone(),
                    name: inv_name.clone(),
                    field_type: "relation".to_owned(),
                    is_sensitive: false,
                    currency_code: None,
                    target_table_fields,
                });
            }
        }
        schemas_by_table.insert(tbl.table_key.clone(), refs);
    }

    // Build global dependency graph across all formulas, rollups, and lookups and validate every formula.
    let mut dep_graph: HashMap<String, Vec<String>> = HashMap::new();
    let mut formula_validations = Vec::new();
    let mut formula_deps_per_table: HashMap<String, HashMap<String, Vec<String>>> = HashMap::new();

    for tbl in tables {
        let schema = &schemas_by_table[&tbl.table_key];
        for f in &tbl.fields {
            let consumer_node = format!("{}::{}", tbl.table_key, f.field_key);
            match f.field_type.as_str() {
                "rollup" => {
                    let Some(ref rspec) = f.rollup else {
                        return Err(AiTableBlueprintError::InvalidInput(format!(
                            "rollup field '{}.{}' requires rollup spec",
                            tbl.table_key, f.field_key
                        )));
                    };
                    let rel_node = format!("{}::{}", tbl.table_key, rspec.relation_field_key);
                    let Some(target_tkey) = relation_target_by_node.get(&rel_node) else {
                        return Err(AiTableBlueprintError::InvalidInput(format!(
                            "rollup field '{}.{}' references unknown relation field '{}'",
                            tbl.table_key, f.field_key, rspec.relation_field_key
                        )));
                    };
                    let mut deps = vec![rel_node];
                    if let Some(ref tf_key) = rspec.target_field_key {
                        deps.push(format!("{target_tkey}::{tf_key}"));
                    }
                    if let Some(cycle) =
                        detect_dependency_cycle(&consumer_node, &deps, &dep_graph, &node_labels)
                    {
                        return Err(AiTableBlueprintError::CircularFormula {
                            cycle_path: cycle.cycle_field_uids,
                            cycle_display: cycle.cycle_path_display.clone(),
                            message: format!(
                                "Circular dependency detected: {}",
                                cycle.cycle_path_display
                            ),
                        });
                    }
                    dep_graph.insert(consumer_node, deps);
                }
                "lookup" => {
                    let Some(ref lspec) = f.lookup else {
                        return Err(AiTableBlueprintError::InvalidInput(format!(
                            "lookup field '{}.{}' requires lookup spec",
                            tbl.table_key, f.field_key
                        )));
                    };
                    let rel_node = format!("{}::{}", tbl.table_key, lspec.relation_field_key);
                    let Some(target_tkey) = relation_target_by_node.get(&rel_node) else {
                        return Err(AiTableBlueprintError::InvalidInput(format!(
                            "lookup field '{}.{}' references unknown relation field '{}'",
                            tbl.table_key, f.field_key, lspec.relation_field_key
                        )));
                    };
                    let deps = vec![
                        rel_node,
                        format!("{target_tkey}::{}", lspec.target_field_key),
                    ];
                    if let Some(cycle) =
                        detect_dependency_cycle(&consumer_node, &deps, &dep_graph, &node_labels)
                    {
                        return Err(AiTableBlueprintError::CircularFormula {
                            cycle_path: cycle.cycle_field_uids,
                            cycle_display: cycle.cycle_path_display.clone(),
                            message: format!(
                                "Circular dependency detected: {}",
                                cycle.cycle_path_display
                            ),
                        });
                    }
                    dep_graph.insert(consumer_node, deps);
                }
                "formula" => {
                    let expr = f
                        .formula_expression
                        .as_deref()
                        .or_else(|| f.config.get("expression").and_then(Value::as_str))
                        .map(str::trim)
                        .unwrap_or("");
                    if expr.is_empty() {
                        return Err(AiTableBlueprintError::FormulaInvalid {
                            field_key: f.field_key.clone(),
                            code: "formula.empty".to_owned(),
                            message: format!(
                                "Formula field '{}.{}' requires a non-empty expression",
                                tbl.table_key, f.field_key
                            ),
                        });
                    }
                    let compiled = compile_formula(expr, schema).map_err(|diag| {
                        AiTableBlueprintError::FormulaInvalid {
                            field_key: f.field_key.clone(),
                            code: diag.code,
                            message: diag.message_en,
                        }
                    })?;

                    let mut deps: Vec<String> = Vec::new();
                    let mut same_table_deps: Vec<String> = Vec::new();
                    for ref_uid in &compiled.referenced_field_uids {
                        deps.push(format!("{}::{}", tbl.table_key, ref_uid));
                        same_table_deps.push(ref_uid.clone());
                    }
                    for (rel_uid, target_fuid) in &compiled.cross_table_refs {
                        let rel_node = format!("{}::{}", tbl.table_key, rel_uid);
                        if let Some(target_tkey) = relation_target_by_node.get(&rel_node) {
                            deps.push(format!("{target_tkey}::{target_fuid}"));
                        }
                    }

                    if let Some(cycle) =
                        detect_dependency_cycle(&consumer_node, &deps, &dep_graph, &node_labels)
                    {
                        return Err(AiTableBlueprintError::CircularFormula {
                            cycle_path: cycle.cycle_field_uids,
                            cycle_display: cycle.cycle_path_display.clone(),
                            message: format!(
                                "Circular formula detected: {}",
                                cycle.cycle_path_display
                            ),
                        });
                    }

                    dep_graph.insert(consumer_node, deps);
                    formula_deps_per_table
                        .entry(tbl.table_key.clone())
                        .or_default()
                        .insert(f.field_key.clone(), same_table_deps);
                    formula_validations.push(FormulaValidationSummary {
                        table_key: tbl.table_key.clone(),
                        field_key: f.field_key.clone(),
                        field_name: f.name.clone(),
                        expression: expr.to_owned(),
                        valid: true,
                        inferred_type: compiled.inferred_type.as_str().to_owned(),
                        dependencies: compiled.referenced_field_uids,
                    });
                }
                _ => {}
            }
        }
    }

    // Compute topological creation order for formula fields within each table (Kahn's algorithm).
    let mut formula_order_by_table: HashMap<String, Vec<String>> = HashMap::new();
    for (tkey, fdeps) in formula_deps_per_table {
        let formula_set: BTreeSet<String> = fdeps.keys().cloned().collect();
        let mut in_deg: BTreeMap<String, usize> =
            formula_set.iter().map(|k| (k.clone(), 0)).collect();
        let mut rev: HashMap<String, Vec<String>> = HashMap::new();
        for (consumer, deps) in &fdeps {
            for dep in deps {
                if formula_set.contains(dep) {
                    *in_deg.entry(consumer.clone()).or_insert(0) += 1;
                    rev.entry(dep.clone()).or_default().push(consumer.clone());
                }
            }
        }
        let mut q: VecDeque<String> = in_deg
            .iter()
            .filter(|(_, d)| **d == 0)
            .map(|(k, _)| k.clone())
            .collect();
        let mut ordered = Vec::with_capacity(formula_set.len());
        while let Some(node) = q.pop_front() {
            ordered.push(node.clone());
            if let Some(consumers) = rev.get(&node) {
                for c in consumers {
                    if let Some(d) = in_deg.get_mut(c) {
                        *d = d.saturating_sub(1);
                        if *d == 0 {
                            q.push_back(c.clone());
                        }
                    }
                }
            }
        }
        formula_order_by_table.insert(tkey, ordered);
    }

    Ok(ValidatedBlueprintMeta {
        conflicts,
        formula_validations,
        formula_order_by_table,
    })
}

fn rewrite_formula_keys_to_uids(
    expression: &str,
    field_key_to_uid: &HashMap<String, String>,
    field_name_to_uid: &HashMap<String, String>,
) -> String {
    let mut out = String::with_capacity(expression.len() + 32);
    let chars: Vec<char> = expression.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '{' {
            let mut j = i + 1;
            let mut token = String::new();
            while j < chars.len() && chars[j] != '}' {
                token.push(chars[j]);
                j += 1;
            }
            if j < chars.len() && chars[j] == '}' {
                let trimmed = token.trim();
                let resolved = field_key_to_uid
                    .get(trimmed)
                    .or_else(|| field_name_to_uid.get(trimmed))
                    .map(String::as_str)
                    .unwrap_or(trimmed);
                out.push('{');
                out.push_str(resolved);
                out.push('}');
                i = j + 1;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn parse_filter_operator(raw: &str) -> FilterOperator {
    match raw.trim().to_ascii_lowercase().as_str() {
        "eq" | "=" | "==" => FilterOperator::Eq,
        "neq" | "!=" => FilterOperator::Neq,
        "contains" => FilterOperator::Contains,
        "not_contains" => FilterOperator::NotContains,
        "in" => FilterOperator::In,
        "not_in" => FilterOperator::NotIn,
        "is_empty" => FilterOperator::IsEmpty,
        "is_not_empty" => FilterOperator::IsNotEmpty,
        "gt" | ">" => FilterOperator::Gt,
        "gte" | ">=" => FilterOperator::Gte,
        "lt" | "<" => FilterOperator::Lt,
        "lte" | "<=" => FilterOperator::Lte,
        _ => FilterOperator::Eq,
    }
}

struct StoredBlueprintRow {
    blueprint_uid: String,
    plan_uid: Option<String>,
    project_uid: String,
    initiator_uid: String,
    idempotency_key: Option<String>,
    prompt_text: String,
    draft_schema_json: String,
    conflicts_json: String,
    formula_validations_json: String,
    created_table_uids_json: String,
    created_tables_json: String,
    created_sample_count: i64,
    status: String,
    created_at_ms: i64,
    updated_at_ms: i64,
}

fn hydrate_blueprint(row: StoredBlueprintRow) -> TableBlueprintDetail {
    let draft_schema: BlueprintDraftSchema =
        serde_json::from_str(&row.draft_schema_json).unwrap_or_default();
    let conflicts: Vec<BlueprintConflict> =
        serde_json::from_str(&row.conflicts_json).unwrap_or_default();
    let formula_validations: Vec<FormulaValidationSummary> =
        serde_json::from_str(&row.formula_validations_json).unwrap_or_default();
    let created_table_uids: Vec<String> =
        serde_json::from_str(&row.created_table_uids_json).unwrap_or_default();
    let created_tables: Vec<CreatedTableSummary> =
        serde_json::from_str(&row.created_tables_json).unwrap_or_default();
    TableBlueprintDetail {
        blueprint_uid: row.blueprint_uid,
        plan_uid: row.plan_uid,
        project_uid: row.project_uid,
        initiator_uid: row.initiator_uid,
        idempotency_key: row.idempotency_key,
        prompt: row.prompt_text,
        status: row.status,
        tables: draft_schema.tables.clone(),
        draft_schema,
        conflicts,
        formula_validations,
        created_table_uids,
        created_tables,
        created_sample_count: row.created_sample_count.max(0) as usize,
        created_at_ms: row.created_at_ms,
        updated_at_ms: row.updated_at_ms,
    }
}

fn load_blueprint_row(
    conn: &Connection,
    project_id: i64,
    blueprint_uid: &str,
) -> Result<Option<StoredBlueprintRow>, rusqlite::Error> {
    conn.query_row(
        "SELECT blueprint_uid, plan_uid, project_uid, initiator_uid, idempotency_key,
                prompt_text, draft_schema_json, conflicts_json, formula_validations_json,
                created_table_uids_json, created_tables_json, created_sample_count,
                status, created_at_ms, updated_at_ms
         FROM ai_table_blueprints
         WHERE project_id = ?1 AND blueprint_uid = ?2
         LIMIT 1",
        params![project_id, blueprint_uid],
        |r| {
            Ok(StoredBlueprintRow {
                blueprint_uid: r.get(0)?,
                plan_uid: r.get(1)?,
                project_uid: r.get(2)?,
                initiator_uid: r.get(3)?,
                idempotency_key: r.get(4)?,
                prompt_text: r.get(5)?,
                draft_schema_json: r.get(6)?,
                conflicts_json: r.get(7)?,
                formula_validations_json: r.get(8)?,
                created_table_uids_json: r.get(9)?,
                created_tables_json: r.get(10)?,
                created_sample_count: r.get(11)?,
                status: r.get(12)?,
                created_at_ms: r.get(13)?,
                updated_at_ms: r.get(14)?,
            })
        },
    )
    .optional()
}

fn load_blueprint_by_idempotency(
    conn: &Connection,
    project_id: i64,
    idempotency_key: &str,
) -> Result<Option<StoredBlueprintRow>, rusqlite::Error> {
    conn.query_row(
        "SELECT blueprint_uid, plan_uid, project_uid, initiator_uid, idempotency_key,
                prompt_text, draft_schema_json, conflicts_json, formula_validations_json,
                created_table_uids_json, created_tables_json, created_sample_count,
                status, created_at_ms, updated_at_ms
         FROM ai_table_blueprints
         WHERE project_id = ?1 AND idempotency_key = ?2
         LIMIT 1",
        params![project_id, idempotency_key],
        |r| {
            Ok(StoredBlueprintRow {
                blueprint_uid: r.get(0)?,
                plan_uid: r.get(1)?,
                project_uid: r.get(2)?,
                initiator_uid: r.get(3)?,
                idempotency_key: r.get(4)?,
                prompt_text: r.get(5)?,
                draft_schema_json: r.get(6)?,
                conflicts_json: r.get(7)?,
                formula_validations_json: r.get(8)?,
                created_table_uids_json: r.get(9)?,
                created_tables_json: r.get(10)?,
                created_sample_count: r.get(11)?,
                status: r.get(12)?,
                created_at_ms: r.get(13)?,
                updated_at_ms: r.get(14)?,
            })
        },
    )
    .optional()
}

#[derive(Clone)]
pub struct AiTableBlueprintService {
    pool: Arc<DbPool>,
    change_plans: AiChangePlanService,
    tables: TableService,
    relations: RelationService,
    views: TableViewsService,
}

impl AiTableBlueprintService {
    pub fn new(pool: Arc<DbPool>, change_plans: AiChangePlanService) -> Self {
        let tables = TableService::new(pool.clone());
        let relations = RelationService::new(pool.clone());
        let views = TableViewsService::new(pool.clone());
        Self {
            pool,
            change_plans,
            tables,
            relations,
            views,
        }
    }

    /// Preview an AI table blueprint (multi-table schema, options, relations, rollups,
    /// formulas, multiple default views, and optional isolated sample rows).
    /// Validates all field types, compiles all formulas, and rejects circular formulas
    /// with full cycle path BEFORE persisting anything. STRICT ZERO table/record writes!
    pub async fn preview_blueprint(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        project_uid: &str,
        input: PreviewTableBlueprintInput,
    ) -> Result<PreviewTableBlueprintResult, AiTableBlueprintError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let prompt = input.prompt.trim().to_owned();
        if prompt.is_empty() && input.tables.is_empty() {
            return Err(AiTableBlueprintError::InvalidInput(
                "prompt or tables draft must be provided".to_owned(),
            ));
        }
        let idem_key = input
            .idempotency_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let normalized_tables = normalize_blueprint_tables(input.tables, input.include_samples);

        // Check project write permissions and load existing table names for conflict reporting.
        let actor_r = actor.clone();
        let puid_r = puid.clone();
        let (project_id, existing_names) = self
            .pool
            .read(
                move |conn| -> Result<
                    Result<(i64, BTreeSet<String>), AiTableBlueprintError>,
                    DbError,
                > {
                    let Some((project_id, _)) = load_active_project(conn, &puid_r)? else {
                        return Ok(Err(AiTableBlueprintError::NotFound(format!(
                            "project not found: {puid_r}"
                        ))));
                    };
                    let access = load_subject_live_access(conn, Some(project_id), &actor_r)?;
                    let write_req = RequiredPermissionSpec {
                        requires_write: true,
                        requires_delete: false,
                        requires_project_admin: false,
                        action_kinds: Vec::new(),
                        executor_registered: false,
                    };
                    if !access.satisfies_write_permission(&write_req) {
                        return Ok(Err(AiTableBlueprintError::Forbidden(
                            "write permission required to preview AI table blueprint".to_owned(),
                        )));
                    }
                    let mut stmt = conn.prepare(
                    "SELECT name FROM tbl_tables WHERE project_id = ?1 AND deleted_at_ms IS NULL",
                )?;
                    let names: BTreeSet<String> = stmt
                        .query_map(params![project_id], |r| r.get::<_, String>(0))?
                        .collect::<Result<Vec<String>, _>>()?
                        .into_iter()
                        .map(|n| n.trim().to_ascii_lowercase())
                        .collect();
                    Ok(Ok((project_id, names)))
                },
            )
            .await??;

        // Validate field types, compile formulas, and detect same-table & cross-table cycles!
        let validated = validate_blueprint_tables(&normalized_tables, &existing_names)?;

        // Build itemized Change Plan preview (ZERO business writes!).
        let mut plan_items = Vec::new();
        for tbl in &normalized_tables {
            plan_items.push(CreateChangePlanItemInput {
                item_key: format!("tbl-create-{}", tbl.table_key),
                resource_kind: "tbl_table".to_owned(),
                resource_uid: None,
                action_kind: "create".to_owned(),
                risk_level: Some("normal".to_owned()),
                depends_on_keys: Vec::new(),
                source_refs: Vec::new(),
                before: Some(json!({})),
                after: json!({
                    "table_key": tbl.table_key,
                    "name": tbl.name,
                    "description": tbl.description,
                    "field_count": tbl.fields.len(),
                    "view_count": tbl.views.len(),
                    "sample_record_count": tbl.sample_records.len(),
                    "samples_isolated": true,
                }),
                amount_delta: None,
                token_usage_estimate: Some(120),
            });
        }

        let plan_title = if prompt.is_empty() {
            format!("AI Table Blueprint ({} tables)", normalized_tables.len())
        } else {
            let short: String = prompt.chars().take(64).collect();
            format!("AI Table Blueprint: {short}")
        };
        let plan = self
            .change_plans
            .create_plan(
                &actor,
                is_root_admin,
                request_id,
                &puid,
                CreateChangePlanInput {
                    session_uid: None,
                    executor_uid: None,
                    channel: Some("builtin_ai".to_owned()),
                    title: plan_title,
                    scope: json!({
                        "project_uid": puid,
                        "preset": input.preset,
                        "table_count": normalized_tables.len(),
                        "include_samples": input.include_samples,
                    }),
                    expires_in_secs: Some(1800),
                    source_inputs: Vec::new(),
                    items: plan_items,
                },
            )
            .await?;

        let items_page = self
            .change_plans
            .list_plan_items(
                &actor,
                is_root_admin,
                &puid,
                &plan.plan_uid,
                ListChangePlanItemsFilter {
                    limit: Some(100),
                    ..ListChangePlanItemsFilter::default()
                },
            )
            .await?;

        let blueprint_uid = new_uid("tbp")?;
        let now = now_ms();
        let draft_schema = BlueprintDraftSchema {
            tables: normalized_tables,
        };
        let draft_schema_json =
            serde_json::to_string(&draft_schema).unwrap_or_else(|_| "{}".to_owned());
        let conflicts_json =
            serde_json::to_string(&validated.conflicts).unwrap_or_else(|_| "[]".to_owned());
        let formula_validations_json = serde_json::to_string(&validated.formula_validations)
            .unwrap_or_else(|_| "[]".to_owned());

        let bp_uid_w = blueprint_uid.clone();
        let plan_uid_w = plan.plan_uid.clone();
        let puid_w = puid.clone();
        let actor_w = actor.clone();
        let idem_w = idem_key.clone();
        let prompt_w = prompt.clone();
        let ds_json_w = draft_schema_json.clone();
        let conf_json_w = conflicts_json.clone();
        let fv_json_w = formula_validations_json.clone();

        let stored_bp = self
            .pool
            .write(move |conn| -> Result<Result<TableBlueprintDetail, AiTableBlueprintError>, DbError> {
                if let Some(ref ik) = idem_w
                    && let Some(existing) = load_blueprint_by_idempotency(conn, project_id, ik)?
                {
                    return Ok(Ok(hydrate_blueprint(existing)));
                }
                conn.execute(
                    "INSERT INTO ai_table_blueprints (
                        blueprint_uid, plan_uid, project_id, project_uid, initiator_uid,
                        idempotency_key, prompt_text, draft_schema_json, conflicts_json,
                        formula_validations_json, created_table_uids_json, created_tables_json,
                        created_sample_count, status, created_at_ms, updated_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, '[]', '[]', 0, 'preview', ?11, ?11)",
                    params![
                        &bp_uid_w,
                        &plan_uid_w,
                        project_id,
                        &puid_w,
                        &actor_w,
                        idem_w.as_deref(),
                        &prompt_w,
                        &ds_json_w,
                        &conf_json_w,
                        &fv_json_w,
                        now,
                    ],
                )?;
                let row = load_blueprint_row(conn, project_id, &bp_uid_w)?
                    .ok_or_else(|| DbError::InvalidConfig("blueprint insert missing".to_owned()))?;
                Ok(Ok(hydrate_blueprint(row)))
            })
            .await??;

        Ok(PreviewTableBlueprintResult {
            blueprint: stored_bp,
            plan,
            items: items_page.items,
        })
    }

    pub async fn get_blueprint(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        project_uid: &str,
        blueprint_uid: &str,
    ) -> Result<TableBlueprintDetail, AiTableBlueprintError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let buid = blueprint_uid.trim().to_owned();

        self.pool
            .read(move |conn| -> Result<Result<TableBlueprintDetail, AiTableBlueprintError>, DbError> {
                let Some((project_id, _)) = load_active_project(conn, &puid)? else {
                    return Ok(Err(AiTableBlueprintError::NotFound(format!(
                        "project not found: {puid}"
                    ))));
                };
                let access = load_subject_live_access(conn, Some(project_id), &actor)?;
                if !is_root_admin && !access.is_root_admin && access.project_role.is_none() {
                    return Ok(Err(AiTableBlueprintError::Forbidden(
                        "project membership required to read table blueprint".to_owned(),
                    )));
                }
                let Some(row) = load_blueprint_row(conn, project_id, &buid)? else {
                    return Ok(Err(AiTableBlueprintError::NotFound(format!(
                        "table blueprint not found: {buid}"
                    ))));
                };
                Ok(Ok(hydrate_blueprint(row)))
            })
            .await?
    }

    /// Commit a validated table blueprint idempotently (`R01#2b/#2c`, `R07/7.5#1a/#1b/#1c`).
    /// Creates tables -> base fields/options -> relations -> rollups/lookups -> formulas -> views ->
    /// isolated `tbl_sample_records` ONLY (`tbl_records` remains empty with count == 0!).
    #[allow(clippy::too_many_arguments)]
    pub async fn commit_blueprint(
        &self,
        actor_uid: &str,
        actor_user_id: i64,
        is_root_admin: bool,
        request_id: &str,
        project_uid: &str,
        blueprint_uid: &str,
        input: CommitTableBlueprintInput,
    ) -> Result<CommitTableBlueprintResult, AiTableBlueprintError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let buid = blueprint_uid.trim().to_owned();
        let req_idem = input
            .idempotency_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let approval_uid_opt = input
            .approval_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        if !input.confirmed && approval_uid_opt.is_none() {
            return Err(AiTableBlueprintError::Forbidden(
                "explicit human confirmation (`confirmed: true`) or approved `approval_uid` is required to commit table blueprint".to_owned(),
            ));
        }

        struct CommitPrecheck {
            project_id: i64,
            blueprint: TableBlueprintDetail,
            is_admin: bool,
            effective_idem: Option<String>,
            replay_blueprint: Option<TableBlueprintDetail>,
        }

        let actor_r = actor.clone();
        let puid_r = puid.clone();
        let buid_r = buid.clone();
        let req_idem_r = req_idem.clone();
        let apr_r = approval_uid_opt.clone();

        let pre = self
            .pool
            .read(move |conn| -> Result<Result<CommitPrecheck, AiTableBlueprintError>, DbError> {
                let Some((project_id, _)) = load_active_project(conn, &puid_r)? else {
                    return Ok(Err(AiTableBlueprintError::NotFound(format!(
                        "project not found: {puid_r}"
                    ))));
                };
                let access = load_subject_live_access(conn, Some(project_id), &actor_r)?;
                let write_req = RequiredPermissionSpec {
                    requires_write: true,
                    requires_delete: false,
                    requires_project_admin: false,
                    action_kinds: Vec::new(),
                    executor_registered: false,
                };
                if !access.satisfies_write_permission(&write_req) {
                    return Ok(Err(AiTableBlueprintError::Forbidden(
                        "write permission required to commit AI table blueprint".to_owned(),
                    )));
                }
                if access.is_agent && apr_r.is_none() {
                    return Ok(Err(AiTableBlueprintError::Forbidden(
                        "agent accounts cannot self-confirm table blueprint commits; explicit human approval_uid is required".to_owned(),
                    )));
                }
                let is_admin = !access.is_agent
                    && (is_root_admin
                        || access.is_root_admin
                        || access.project_role.as_deref() == Some("project_admin"));

                let Some(bp_row) = load_blueprint_row(conn, project_id, &buid_r)? else {
                    return Ok(Err(AiTableBlueprintError::NotFound(format!(
                        "table blueprint not found: {buid_r}"
                    ))));
                };
                let bp = hydrate_blueprint(bp_row);

                let effective_idem = req_idem_r.or_else(|| bp.idempotency_key.clone());

                if bp.status == "committed" {
                    return Ok(Ok(CommitPrecheck {
                        project_id,
                        blueprint: bp.clone(),
                        is_admin,
                        effective_idem,
                        replay_blueprint: Some(bp),
                    }));
                }
                if bp.status == "canceled" {
                    return Ok(Err(AiTableBlueprintError::Conflict(
                        "cannot commit a canceled table blueprint".to_owned(),
                    )));
                }

                // Check idempotency key across committed blueprints in this project.
                if let Some(ref ik) = effective_idem
                    && let Some(other_row) = load_blueprint_by_idempotency(conn, project_id, ik)?
                {
                    let other_bp = hydrate_blueprint(other_row);
                    if other_bp.status == "committed" {
                        return Ok(Ok(CommitPrecheck {
                            project_id,
                            blueprint: other_bp.clone(),
                            is_admin,
                            effective_idem,
                            replay_blueprint: Some(other_bp),
                        }));
                    }
                }

                // If approval_uid is supplied, verify it is currently `approved` for this plan.
                if let Some(ref apruid) = apr_r {
                    let row: Option<(String, String)> = conn
                        .query_row(
                            "SELECT status, plan_uid FROM ai_approvals
                             WHERE project_id = ?1 AND approval_uid = ?2 LIMIT 1",
                            params![project_id, apruid],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    let Some((apr_status, apr_plan)) = row else {
                        return Ok(Err(AiTableBlueprintError::NotFound(format!(
                            "approval not found: {apruid}"
                        ))));
                    };
                    if apr_status != "approved" {
                        return Ok(Err(AiTableBlueprintError::Forbidden(format!(
                            "approval '{apruid}' is not approved (status='{apr_status}')"
                        ))));
                    }
                    if bp.plan_uid.as_deref() != Some(apr_plan.as_str()) {
                        return Ok(Err(AiTableBlueprintError::Conflict(
                            "approval does not match this table blueprint's change plan".to_owned(),
                        )));
                    }
                }

                Ok(Ok(CommitPrecheck {
                    project_id,
                    blueprint: bp,
                    is_admin,
                    effective_idem,
                    replay_blueprint: None,
                }))
            })
            .await??;

        if let Some(replayed) = pre.replay_blueprint {
            let real_cnt = self
                .count_real_records_for_tables(pre.project_id, &replayed.created_table_uids)
                .await?;
            return Ok(CommitTableBlueprintResult {
                created_tables: replayed.created_tables.clone(),
                created_table_uids: replayed.created_table_uids.clone(),
                created_sample_count: replayed.created_sample_count,
                real_record_count: real_cnt,
                blueprint: replayed,
                idempotent_replay: true,
            });
        }

        // Defensively re-validate formulas & cycles before creating any structures.
        let validated = validate_blueprint_tables(&pre.blueprint.tables, &BTreeSet::new())?;

        let mut table_uid_by_key: HashMap<String, String> = HashMap::new();
        let mut field_uid_by_table_and_key: HashMap<String, HashMap<String, String>> =
            HashMap::new();
        let mut field_name_by_table_and_key: HashMap<String, HashMap<String, String>> =
            HashMap::new();
        let mut view_uid_by_table_and_key: HashMap<String, HashMap<String, String>> =
            HashMap::new();

        // Phase 1: Create tables with base (non-relation, non-lookup, non-rollup, non-formula) fields.
        for tbl in &pre.blueprint.tables {
            let mut base_inputs = Vec::new();
            let mut base_keys = Vec::new();
            for f in &tbl.fields {
                if matches!(
                    f.field_type.as_str(),
                    "relation" | "lookup" | "rollup" | "formula"
                ) {
                    continue;
                }
                let mut cfg = if f.config.is_object() {
                    f.config.clone()
                } else {
                    json!({})
                };
                if !f.options.is_empty()
                    && matches!(
                        f.field_type.as_str(),
                        "single_select" | "multi_select" | "status"
                    )
                    && let Value::Object(ref mut map) = cfg
                {
                    let mut seen_opt_ids = BTreeSet::new();
                    let opts: Vec<Value> = f
                        .options
                        .iter()
                        .enumerate()
                        .map(|(i, label)| {
                            let clean = label.trim();
                            let opt_id =
                                if !clean.is_empty() && seen_opt_ids.insert(clean.to_owned()) {
                                    clean.to_owned()
                                } else {
                                    format!("opt_{}", i + 1)
                                };
                            json!({
                                "id": opt_id,
                                "label": clean,
                            })
                        })
                        .collect();
                    map.insert("options".to_owned(), Value::Array(opts));
                }
                base_inputs.push(CreateFieldInput {
                    name: f.name.clone(),
                    field_type: f.field_type.clone(),
                    description: f.purpose.clone(),
                    is_primary: f.is_primary,
                    is_required: f.is_required,
                    is_unique: false,
                    is_indexed: false,
                    default_value: None,
                    config: Some(cfg),
                });
                base_keys.push((f.field_key.clone(), f.name.clone()));
            }

            let created = self
                .tables
                .create_table(
                    &puid,
                    &tbl.name,
                    &tbl.description,
                    if base_inputs.is_empty() {
                        None
                    } else {
                        Some(base_inputs)
                    },
                    &actor,
                )
                .await?;
            table_uid_by_key.insert(tbl.table_key.clone(), created.table_uid.clone());

            let f_uid_map = field_uid_by_table_and_key
                .entry(tbl.table_key.clone())
                .or_default();
            let f_name_map = field_name_by_table_and_key
                .entry(tbl.table_key.clone())
                .or_default();
            for (idx, (fkey, fname)) in base_keys.iter().enumerate() {
                if let Some(created_f) = created.fields.get(idx) {
                    f_uid_map.insert(fkey.clone(), created_f.field_uid.clone());
                    f_name_map.insert(fname.clone(), created_f.field_uid.clone());
                }
            }
        }

        // Phase 2: Create relation fields (and record bidirectional inverse field UIDs on target tables).
        let mut relation_target_table_key: HashMap<(String, String), String> = HashMap::new();
        for tbl in &pre.blueprint.tables {
            let src_tuid = table_uid_by_key[&tbl.table_key].clone();
            for f in &tbl.fields {
                if f.field_type != "relation" {
                    continue;
                }
                let Some(ref rel) = f.relation else {
                    continue;
                };
                let target_tuid = table_uid_by_key[&rel.target_table_key].clone();
                let card = rel
                    .cardinality
                    .as_deref()
                    .and_then(|c| Cardinality::from_str(c).ok())
                    .unwrap_or(Cardinality::ManyToOne);
                let is_bidir = rel.is_bidirectional.unwrap_or(true);
                let inv_name = rel
                    .inverse_field_name
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| Some(tbl.name.clone()));
                let rel_view = self
                    .relations
                    .create_relation_field(
                        &puid,
                        &src_tuid,
                        &CreateRelationFieldInput {
                            name: f.name.clone(),
                            target_table_uid: target_tuid,
                            cardinality: card,
                            is_bidirectional: is_bidir,
                            inverse_field_name: inv_name.clone(),
                            description: f.purpose.clone(),
                        },
                        &actor,
                    )
                    .await?;

                field_uid_by_table_and_key
                    .entry(tbl.table_key.clone())
                    .or_default()
                    .insert(f.field_key.clone(), rel_view.relation_field_uid.clone());
                field_name_by_table_and_key
                    .entry(tbl.table_key.clone())
                    .or_default()
                    .insert(f.name.clone(), rel_view.relation_field_uid.clone());
                relation_target_table_key.insert(
                    (tbl.table_key.clone(), f.field_key.clone()),
                    rel.target_table_key.clone(),
                );

                if let Some(inv_fuid) = rel_view.inverse_field_uid {
                    let inv_key = rel
                        .inverse_field_key
                        .clone()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| tbl.table_key.clone());
                    let inv_label = inv_name.unwrap_or_else(|| tbl.name.clone());
                    field_uid_by_table_and_key
                        .entry(rel.target_table_key.clone())
                        .or_default()
                        .insert(inv_key.clone(), inv_fuid.clone());
                    field_name_by_table_and_key
                        .entry(rel.target_table_key.clone())
                        .or_default()
                        .insert(inv_label, inv_fuid);
                    relation_target_table_key.insert(
                        (rel.target_table_key.clone(), inv_key),
                        tbl.table_key.clone(),
                    );
                }
            }
        }

        // Phase 3: Create lookup & rollup fields now that relations & inverse fields exist.
        for tbl in &pre.blueprint.tables {
            let tuid = table_uid_by_key[&tbl.table_key].clone();
            for f in &tbl.fields {
                match f.field_type.as_str() {
                    "rollup" => {
                        let Some(ref rspec) = f.rollup else {
                            continue;
                        };
                        let rel_fuid = field_uid_by_table_and_key
                            .get(&tbl.table_key)
                            .and_then(|m| m.get(&rspec.relation_field_key))
                            .cloned()
                            .ok_or_else(|| {
                                AiTableBlueprintError::InvalidInput(format!(
                                    "rollup relation field '{}' not created",
                                    rspec.relation_field_key
                                ))
                            })?;
                        let target_tkey = relation_target_table_key
                            .get(&(tbl.table_key.clone(), rspec.relation_field_key.clone()))
                            .cloned()
                            .ok_or_else(|| {
                                AiTableBlueprintError::InvalidInput(format!(
                                    "cannot resolve target table for rollup '{}'",
                                    f.field_key
                                ))
                            })?;
                        let target_fuid = match &rspec.target_field_key {
                            Some(tf_key) => Some(
                                field_uid_by_table_and_key
                                    .get(&target_tkey)
                                    .and_then(|m| m.get(tf_key))
                                    .cloned()
                                    .ok_or_else(|| {
                                        AiTableBlueprintError::InvalidInput(format!(
                                            "rollup target field '{target_tkey}.{tf_key}' not found"
                                        ))
                                    })?,
                            ),
                            None => None,
                        };
                        let cfg = json!({
                            "relation_field_uid": rel_fuid,
                            "target_field_uid": target_fuid,
                            "op": rspec.op.trim().to_ascii_lowercase(),
                        });
                        let (created_f, _) = self
                            .tables
                            .add_field(
                                &puid,
                                &tuid,
                                CreateFieldInput {
                                    name: f.name.clone(),
                                    field_type: "rollup".to_owned(),
                                    description: f.purpose.clone(),
                                    is_primary: false,
                                    is_required: false,
                                    is_unique: false,
                                    is_indexed: false,
                                    default_value: None,
                                    config: Some(cfg),
                                },
                                None,
                                None,
                                &actor,
                            )
                            .await?;
                        field_uid_by_table_and_key
                            .entry(tbl.table_key.clone())
                            .or_default()
                            .insert(f.field_key.clone(), created_f.field_uid.clone());
                        field_name_by_table_and_key
                            .entry(tbl.table_key.clone())
                            .or_default()
                            .insert(f.name.clone(), created_f.field_uid);
                    }
                    "lookup" => {
                        let Some(ref lspec) = f.lookup else {
                            continue;
                        };
                        let rel_fuid = field_uid_by_table_and_key
                            .get(&tbl.table_key)
                            .and_then(|m| m.get(&lspec.relation_field_key))
                            .cloned()
                            .ok_or_else(|| {
                                AiTableBlueprintError::InvalidInput(format!(
                                    "lookup relation field '{}' not created",
                                    lspec.relation_field_key
                                ))
                            })?;
                        let target_tkey = relation_target_table_key
                            .get(&(tbl.table_key.clone(), lspec.relation_field_key.clone()))
                            .cloned()
                            .ok_or_else(|| {
                                AiTableBlueprintError::InvalidInput(format!(
                                    "cannot resolve target table for lookup '{}'",
                                    f.field_key
                                ))
                            })?;
                        let target_fuid = field_uid_by_table_and_key
                            .get(&target_tkey)
                            .and_then(|m| m.get(&lspec.target_field_key))
                            .cloned()
                            .ok_or_else(|| {
                                AiTableBlueprintError::InvalidInput(format!(
                                    "lookup target field '{target_tkey}.{}' not found",
                                    lspec.target_field_key
                                ))
                            })?;
                        let cfg = json!({
                            "relation_field_uid": rel_fuid,
                            "target_field_uid": target_fuid,
                        });
                        let (created_f, _) = self
                            .tables
                            .add_field(
                                &puid,
                                &tuid,
                                CreateFieldInput {
                                    name: f.name.clone(),
                                    field_type: "lookup".to_owned(),
                                    description: f.purpose.clone(),
                                    is_primary: false,
                                    is_required: false,
                                    is_unique: false,
                                    is_indexed: false,
                                    default_value: None,
                                    config: Some(cfg),
                                },
                                None,
                                None,
                                &actor,
                            )
                            .await?;
                        field_uid_by_table_and_key
                            .entry(tbl.table_key.clone())
                            .or_default()
                            .insert(f.field_key.clone(), created_f.field_uid.clone());
                        field_name_by_table_and_key
                            .entry(tbl.table_key.clone())
                            .or_default()
                            .insert(f.name.clone(), created_f.field_uid);
                    }
                    _ => {}
                }
            }
        }

        // Phase 4: Create formula fields in topological dependency order.
        for tbl in &pre.blueprint.tables {
            let tuid = table_uid_by_key[&tbl.table_key].clone();
            let ordered_keys: Vec<String> = validated
                .formula_order_by_table
                .get(&tbl.table_key)
                .cloned()
                .unwrap_or_else(|| {
                    tbl.fields
                        .iter()
                        .filter(|f| f.field_type == "formula")
                        .map(|f| f.field_key.clone())
                        .collect()
                });
            for fkey in ordered_keys {
                let Some(f) = tbl.fields.iter().find(|x| x.field_key == fkey) else {
                    continue;
                };
                let raw_expr = f
                    .formula_expression
                    .as_deref()
                    .or_else(|| f.config.get("expression").and_then(Value::as_str))
                    .unwrap_or("");
                let key_map = field_uid_by_table_and_key
                    .get(&tbl.table_key)
                    .cloned()
                    .unwrap_or_default();
                let name_map = field_name_by_table_and_key
                    .get(&tbl.table_key)
                    .cloned()
                    .unwrap_or_default();
                let rewritten = rewrite_formula_keys_to_uids(raw_expr, &key_map, &name_map);
                let (created_f, _) = self
                    .tables
                    .add_field(
                        &puid,
                        &tuid,
                        CreateFieldInput {
                            name: f.name.clone(),
                            field_type: "formula".to_owned(),
                            description: f.purpose.clone(),
                            is_primary: false,
                            is_required: false,
                            is_unique: false,
                            is_indexed: false,
                            default_value: None,
                            config: Some(json!({ "expression": rewritten })),
                        },
                        None,
                        None,
                        &actor,
                    )
                    .await?;
                field_uid_by_table_and_key
                    .entry(tbl.table_key.clone())
                    .or_default()
                    .insert(f.field_key.clone(), created_f.field_uid.clone());
                field_name_by_table_and_key
                    .entry(tbl.table_key.clone())
                    .or_default()
                    .insert(f.name.clone(), created_f.field_uid);
            }
        }

        // Phase 5: Create default & grouped/filtered views via `TableViewService::create_view`.
        let actor_ctx = ActorContext {
            user_id: actor_user_id,
            actor_uid: actor.clone(),
            actor_kind: "human".to_owned(),
        };
        let default_view_scope = if pre.is_admin { "shared" } else { "personal" };

        for tbl in &pre.blueprint.tables {
            let tuid = table_uid_by_key[&tbl.table_key].clone();
            let f_map = field_uid_by_table_and_key
                .get(&tbl.table_key)
                .cloned()
                .unwrap_or_default();
            for vw in &tbl.views {
                let mut cfg = ViewConfig::default();
                if let Some(ref gk) = vw.group_by_field_key
                    && let Some(fuid) = f_map.get(gk)
                {
                    cfg.groups.push(GroupLevelSpec {
                        field_uid: fuid.clone(),
                        direction: SortDirection::Asc,
                    });
                }
                if let Some(ref sk) = vw.sort_field_key
                    && let Some(fuid) = f_map.get(sk)
                {
                    let dir = if vw
                        .sort_direction
                        .as_deref()
                        .is_some_and(|d| d.eq_ignore_ascii_case("desc"))
                    {
                        SortDirection::Desc
                    } else {
                        SortDirection::Asc
                    };
                    cfg.sorts.push(SortSpec {
                        field_uid: fuid.clone(),
                        direction: dir,
                        nulls_last: true,
                    });
                }
                if let Some(ref fk) = vw.filter_field_key
                    && let Some(fuid) = f_map.get(fk)
                {
                    let op = parse_filter_operator(vw.filter_op.as_deref().unwrap_or("eq"));
                    cfg.filter = Some(FilterGroup {
                        logic: FilterLogic::And,
                        nodes: vec![FilterNode::Condition(FilterCondition {
                            field_uid: fuid.clone(),
                            operator: op,
                            value: vw.filter_value.clone(),
                            values: Vec::new(),
                            relative_date: None,
                        })],
                    });
                }

                let scope = match vw.scope.as_deref() {
                    Some("shared") if pre.is_admin => "shared".to_owned(),
                    Some("personal") => "personal".to_owned(),
                    _ => default_view_scope.to_owned(),
                };
                let created_view = self
                    .views
                    .create_view(
                        &puid,
                        &tuid,
                        CreateViewInput {
                            name: vw.name.clone(),
                            view_type: vw.view_type.clone(),
                            scope,
                            config: cfg,
                            is_default: vw.is_default,
                            allow_editor_update: pre.is_admin,
                        },
                        &actor_ctx,
                    )
                    .await?;
                view_uid_by_table_and_key
                    .entry(tbl.table_key.clone())
                    .or_default()
                    .insert(vw.view_key.clone(), created_view.view_uid);
            }
        }

        // Phase 6: Insert sample records strictly into `tbl_sample_records` (ZERO writes to `tbl_records`!).
        let now = now_ms();
        let mut created_tables = Vec::with_capacity(pre.blueprint.tables.len());
        let mut created_table_uids = Vec::with_capacity(pre.blueprint.tables.len());
        let mut total_samples_created = 0usize;

        let mut samples_to_insert: Vec<(String, String, String)> = Vec::new(); // (table_uid, sample_uid, values_json)
        for tbl in &pre.blueprint.tables {
            let tuid = table_uid_by_key[&tbl.table_key].clone();
            let f_map = field_uid_by_table_and_key
                .get(&tbl.table_key)
                .cloned()
                .unwrap_or_default();
            let v_map = view_uid_by_table_and_key
                .get(&tbl.table_key)
                .cloned()
                .unwrap_or_default();
            for row in &tbl.sample_records {
                let mut mapped_vals = Map::new();
                for (k, v) in &row.values {
                    let resolved_k = f_map.get(k).cloned().unwrap_or_else(|| k.clone());
                    mapped_vals.insert(resolved_k, v.clone());
                }
                let suid = new_uid("smp")?;
                let vjson = serde_json::to_string(&mapped_vals).unwrap_or_else(|_| "{}".to_owned());
                samples_to_insert.push((tuid.clone(), suid, vjson));
            }
            let scount = tbl.sample_records.len();
            total_samples_created += scount;
            created_table_uids.push(tuid.clone());
            created_tables.push(CreatedTableSummary {
                table_key: tbl.table_key.clone(),
                table_uid: tuid,
                name: tbl.name.clone(),
                field_uids: f_map,
                view_uids: v_map,
                sample_count: scount,
            });
        }

        let created_uids_json =
            serde_json::to_string(&created_table_uids).unwrap_or_else(|_| "[]".to_owned());
        let created_tables_json =
            serde_json::to_string(&created_tables).unwrap_or_else(|_| "[]".to_owned());
        let actor_w = actor.clone();
        let buid_w = buid.clone();
        let rid_w = request_id.to_owned();
        let eff_idem_w = pre.effective_idem.clone();
        let plan_uid_w = pre.blueprint.plan_uid.clone();
        let apr_w = approval_uid_opt.clone();
        let proj_id = pre.project_id;
        let sample_count_i64 = total_samples_created as i64;

        let committed_bp = self
            .pool
            .write(move |conn| -> Result<Result<TableBlueprintDetail, AiTableBlueprintError>, DbError> {
                let tx = conn.transaction()?;
                for (tuid, suid, vjson) in &samples_to_insert {
                    let table_id: i64 = tx.query_row(
                        "SELECT id FROM tbl_tables WHERE project_id = ?1 AND table_uid = ?2",
                        params![proj_id, tuid],
                        |r| r.get(0),
                    )?;
                    tx.execute(
                        "INSERT INTO tbl_sample_records (
                            sample_uid, table_id, values_json, created_by_uid, created_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5)",
                        params![suid, table_id, vjson, &actor_w, now],
                    )?;
                }

                tx.execute(
                    "UPDATE ai_table_blueprints
                     SET status = 'committed',
                         idempotency_key = COALESCE(?1, idempotency_key),
                         created_table_uids_json = ?2,
                         created_tables_json = ?3,
                         created_sample_count = ?4,
                         updated_at_ms = ?5
                     WHERE project_id = ?6 AND blueprint_uid = ?7",
                    params![
                        eff_idem_w.as_deref(),
                        &created_uids_json,
                        &created_tables_json,
                        sample_count_i64,
                        now,
                        proj_id,
                        &buid_w,
                    ],
                )?;

                if let Some(ref pluid) = plan_uid_w {
                    tx.execute(
                        "UPDATE ai_change_plans SET status = 'succeeded', updated_at_ms = ?1
                         WHERE plan_uid = ?2 AND status IN ('draft', 'pending_approval', 'approved')",
                        params![now, pluid],
                    )?;
                }
                if let Some(ref apruid) = apr_w {
                    tx.execute(
                        "UPDATE ai_approvals
                         SET status = 'consumed', consumed_at_ms = ?1, updated_at_ms = ?1
                         WHERE project_id = ?2 AND approval_uid = ?3 AND status = 'approved'",
                        params![now, proj_id, apruid],
                    )?;
                }

                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ai.table_blueprint_committed', 'allowed', ?3, ?4)",
                    params![
                        &rid_w,
                        &actor_w,
                        format!(
                            "blueprint_uid={buid_w} tables={} samples={sample_count_i64}",
                            created_table_uids.len()
                        ),
                        now.to_string(),
                    ],
                )?;
                tx.commit()?;

                let row = load_blueprint_row(conn, proj_id, &buid_w)?
                    .ok_or_else(|| DbError::InvalidConfig("committed blueprint missing".to_owned()))?;
                Ok(Ok(hydrate_blueprint(row)))
            })
            .await??;

        let real_record_count = self
            .count_real_records_for_tables(pre.project_id, &committed_bp.created_table_uids)
            .await?;

        Ok(CommitTableBlueprintResult {
            created_tables: committed_bp.created_tables.clone(),
            created_table_uids: committed_bp.created_table_uids.clone(),
            created_sample_count: committed_bp.created_sample_count,
            real_record_count,
            blueprint: committed_bp,
            idempotent_replay: false,
        })
    }

    async fn count_real_records_for_tables(
        &self,
        project_id: i64,
        table_uids: &[String],
    ) -> Result<usize, AiTableBlueprintError> {
        let uids = table_uids.to_vec();
        let cnt: i64 = self
            .pool
            .read(move |conn| {
                let mut total = 0_i64;
                for tuid in &uids {
                    let c: i64 = conn
                        .query_row(
                            "SELECT COUNT(*)
                             FROM tbl_records r
                             JOIN tbl_tables t ON t.id = r.table_id
                             WHERE t.project_id = ?1 AND t.table_uid = ?2
                               AND r.deleted_at_ms IS NULL AND t.deleted_at_ms IS NULL",
                            params![project_id, tuid],
                            |r| r.get(0),
                        )
                        .unwrap_or(0);
                    total += c;
                }
                Ok(total)
            })
            .await?;
        Ok(cnt.max(0) as usize)
    }

    /// List isolated sample records for a table (`tbl_sample_records`, strictly separate from `tbl_records`).
    pub async fn list_sample_records(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        table_uid: &str,
    ) -> Result<SampleRecordsListResult, AiTableBlueprintError> {
        let actor = actor_uid.trim().to_owned();
        let tuid = table_uid.trim().to_owned();

        self.pool
            .read(
                move |conn| -> Result<
                    Result<SampleRecordsListResult, AiTableBlueprintError>,
                    DbError,
                > {
                    let tbl_row: Option<(i64, i64)> = conn
                        .query_row(
                            "SELECT id, project_id FROM tbl_tables
                         WHERE table_uid = ?1 AND deleted_at_ms IS NULL LIMIT 1",
                            params![&tuid],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    let Some((table_id, project_id)) = tbl_row else {
                        return Ok(Err(AiTableBlueprintError::NotFound(format!(
                            "table not found: {tuid}"
                        ))));
                    };
                    let access = load_subject_live_access(conn, Some(project_id), &actor)?;
                    if !is_root_admin && !access.is_root_admin && access.project_role.is_none() {
                        return Ok(Err(AiTableBlueprintError::Forbidden(
                            "project membership required to read sample records".to_owned(),
                        )));
                    }

                    let mut stmt = conn.prepare(
                        "SELECT sample_uid, values_json, created_by_uid, created_at_ms
                     FROM tbl_sample_records
                     WHERE table_id = ?1
                     ORDER BY id ASC",
                    )?;
                    let rows: Vec<SampleRecordItem> = stmt
                        .query_map(params![table_id], |r| {
                            let vjson: String = r.get(1)?;
                            let values = match serde_json::from_str::<Value>(&vjson) {
                                Ok(Value::Object(m)) => m,
                                _ => Map::new(),
                            };
                            Ok(SampleRecordItem {
                                sample_uid: r.get(0)?,
                                table_uid: tuid.clone(),
                                values,
                                created_by_uid: r.get(2)?,
                                created_at_ms: r.get(3)?,
                            })
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    let total = rows.len();
                    Ok(Ok(SampleRecordsListResult {
                        table_uid: tuid,
                        is_sample_isolated: true,
                        items: rows.clone(),
                        sample_records: rows,
                        total,
                    }))
                },
            )
            .await?
    }

    /// Delete a single isolated sample record from `tbl_sample_records`.
    pub async fn delete_sample_record(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        table_uid: &str,
        sample_uid: &str,
    ) -> Result<bool, AiTableBlueprintError> {
        let actor = actor_uid.trim().to_owned();
        let tuid = table_uid.trim().to_owned();
        let suid = sample_uid.trim().to_owned();

        self.pool
            .write(
                move |conn| -> Result<Result<bool, AiTableBlueprintError>, DbError> {
                    let tbl_row: Option<(i64, i64)> = conn
                        .query_row(
                            "SELECT id, project_id FROM tbl_tables
                         WHERE table_uid = ?1 AND deleted_at_ms IS NULL LIMIT 1",
                            params![&tuid],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    let Some((table_id, project_id)) = tbl_row else {
                        return Ok(Err(AiTableBlueprintError::NotFound(format!(
                            "table not found: {tuid}"
                        ))));
                    };
                    let access = load_subject_live_access(conn, Some(project_id), &actor)?;
                    let write_req = RequiredPermissionSpec {
                        requires_write: true,
                        requires_delete: false,
                        requires_project_admin: false,
                        action_kinds: Vec::new(),
                        executor_registered: false,
                    };
                    if !is_root_admin && !access.satisfies_write_permission(&write_req) {
                        return Ok(Err(AiTableBlueprintError::Forbidden(
                            "write permission required to delete sample record".to_owned(),
                        )));
                    }
                    let deleted = conn.execute(
                        "DELETE FROM tbl_sample_records WHERE table_id = ?1 AND sample_uid = ?2",
                        params![table_id, &suid],
                    )?;
                    if deleted == 0 {
                        return Ok(Err(AiTableBlueprintError::NotFound(format!(
                            "sample record not found: {suid}"
                        ))));
                    }
                    Ok(Ok(true))
                },
            )
            .await?
    }

    /// Clear all isolated sample records for a table (`tbl_sample_records` only; never touches `tbl_records`).
    pub async fn clear_sample_records(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        table_uid: &str,
    ) -> Result<usize, AiTableBlueprintError> {
        let actor = actor_uid.trim().to_owned();
        let tuid = table_uid.trim().to_owned();

        self.pool
            .write(
                move |conn| -> Result<Result<usize, AiTableBlueprintError>, DbError> {
                    let tbl_row: Option<(i64, i64)> = conn
                        .query_row(
                            "SELECT id, project_id FROM tbl_tables
                         WHERE table_uid = ?1 AND deleted_at_ms IS NULL LIMIT 1",
                            params![&tuid],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    let Some((table_id, project_id)) = tbl_row else {
                        return Ok(Err(AiTableBlueprintError::NotFound(format!(
                            "table not found: {tuid}"
                        ))));
                    };
                    let access = load_subject_live_access(conn, Some(project_id), &actor)?;
                    let write_req = RequiredPermissionSpec {
                        requires_write: true,
                        requires_delete: false,
                        requires_project_admin: false,
                        action_kinds: Vec::new(),
                        executor_registered: false,
                    };
                    if !is_root_admin && !access.satisfies_write_permission(&write_req) {
                        return Ok(Err(AiTableBlueprintError::Forbidden(
                            "write permission required to clear sample records".to_owned(),
                        )));
                    }
                    let deleted = conn.execute(
                        "DELETE FROM tbl_sample_records WHERE table_id = ?1",
                        params![table_id],
                    )?;
                    Ok(Ok(deleted))
                },
            )
            .await?
    }

    /// Promote a single isolated sample record from `tbl_sample_records` into a real
    /// record in `tbl_records` via `TableService::create_record`, then remove the sample row.
    pub async fn promote_sample_record(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        table_uid: &str,
        sample_uid: &str,
    ) -> Result<PromoteSampleResult, AiTableBlueprintError> {
        let actor = actor_uid.trim().to_owned();
        let tuid = table_uid.trim().to_owned();
        let suid = sample_uid.trim().to_owned();

        struct LoadedSample {
            table_id: i64,
            project_uid: String,
            writable_values: Map<String, Value>,
        }

        let actor_r = actor.clone();
        let tuid_r = tuid.clone();
        let suid_r = suid.clone();

        let loaded = self
            .pool
            .read(move |conn| -> Result<Result<LoadedSample, AiTableBlueprintError>, DbError> {
                let tbl_row: Option<(i64, i64, String)> = conn
                    .query_row(
                        "SELECT t.id, t.project_id, p.project_uid
                         FROM tbl_tables t
                         JOIN projects p ON p.id = t.project_id
                         WHERE t.table_uid = ?1 AND t.deleted_at_ms IS NULL AND p.deleted_at_ms IS NULL
                         LIMIT 1",
                        params![&tuid_r],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                let Some((table_id, project_id, project_uid)) = tbl_row else {
                    return Ok(Err(AiTableBlueprintError::NotFound(format!(
                        "table not found: {tuid_r}"
                    ))));
                };
                let access = load_subject_live_access(conn, Some(project_id), &actor_r)?;
                let write_req = RequiredPermissionSpec {
                    requires_write: true,
                    requires_delete: false,
                    requires_project_admin: false,
                    action_kinds: Vec::new(),
                    executor_registered: false,
                };
                if !is_root_admin && !access.satisfies_write_permission(&write_req) {
                    return Ok(Err(AiTableBlueprintError::Forbidden(
                        "write permission required to promote sample record".to_owned(),
                    )));
                }
                let raw_json: Option<String> = conn
                    .query_row(
                        "SELECT values_json FROM tbl_sample_records
                         WHERE table_id = ?1 AND sample_uid = ?2 LIMIT 1",
                        params![table_id, &suid_r],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(vjson) = raw_json else {
                    return Ok(Err(AiTableBlueprintError::NotFound(format!(
                        "sample record not found: {suid_r}"
                    ))));
                };
                let mut stmt = conn.prepare(
                    "SELECT field_uid, field_type, config_json FROM tbl_fields
                     WHERE table_id = ?1 AND deleted_at_ms IS NULL",
                )?;
                let field_meta: HashMap<String, (String, Value)> = stmt
                    .query_map(params![table_id], |r| {
                        let cfg_str: String = r.get(2)?;
                        let cfg = serde_json::from_str(&cfg_str).unwrap_or_else(|_| json!({}));
                        Ok((r.get::<_, String>(0)?, (r.get::<_, String>(1)?, cfg)))
                    })?
                    .collect::<Result<Vec<(String, (String, Value))>, _>>()?
                    .into_iter()
                    .collect();

                let raw_map = match serde_json::from_str::<Value>(&vjson) {
                    Ok(Value::Object(m)) => m,
                    _ => Map::new(),
                };
                let mut writable_values = Map::new();
                for (k, v) in raw_map {
                    if let Some((ft, cfg)) = field_meta.get(&k)
                        && !READONLY_PROMOTE_FIELD_TYPES.contains(&ft.as_str())
                    {
                        let mapped_v = if matches!(ft.as_str(), "single_select" | "status")
                            && let Some(raw_str) = v.as_str()
                            && let Some(opts) = cfg.get("options").and_then(Value::as_array)
                        {
                            if opts
                                .iter()
                                .any(|o| o.get("id").and_then(Value::as_str) == Some(raw_str))
                            {
                                v
                            } else if let Some(found_id) = opts.iter().find_map(|o| {
                                let lbl = o.get("label").and_then(Value::as_str)?;
                                if lbl.eq_ignore_ascii_case(raw_str.trim()) {
                                    o.get("id").and_then(Value::as_str).map(str::to_owned)
                                } else {
                                    None
                                }
                            }) {
                                Value::String(found_id)
                            } else {
                                v
                            }
                        } else {
                            v
                        };
                        writable_values.insert(k, mapped_v);
                    }
                }
                Ok(Ok(LoadedSample {
                    table_id,
                    project_uid,
                    writable_values,
                }))
            })
            .await??;

        let created_rec = self
            .tables
            .create_record(
                &loaded.project_uid,
                &tuid,
                loaded.writable_values,
                None,
                &actor,
            )
            .await?;

        let suid_d = suid.clone();
        let tid = loaded.table_id;
        let deleted_rows = self
            .pool
            .write(move |conn| {
                let n = conn.execute(
                    "DELETE FROM tbl_sample_records WHERE table_id = ?1 AND sample_uid = ?2",
                    params![tid, &suid_d],
                )?;
                Ok(n)
            })
            .await?;

        Ok(PromoteSampleResult {
            record: created_rec.clone(),
            promoted_record: created_rec,
            sample_uid: suid,
            sample_deleted: deleted_rows > 0,
        })
    }
}

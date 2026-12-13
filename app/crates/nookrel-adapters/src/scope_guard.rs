//! Resource, sensitive-field, channel, and delegation-scope intersection guards
//! for Read, Edit, Export, and Outbound-Model modes, with uniform non-leaking 404
//! responses and side-channel-safe aggregations/counts (T022).

use crate::authz::{Action, AuthzDecision, SubjectContext, evaluate_policy};
use std::collections::{BTreeMap, HashMap, HashSet};
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Channel {
    Web,
    RestApi,
    Mcp,
    AiModelOutbound,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OperationMode {
    Read,
    Edit,
    Export,
    OutboundModel,
}

/// PRD 3.2 per-field sensitivity controls.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldPolicy {
    pub sensitive: bool,
    pub can_read: bool,
    pub can_edit: bool,
    pub can_export: bool,
    pub can_send_to_model: bool,
    pub visible_to_agent: bool,
}

impl FieldPolicy {
    pub fn ordinary() -> Self {
        Self {
            sensitive: false,
            can_read: true,
            can_edit: true,
            can_export: true,
            can_send_to_model: true,
            visible_to_agent: true,
        }
    }

    pub fn restricted_sensitive() -> Self {
        Self {
            sensitive: true,
            can_read: false,
            can_edit: false,
            can_export: false,
            can_send_to_model: false,
            visible_to_agent: false,
        }
    }
}

/// Optional delegation/token narrowing scope; effective permission is strictly the intersection.
#[derive(Debug, Clone)]
pub struct DelegationScope {
    pub allowed_projects: HashSet<String>,
    pub allowed_resources: Option<HashSet<String>>,
    pub allowed_channels: HashSet<Channel>,
    pub allowed_modes: HashSet<OperationMode>,
}

#[derive(Debug, Clone)]
pub struct ScopedRequest {
    pub subject: SubjectContext,
    pub channel: Channel,
    pub mode: OperationMode,
    pub delegation: Option<DelegationScope>,
}

/// Deliberately uniform error returned for BOTH "does not exist" and "unauthorized"
/// so callers cannot enumerate hidden projects or resource names.
#[derive(Debug, Error, PartialEq, Eq)]
#[error("resource not found")]
pub struct UniformNotFound;

#[derive(Debug, Clone)]
pub struct ScopedResource {
    pub project_uid: String,
    pub resource_uid: String,
    pub title: String,
    pub fields: BTreeMap<String, String>,
    pub numeric_fields: BTreeMap<String, i64>,
    pub field_policies: HashMap<String, FieldPolicy>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopedResourceView {
    pub project_uid: String,
    pub resource_uid: String,
    pub title: String,
    pub fields: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SafeAggregation {
    pub visible_count: usize,
    pub sum: i64,
}

fn mode_to_base_action(mode: OperationMode) -> Action {
    match mode {
        OperationMode::Read | OperationMode::OutboundModel => Action::ViewProject,
        OperationMode::Edit => Action::EditContent,
        OperationMode::Export => Action::ExportDownload,
    }
}

/// Evaluate whether `req` is permitted to perform `req.mode` on `(project_uid, resource_uid)`.
pub fn can_access_resource(req: &ScopedRequest, project_uid: &str, resource_uid: &str) -> bool {
    let base_action = mode_to_base_action(req.mode);
    if evaluate_policy(&req.subject, base_action) != AuthzDecision::Allow {
        return false;
    }
    if let Some(ref del) = req.delegation {
        if !del.allowed_projects.contains(project_uid) {
            return false;
        }
        if let Some(ref res_set) = del.allowed_resources
            && !res_set.contains(resource_uid)
        {
            return false;
        }
        if !del.allowed_channels.contains(&req.channel) {
            return false;
        }
        if !del.allowed_modes.contains(&req.mode) {
            return false;
        }
    }
    true
}

/// Evaluate whether a specific field is permitted under `req` (channel, mode, agent flag, and field policy).
pub fn can_access_field(req: &ScopedRequest, policy: &FieldPolicy) -> bool {
    if req.subject.is_agent && !policy.visible_to_agent {
        return false;
    }
    if req.channel == Channel::AiModelOutbound && !policy.can_send_to_model {
        return false;
    }
    match req.mode {
        OperationMode::Read => policy.can_read,
        OperationMode::Edit => policy.can_read && policy.can_edit,
        OperationMode::Export => policy.can_read && policy.can_export,
        OperationMode::OutboundModel => policy.can_read && policy.can_send_to_model,
    }
}

/// Look up a resource by `(project_uid, resource_uid)` with strict cross-project isolation,
/// uniform 404 on unauthorized/missing, and per-field redaction.
pub fn lookup_resource_uniform(
    store: &[ScopedResource],
    req: &ScopedRequest,
    authorized_projects: &HashSet<String>,
    project_uid: &str,
    resource_uid: &str,
) -> Result<ScopedResourceView, UniformNotFound> {
    if !authorized_projects.contains(project_uid) {
        return Err(UniformNotFound);
    }
    if !can_access_resource(req, project_uid, resource_uid) {
        return Err(UniformNotFound);
    }
    let Some(res) = store
        .iter()
        .find(|r| r.project_uid == project_uid && r.resource_uid == resource_uid)
    else {
        return Err(UniformNotFound);
    };

    let mut visible_fields = BTreeMap::new();
    for (k, v) in &res.fields {
        let policy = res
            .field_policies
            .get(k)
            .cloned()
            .unwrap_or_else(FieldPolicy::ordinary);
        if can_access_field(req, &policy) {
            visible_fields.insert(k.clone(), v.clone());
        }
    }

    Ok(ScopedResourceView {
        project_uid: res.project_uid.clone(),
        resource_uid: res.resource_uid.clone(),
        title: res.title.clone(),
        fields: visible_fields,
    })
}

/// Cross-project aggregation & count that:
/// 1. Only includes resources in projects the caller is authorized to access.
/// 2. Refuses to leak hidden values via filtering or summing on a restricted field
///    (restricted fields are excluded from both filter matching and sum accumulation).
pub fn aggregate_and_count_safe(
    store: &[ScopedResource],
    req: &ScopedRequest,
    authorized_projects: &HashSet<String>,
    sum_numeric_field: &str,
    filter_text_field: Option<(&str, &str)>,
) -> SafeAggregation {
    let mut visible_count = 0usize;
    let mut sum = 0i64;

    for res in store {
        if !authorized_projects.contains(&res.project_uid) {
            continue;
        }
        if !can_access_resource(req, &res.project_uid, &res.resource_uid) {
            continue;
        }

        // If filtering by a field, caller MUST be allowed to read that field (prevents filter-count oracle!).
        if let Some((f_name, f_expected)) = filter_text_field {
            let f_pol = res
                .field_policies
                .get(f_name)
                .cloned()
                .unwrap_or_else(FieldPolicy::ordinary);
            if !can_access_field(req, &f_pol) {
                continue;
            }
            if res.fields.get(f_name).map(String::as_str) != Some(f_expected) {
                continue;
            }
        }

        visible_count += 1;

        let sum_pol = res
            .field_policies
            .get(sum_numeric_field)
            .cloned()
            .unwrap_or_else(FieldPolicy::ordinary);
        if can_access_field(req, &sum_pol)
            && let Some(&val) = res.numeric_fields.get(sum_numeric_field)
        {
            sum += val;
        }
    }

    SafeAggregation { visible_count, sum }
}

//! AI Write Approval Engine (T119).
//!
//! Enforces PRD §10.3 & §15.2#5b invariants:
//! - Approver live write-permission check (`project_admin` / `editor` / `root_admin`, no explicit deny;
//!   delete / member-management items require matching privileges)
//! - Human-only approval: human may approve their own built-in AI plan; any Agent account
//!   (`account_kind = 'agent'` or `agents` entry) is strictly forbidden from self-approving or approving
//! - Zero edit-locks held while waiting for approval (`R10/10.3#12b`)
//! - On approval, deterministically re-acquire write leases on target resources, re-verify live
//!   input & target versions UNDER lock, re-check expiry, `plan_hash`, and initiator/executor
//!   permissions, then release temporary verification leases (`R10/10.3#12c`)
//! - Reject, revoke (pending or approved-unconsumed), and supersede on repreview
//! - Deliverable review strictly separated from write approval (`R10/10.3#12d`)
//! - Pending-approval notifications (`ai_pending_approval` via `notify_allow_self`) & SSE events

use crate::ai_change_plans::{
    AuthorizedProjectActor, BoundResourceVersion, ChangePlanDetail, ConflictDetails, ImpactSummary,
    ResourceVersionConflict, StoredPlanRow, canonical_resource_kind, evaluate_live_conflicts,
    hydrate_plan_detail, load_plan_items, load_stored_plan, redact_bound_versions_for_actor,
};
use crate::db::{DbError, DbPool};
use crate::edit_lock::{EditLockError, EditLockService};
use crate::notifications::{NotificationService, NotifyInput};
use crate::observability::{record_denied_audit, redact_secrets};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;

const APPROVAL_LOCK_VERIFY_TTL_MS: i64 = 30_000;

#[derive(Debug, Error)]
pub enum AiApprovalError {
    #[error("not found: {0}")]
    NotFound(String),
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("agent self-approval or agent approval is forbidden: {0}")]
    AgentSelfApprovalForbidden(String),
    #[error("approver write permission required: {0}")]
    ApproverWritePermissionRequired(String),
    #[error("permission changed before commit: {0}")]
    PermissionChanged(String),
    #[error("deliverable review cannot substitute for write approval: {0}")]
    DeliverableReviewNotWriteApproval(String),
    #[error("change plan is invalid: {reason}")]
    PlanInvalid {
        plan_uid: String,
        broken_dependency_count: usize,
        active_items_count: usize,
        reason: String,
    },
    #[error("change plan has expired: {plan_uid}")]
    PlanExpired {
        plan_uid: String,
        expires_at_ms: i64,
        recovery_options: Vec<String>,
    },
    #[error("approval expired: {approval_uid}")]
    ApprovalExpired {
        approval_uid: String,
        plan_uid: String,
        expires_at_ms: i64,
        recovery_options: Vec<String>,
    },
    #[error("plan changed after approval binding: {plan_uid}")]
    PlanChanged {
        approval_uid: String,
        plan_uid: String,
        bound_plan_hash: String,
        current_plan_hash: String,
        recovery_options: Vec<String>,
    },
    #[error("version conflict: {plan_uid}")]
    VersionConflict {
        approval_uid: Option<String>,
        plan_uid: String,
        conflicts: Vec<ResourceVersionConflict>,
        recovery_options: Vec<String>,
    },
    #[error("resource locked: {resource_key} held by {holder_uid}")]
    ResourceLocked {
        resource_key: String,
        holder_uid: String,
        expires_at_ms: i64,
    },
    #[error("approval already decided with status '{current_status}'")]
    AlreadyDecided {
        approval_uid: String,
        current_status: String,
    },
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("database error: {0}")]
    Db(#[from] DbError),
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ApprovePlanInput {
    #[serde(default)]
    pub expected_plan_hash: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RejectApprovalInput {
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RevokeApprovalInput {
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ListProjectApprovalsFilter {
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub plan_uid: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RequiredPermissionSpec {
    pub requires_write: bool,
    pub requires_delete: bool,
    pub requires_project_admin: bool,
    #[serde(default)]
    pub action_kinds: Vec<String>,
    #[serde(default)]
    pub executor_registered: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalRecord {
    pub approval_uid: String,
    pub plan_uid: String,
    pub project_uid: String,
    pub project_name: String,
    pub plan_title: String,
    pub approval_kind: String,
    pub channel: String,
    pub initiator_uid: String,
    pub initiator_kind: String,
    pub executor_uid: String,
    pub executor_kind: String,
    pub bound_plan_hash: String,
    pub current_plan_hash: String,
    pub bound_input_versions: Vec<BoundResourceVersion>,
    pub bound_target_versions: Vec<BoundResourceVersion>,
    pub bound_active_item_uids: Vec<String>,
    pub required_permission: RequiredPermissionSpec,
    pub status: String,
    pub decision_mode: String,
    pub preauth_uid: Option<String>,
    pub decided_by_uid: Option<String>,
    pub decided_by_kind: Option<String>,
    pub decision_reason: String,
    pub lock_verified_at_ms: Option<i64>,
    pub verified_resource_keys: Vec<String>,
    pub consumed_by_run_uid: Option<String>,
    pub consumed_at_ms: Option<i64>,
    pub expires_at_ms: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub decided_at_ms: Option<i64>,
    pub active_items_count: usize,
    pub total_amount: f64,
    pub is_expired: bool,
    pub has_conflicts: bool,
    pub conflicts: Vec<ResourceVersionConflict>,
    pub plan_changed: bool,
    pub can_approve: bool,
    pub block_reason: Option<String>,
    pub recovery_options: Vec<String>,
}

#[derive(Debug, Clone)]
struct StoredApprovalRow {
    approval_uid: String,
    plan_uid: String,
    project_id: i64,
    project_uid: String,
    approval_kind: String,
    channel: String,
    initiator_uid: String,
    initiator_kind: String,
    executor_uid: String,
    executor_kind: String,
    bound_plan_hash: String,
    bound_input_versions_json: String,
    bound_target_versions_json: String,
    bound_active_item_uids_json: String,
    required_permission_json: String,
    status: String,
    decision_mode: String,
    preauth_uid: Option<String>,
    decided_by_uid: Option<String>,
    decided_by_kind: Option<String>,
    decision_reason: String,
    lock_verified_at_ms: Option<i64>,
    verified_resource_keys_json: String,
    consumed_by_run_uid: Option<String>,
    consumed_at_ms: Option<i64>,
    expires_at_ms: i64,
    created_at_ms: i64,
    updated_at_ms: i64,
    decided_at_ms: Option<i64>,
}

#[derive(Debug, Clone)]
pub(crate) struct SubjectLiveAccess {
    pub(crate) exists: bool,
    pub(crate) is_active: bool,
    pub(crate) is_agent: bool,
    pub(crate) is_root_admin: bool,
    pub(crate) project_role: Option<String>,
    pub(crate) team_role: Option<String>,
    pub(crate) explicit_denies: Vec<String>,
    pub(crate) granted_actions: Vec<String>,
    pub(crate) allow_delete_own: bool,
}

impl SubjectLiveAccess {
    pub(crate) fn has_deny(&self, action: &str) -> bool {
        self.explicit_denies
            .iter()
            .any(|a| a.eq_ignore_ascii_case(action))
    }

    pub(crate) fn has_grant(&self, action: &str) -> bool {
        self.granted_actions
            .iter()
            .any(|a| a.eq_ignore_ascii_case(action))
    }

    /// Check if this subject currently satisfies write/propose requirements on the project.
    pub(crate) fn satisfies_write_permission(&self, req: &RequiredPermissionSpec) -> bool {
        if !self.exists || !self.is_active {
            return false;
        }
        if self.has_deny("edit_content") {
            return false;
        }
        if self.is_agent {
            if self.project_role.as_deref() != Some("agent") || !self.has_grant("edit_content") {
                return false;
            }
            if req.requires_project_admin && !self.has_grant("manage_members") {
                return false;
            }
            if req.requires_delete
                && (self.has_deny("delete_or_restore") || !self.has_grant("delete_or_restore"))
            {
                return false;
            }
            return true;
        }

        let is_pa = self.is_root_admin || self.project_role.as_deref() == Some("project_admin");
        let is_editor = self.project_role.as_deref() == Some("editor");
        if !(is_pa || is_editor) {
            return false;
        }
        if req.requires_project_admin && !is_pa {
            return false;
        }
        if req.requires_delete {
            if self.has_deny("delete_or_restore") {
                return false;
            }
            if !(is_pa || (is_editor && self.allow_delete_own)) {
                return false;
            }
        }
        true
    }

    /// Check if this subject is an active HUMAN who can approve/reject for `req`.
    fn can_human_approve(&self, req: &RequiredPermissionSpec) -> bool {
        !self.is_agent && self.satisfies_write_permission(req)
    }

    fn to_authorized_actor(&self, project_id: i64, actor_uid: &str) -> AuthorizedProjectActor {
        AuthorizedProjectActor {
            project_id,
            actor_uid: actor_uid.to_owned(),
            project_role: self.project_role.clone(),
            team_role: self.team_role.clone(),
            is_root_admin: self.is_root_admin && !self.is_agent,
            is_agent: self.is_agent,
            explicit_deny_actions: self.explicit_denies.clone(),
            granted_actions: self.granted_actions.clone(),
        }
    }
}

fn now_ms(override_ms: Option<i64>) -> i64 {
    override_ms.unwrap_or_else(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0)
    })
}

fn new_uid(prefix: &str) -> Result<String, AiApprovalError> {
    let mut buf = [0u8; 10];
    getrandom::fill(&mut buf)
        .map_err(|e| AiApprovalError::InvalidInput(format!("entropy error: {e}")))?;
    let mut hex = String::with_capacity(20);
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(format!("{prefix}-{hex}"))
}

fn parse_csv_tokens(csv: &str) -> Vec<String> {
    let trimmed = csv.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if trimmed.starts_with('[')
        && let Ok(arr) = serde_json::from_str::<Vec<String>>(trimmed)
    {
        return arr
            .into_iter()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();
    }
    trimmed
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

fn load_membership_for_subjects(
    conn: &Connection,
    project_id: i64,
    subject_uids: &[String],
) -> Result<Option<(String, String, String, bool)>, rusqlite::Error> {
    for suid in subject_uids {
        let row: Option<(String, String, String, i64)> = conn
            .query_row(
                "SELECT role, explicit_deny_actions, granted_actions, allow_delete_own
                 FROM project_memberships
                 WHERE project_id = ?1 AND subject_uid = ?2
                 LIMIT 1",
                params![project_id, suid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        if let Some((role, deny, grant, allow_del)) = row {
            return Ok(Some((role, deny, grant, allow_del != 0)));
        }
    }
    Ok(None)
}

pub(crate) fn load_subject_live_access(
    conn: &Connection,
    project_id: Option<i64>,
    subject_uid: &str,
) -> Result<SubjectLiveAccess, rusqlite::Error> {
    let uid = subject_uid.trim();
    if uid.is_empty() {
        return Ok(SubjectLiveAccess {
            exists: false,
            is_active: false,
            is_agent: false,
            is_root_admin: false,
            project_role: None,
            team_role: None,
            explicit_denies: Vec::new(),
            granted_actions: Vec::new(),
            allow_delete_own: false,
        });
    }

    // 1. Check `users` table first (covers humans AND Browser Agents with web accounts).
    let user_row: Option<(i64, String, String)> = conn
        .query_row(
            "SELECT id, account_kind, status FROM users WHERE user_uid = ?1 LIMIT 1",
            params![uid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;

    if let Some((user_id, account_kind, user_status)) = user_row {
        let is_agent = account_kind.eq_ignore_ascii_case("agent");
        let mut is_active = user_status == "active";
        let mut subject_keys = vec![uid.to_owned()];

        if is_agent {
            let linked_agent: Option<(String, String)> = conn
                .query_row(
                    "SELECT agent_uid, status FROM agents WHERE web_user_id = ?1 OR agent_uid = ?2 LIMIT 1",
                    params![user_id, uid],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some((agent_uid, agent_status)) = linked_agent {
                if agent_status != "active" {
                    is_active = false;
                }
                if agent_uid != uid {
                    subject_keys.push(agent_uid);
                }
            }
        }

        let team_role: Option<String> = conn
            .query_row(
                "SELECT role FROM team_memberships WHERE user_id = ?1 LIMIT 1",
                params![user_id],
                |r| r.get(0),
            )
            .optional()?;
        let is_root_admin = !is_agent && team_role.as_deref() == Some("root_admin");

        let (project_role, explicit_denies, granted_actions, allow_delete_own) = if let Some(pid) =
            project_id
        {
            match load_membership_for_subjects(conn, pid, &subject_keys)? {
                Some((r, d, g, del)) => (Some(r), parse_csv_tokens(&d), parse_csv_tokens(&g), del),
                None => (None, Vec::new(), Vec::new(), false),
            }
        } else {
            (None, Vec::new(), Vec::new(), false)
        };

        return Ok(SubjectLiveAccess {
            exists: true,
            is_active,
            is_agent,
            is_root_admin,
            project_role,
            team_role,
            explicit_denies,
            granted_actions,
            allow_delete_own,
        });
    }

    // 2. Fallback: check `agents` table directly (API / MCP / headless agents).
    let agent_row: Option<(String, Option<i64>)> = conn
        .query_row(
            "SELECT status, web_user_id FROM agents WHERE agent_uid = ?1 LIMIT 1",
            params![uid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((agent_status, web_user_id)) = agent_row {
        let mut subject_keys = vec![uid.to_owned()];
        if let Some(wuid) = web_user_id
            && let Some(web_user_uid) = conn
                .query_row(
                    "SELECT user_uid FROM users WHERE id = ?1",
                    params![wuid],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
        {
            subject_keys.push(web_user_uid);
        }
        let (project_role, explicit_denies, granted_actions, allow_delete_own) = if let Some(pid) =
            project_id
        {
            match load_membership_for_subjects(conn, pid, &subject_keys)? {
                Some((r, d, g, del)) => (Some(r), parse_csv_tokens(&d), parse_csv_tokens(&g), del),
                None => (None, Vec::new(), Vec::new(), false),
            }
        } else {
            (None, Vec::new(), Vec::new(), false)
        };
        return Ok(SubjectLiveAccess {
            exists: true,
            is_active: agent_status == "active",
            is_agent: true,
            is_root_admin: false,
            project_role,
            team_role: Some("agent".to_owned()),
            explicit_denies,
            granted_actions,
            allow_delete_own,
        });
    }

    // 3. Unregistered identifier (e.g. synthetic agent executor_uid in draft plans).
    Ok(SubjectLiveAccess {
        exists: false,
        is_active: false,
        is_agent: uid.starts_with("agt-") || uid.starts_with("agtusr-"),
        is_root_admin: false,
        project_role: None,
        team_role: None,
        explicit_denies: Vec::new(),
        granted_actions: Vec::new(),
        allow_delete_own: false,
    })
}

pub(crate) fn load_active_project(
    conn: &Connection,
    project_uid: &str,
) -> Result<Option<(i64, String)>, rusqlite::Error> {
    conn.query_row(
        "SELECT id, name FROM projects
         WHERE project_uid = ?1 AND deleted_at_ms IS NULL AND status = 'active'",
        params![project_uid.trim()],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
}

fn load_stored_approval(
    conn: &Connection,
    project_id: i64,
    approval_uid: &str,
) -> Result<Option<StoredApprovalRow>, rusqlite::Error> {
    conn.query_row(
        "SELECT approval_uid, plan_uid, project_id, project_uid, approval_kind,
                channel, initiator_uid, initiator_kind, executor_uid, executor_kind,
                bound_plan_hash, bound_input_versions_json, bound_target_versions_json,
                bound_active_item_uids_json, required_permission_json, status,
                decision_mode, preauth_uid, decided_by_uid, decided_by_kind,
                decision_reason, lock_verified_at_ms, verified_resource_keys_json,
                consumed_by_run_uid, consumed_at_ms, expires_at_ms,
                created_at_ms, updated_at_ms, decided_at_ms
         FROM ai_approvals
         WHERE project_id = ?1 AND approval_uid = ?2",
        params![project_id, approval_uid.trim()],
        row_to_stored_approval,
    )
    .optional()
}

fn row_to_stored_approval(r: &rusqlite::Row<'_>) -> Result<StoredApprovalRow, rusqlite::Error> {
    Ok(StoredApprovalRow {
        approval_uid: r.get(0)?,
        plan_uid: r.get(1)?,
        project_id: r.get(2)?,
        project_uid: r.get(3)?,
        approval_kind: r.get(4)?,
        channel: r.get(5)?,
        initiator_uid: r.get(6)?,
        initiator_kind: r.get(7)?,
        executor_uid: r.get(8)?,
        executor_kind: r.get(9)?,
        bound_plan_hash: r.get(10)?,
        bound_input_versions_json: r.get(11)?,
        bound_target_versions_json: r.get(12)?,
        bound_active_item_uids_json: r.get(13)?,
        required_permission_json: r.get(14)?,
        status: r.get(15)?,
        decision_mode: r.get(16)?,
        preauth_uid: r.get(17)?,
        decided_by_uid: r.get(18)?,
        decided_by_kind: r.get(19)?,
        decision_reason: r.get(20)?,
        lock_verified_at_ms: r.get(21)?,
        verified_resource_keys_json: r.get(22)?,
        consumed_by_run_uid: r.get(23)?,
        consumed_at_ms: r.get(24)?,
        expires_at_ms: r.get(25)?,
        created_at_ms: r.get(26)?,
        updated_at_ms: r.get(27)?,
        decided_at_ms: r.get(28)?,
    })
}

fn compute_required_permission(
    items: &[crate::ai_change_plans::ChangePlanItemRecord],
    executor_registered: bool,
) -> (Vec<String>, RequiredPermissionSpec) {
    let mut active_uids = Vec::new();
    let mut action_kinds = BTreeSet::new();
    let mut requires_delete = false;
    let mut requires_project_admin = false;

    for item in items {
        if item.item_status != "active" {
            continue;
        }
        active_uids.push(item.item_uid.clone());
        let ak = item.action_kind.trim().to_ascii_lowercase();
        if !ak.is_empty() {
            action_kinds.insert(ak.clone());
        }
        if matches!(
            ak.as_str(),
            "delete" | "delete_resource" | "remove" | "purge"
        ) {
            requires_delete = true;
        }
        if matches!(
            ak.as_str(),
            "manage_members" | "manage_project_members" | "archive_project" | "delete_project"
        ) {
            requires_project_admin = true;
        }
    }

    (
        active_uids,
        RequiredPermissionSpec {
            requires_write: true,
            requires_delete,
            requires_project_admin,
            action_kinds: action_kinds.into_iter().collect(),
            executor_registered,
        },
    )
}

/// Resolve canonical `edit_leases.resource_key` matching existing domain services.
pub(crate) fn resolve_canonical_resource_key(
    conn: &Connection,
    project_id: i64,
    resource_kind: &str,
    resource_uid: &str,
) -> Result<Option<String>, rusqlite::Error> {
    let uid = resource_uid.trim();
    if uid.is_empty() {
        return Ok(None);
    }
    match canonical_resource_kind(resource_kind) {
        "doc_document" => Ok(Some(format!("doc:{uid}"))),
        "wb_workbook" => Ok(Some(format!("workbook:{uid}"))),
        "tbl_table" => Ok(Some(format!("table_schema:{uid}"))),
        "tbl_record" => {
            let table_uid: Option<String> = conn
                .query_row(
                    "SELECT t.table_uid
                     FROM tbl_records r
                     JOIN tbl_tables t ON t.id = r.table_id
                     WHERE t.project_id = ?1 AND r.record_uid = ?2
                     LIMIT 1",
                    params![project_id, uid],
                    |r| r.get(0),
                )
                .optional()?;
            Ok(table_uid.map(|tuid| format!("table_record:{tuid}:{uid}")))
        }
        "task" => Ok(Some(format!("task:{uid}"))),
        "file" => Ok(Some(format!("file:{uid}"))),
        _ => Ok(None),
    }
}

fn collect_target_lock_keys(
    conn: &Connection,
    project_id: i64,
    target_versions: &[BoundResourceVersion],
    plan_uid: &str,
) -> Result<Vec<String>, rusqlite::Error> {
    let mut keys = BTreeSet::new();
    for bv in target_versions {
        if let Some(k) =
            resolve_canonical_resource_key(conn, project_id, &bv.resource_kind, &bv.resource_uid)?
        {
            keys.insert(k);
        }
    }
    let items = load_plan_items(conn, plan_uid)?;
    for item in items {
        if item.item_status == "active"
            && let Some(ref ruid) = item.resource_uid
            && let Some(k) =
                resolve_canonical_resource_key(conn, project_id, &item.resource_kind, ruid)?
        {
            keys.insert(k);
        }
    }
    Ok(keys.into_iter().collect())
}

fn collect_eligible_human_approver_uids(
    conn: &Connection,
    project_id: i64,
    req: &RequiredPermissionSpec,
    extra_uid: Option<&str>,
) -> Result<Vec<String>, rusqlite::Error> {
    let mut candidates = BTreeSet::new();
    {
        let mut stmt = conn.prepare(
            "SELECT pm.subject_uid
             FROM project_memberships pm
             JOIN users u ON u.user_uid = pm.subject_uid
             WHERE pm.project_id = ?1
               AND u.account_kind = 'human'
               AND u.status = 'active'
               AND pm.role IN ('project_admin', 'editor')",
        )?;
        for r in stmt.query_map(params![project_id], |row| row.get::<_, String>(0))? {
            candidates.insert(r?);
        }
    }
    if let Some(uid) = extra_uid
        && !uid.trim().is_empty()
    {
        candidates.insert(uid.trim().to_owned());
    }

    let mut eligible = Vec::new();
    for uid in candidates {
        let access = load_subject_live_access(conn, Some(project_id), &uid)?;
        if access.can_human_approve(req) {
            eligible.push(uid);
        }
    }
    Ok(eligible)
}

fn hydrate_approval_record(
    conn: &Connection,
    viewer_access: &SubjectLiveAccess,
    viewer_uid: &str,
    project_name: &str,
    row: StoredApprovalRow,
    plan: &StoredPlanRow,
    now: i64,
) -> Result<ApprovalRecord, rusqlite::Error> {
    let auth_actor = viewer_access.to_authorized_actor(row.project_id, viewer_uid);
    let mut bound_input_versions: Vec<BoundResourceVersion> =
        serde_json::from_str(&row.bound_input_versions_json).unwrap_or_default();
    let mut bound_target_versions: Vec<BoundResourceVersion> =
        serde_json::from_str(&row.bound_target_versions_json).unwrap_or_default();
    redact_bound_versions_for_actor(conn, &auth_actor, &mut bound_input_versions)?;
    redact_bound_versions_for_actor(conn, &auth_actor, &mut bound_target_versions)?;

    let bound_active_item_uids: Vec<String> =
        serde_json::from_str(&row.bound_active_item_uids_json).unwrap_or_default();
    let required_permission: RequiredPermissionSpec =
        serde_json::from_str(&row.required_permission_json).unwrap_or(RequiredPermissionSpec {
            requires_write: true,
            requires_delete: false,
            requires_project_admin: false,
            action_kinds: Vec::new(),
            executor_registered: false,
        });
    let verified_resource_keys: Vec<String> =
        serde_json::from_str(&row.verified_resource_keys_json).unwrap_or_default();
    let impact_summary: ImpactSummary =
        serde_json::from_str(&plan.impact_summary_json).unwrap_or_default();

    let is_expired = row.status == "expired" || now > row.expires_at_ms || now > plan.expires_at_ms;
    let plan_changed = row.bound_plan_hash != plan.plan_hash;

    let conflicts = if row.status == "pending" || row.status == "approved" {
        evaluate_live_conflicts(
            conn,
            &auth_actor,
            &bound_input_versions,
            &bound_target_versions,
        )?
    } else {
        Vec::new()
    };
    let has_conflicts = !conflicts.is_empty();

    let mut block_reason: Option<String> = None;
    let mut recovery_options: Vec<String> = Vec::new();
    let mut can_approve = false;

    if row.status == "pending" {
        if viewer_access.is_agent {
            block_reason = Some("AGENT_SELF_APPROVAL_FORBIDDEN".to_owned());
        } else if !viewer_access.can_human_approve(&required_permission) {
            block_reason = Some("APPROVER_WRITE_PERMISSION_REQUIRED".to_owned());
        } else if is_expired {
            block_reason = Some("APPROVAL_EXPIRED".to_owned());
            recovery_options.push("repreview".to_owned());
        } else if plan_changed {
            block_reason = Some("PLAN_CHANGED".to_owned());
            recovery_options.push("repreview".to_owned());
        } else if has_conflicts {
            block_reason = Some("VERSION_CONFLICT".to_owned());
            recovery_options.extend([
                "reload".to_owned(),
                "keep_copy".to_owned(),
                "repreview".to_owned(),
            ]);
        } else {
            // Also check initiator & executor live permissions.
            let init_ok = load_subject_live_access(conn, Some(row.project_id), &row.initiator_uid)?
                .satisfies_write_permission(&required_permission);
            let exec_ok = if row.executor_uid == row.initiator_uid {
                init_ok
            } else {
                let ea = load_subject_live_access(conn, Some(row.project_id), &row.executor_uid)?;
                if ea.exists || required_permission.executor_registered {
                    ea.satisfies_write_permission(&required_permission)
                } else {
                    true
                }
            };
            if !init_ok || !exec_ok {
                block_reason = Some("PERMISSION_CHANGED".to_owned());
            } else {
                can_approve = true;
            }
        }
    } else if is_expired {
        recovery_options.push("repreview".to_owned());
    }

    let active_items_count = if impact_summary.active_items_count > 0 {
        impact_summary.active_items_count
    } else {
        bound_active_item_uids.len()
    };

    Ok(ApprovalRecord {
        approval_uid: row.approval_uid,
        plan_uid: row.plan_uid,
        project_uid: row.project_uid,
        project_name: project_name.to_owned(),
        plan_title: plan.title.clone(),
        approval_kind: row.approval_kind,
        channel: row.channel,
        initiator_uid: row.initiator_uid,
        initiator_kind: row.initiator_kind,
        executor_uid: row.executor_uid,
        executor_kind: row.executor_kind,
        bound_plan_hash: row.bound_plan_hash,
        current_plan_hash: plan.plan_hash.clone(),
        bound_input_versions,
        bound_target_versions,
        bound_active_item_uids,
        required_permission,
        status: row.status,
        decision_mode: row.decision_mode,
        preauth_uid: row.preauth_uid,
        decided_by_uid: row.decided_by_uid,
        decided_by_kind: row.decided_by_kind,
        decision_reason: row.decision_reason,
        lock_verified_at_ms: row.lock_verified_at_ms,
        verified_resource_keys,
        consumed_by_run_uid: row.consumed_by_run_uid,
        consumed_at_ms: row.consumed_at_ms,
        expires_at_ms: row.expires_at_ms,
        created_at_ms: row.created_at_ms,
        updated_at_ms: row.updated_at_ms,
        decided_at_ms: row.decided_at_ms,
        active_items_count,
        total_amount: impact_summary.total_amount,
        is_expired,
        has_conflicts,
        conflicts,
        plan_changed,
        can_approve,
        block_reason,
        recovery_options,
    })
}

/// Evaluate whether `user_uid` has live write permission on `project_id` to see/approve
/// a pending approval (shared helper for `mine.rs`).
pub(crate) fn user_can_approve_pending_row(
    conn: &Connection,
    project_id: i64,
    user_uid: &str,
    required_permission_json: &str,
) -> Result<(bool, AuthorizedProjectActor), rusqlite::Error> {
    let access = load_subject_live_access(conn, Some(project_id), user_uid)?;
    let req: RequiredPermissionSpec =
        serde_json::from_str(required_permission_json).unwrap_or(RequiredPermissionSpec {
            requires_write: true,
            requires_delete: false,
            requires_project_admin: false,
            action_kinds: Vec::new(),
            executor_registered: false,
        });
    let ok = access.can_human_approve(&req);
    let actor = access.to_authorized_actor(project_id, user_uid);
    Ok((ok, actor))
}

#[derive(Clone)]
pub struct AiApprovalService {
    pool: Arc<DbPool>,
    notifications: NotificationService,
    edit_lock: EditLockService,
}

impl AiApprovalService {
    pub fn new(
        pool: Arc<DbPool>,
        notifications: NotificationService,
        edit_lock: EditLockService,
    ) -> Self {
        Self {
            pool,
            notifications,
            edit_lock,
        }
    }

    async fn audit_denied(&self, actor_uid: &str, request_id: &str, action: &str, detail: &str) {
        let actor = actor_uid.to_owned();
        let rid = request_id.to_owned();
        let act = action.to_owned();
        let det = redact_secrets(detail);
        let _ = self
            .pool
            .write(move |conn| {
                let _ = record_denied_audit(conn, &rid, &actor, &act, &det);
                Ok(())
            })
            .await;
    }

    async fn release_leases(&self, leases: &[(String, String)]) {
        for (key, token) in leases {
            let _ = self.edit_lock.release_lease(key, token).await;
        }
    }

    async fn emit_approval_sse(&self, approval: &ApprovalRecord) {
        let payload = json!({
            "approval_uid": approval.approval_uid,
            "plan_uid": approval.plan_uid,
            "project_uid": approval.project_uid,
            "status": approval.status,
            "decided_by_uid": approval.decided_by_uid,
            "updated_at_ms": approval.updated_at_ms,
        })
        .to_string();
        let _ = self
            .notifications
            .publish_stream_event(
                Some(approval.project_uid.clone()),
                None,
                "ai.approval.updated".to_owned(),
                payload,
            )
            .await;
    }

    /// Submit a valid change plan for human write approval:
    /// - Validates caller write permission, plan validity, expiry, and live versions
    /// - Transitions `ai_change_plans.status = 'pending_approval'`
    /// - Creates an immutable-bound `ai_approvals` row (`status = 'pending'`)
    /// - Acquires ZERO `edit_leases` (`R10/10.3#12b`) and writes ZERO business tables
    /// - Notifies eligible active human approvers via `ai_pending_approval` (`notify_allow_self`)
    pub async fn submit_plan_for_approval(
        &self,
        actor_uid: &str,
        _is_root_admin: bool,
        request_id: &str,
        project_uid: &str,
        plan_uid: &str,
        now_override: Option<i64>,
    ) -> Result<(ChangePlanDetail, ApprovalRecord), AiApprovalError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let pluid = plan_uid.trim().to_owned();
        let rid = request_id.to_owned();
        if puid.is_empty() || pluid.is_empty() {
            return Err(AiApprovalError::InvalidInput(
                "project_uid and plan_uid are required".to_owned(),
            ));
        }
        let now = now_ms(now_override);
        let approval_uid = new_uid("apr")?;

        struct SubmitOutcome {
            plan: ChangePlanDetail,
            approval: ApprovalRecord,
            eligible_approvers: Vec<String>,
        }

        let actor_for_db = actor.clone();
        let puid_for_db = puid.clone();
        let pluid_for_db = pluid.clone();
        let rid_for_db = rid.clone();
        let apr_uid_for_db = approval_uid.clone();

        let res = self
            .pool
            .write(move |conn| -> Result<Result<SubmitOutcome, AiApprovalError>, DbError> {
                let Some((project_id, project_name)) = load_active_project(conn, &puid_for_db)? else {
                    return Ok(Err(AiApprovalError::NotFound(format!(
                        "project not found: {puid_for_db}"
                    ))));
                };

                let caller_access = load_subject_live_access(conn, Some(project_id), &actor_for_db)?;
                let base_write = RequiredPermissionSpec {
                    requires_write: true,
                    requires_delete: false,
                    requires_project_admin: false,
                    action_kinds: Vec::new(),
                    executor_registered: false,
                };
                if !caller_access.satisfies_write_permission(&base_write) {
                    let _ = record_denied_audit(
                        conn,
                        &rid_for_db,
                        &actor_for_db,
                        "ai.change_plan_submitted_for_approval",
                        &format!("project_uid={puid_for_db} reason=write_role_required"),
                    );
                    return Ok(Err(AiApprovalError::Forbidden(
                        "write permission required to submit change plan for approval".to_owned(),
                    )));
                }
                let auth_actor = caller_access.to_authorized_actor(project_id, &actor_for_db);

                let Some(mut row) = load_stored_plan(conn, project_id, &pluid_for_db)? else {
                    return Ok(Err(AiApprovalError::NotFound(format!(
                        "change plan not found: {pluid_for_db}"
                    ))));
                };

                if row.status != "draft" && row.status != "invalid" {
                    return Ok(Err(AiApprovalError::Conflict(format!(
                        "cannot submit change plan for approval while status is '{}'",
                        row.status
                    ))));
                }

                let impact_summary: ImpactSummary =
                    serde_json::from_str(&row.impact_summary_json).unwrap_or_default();

                if row.status == "invalid"
                    || impact_summary.broken_dependency_count > 0
                    || impact_summary.active_items_count == 0
                {
                    let reason = if impact_summary.broken_dependency_count > 0 {
                        format!(
                            "plan has {} item(s) with broken dependencies",
                            impact_summary.broken_dependency_count
                        )
                    } else {
                        "plan has no active items remaining".to_owned()
                    };
                    let _ = record_denied_audit(
                        conn,
                        &rid_for_db,
                        &actor_for_db,
                        "ai.change_plan_submitted_for_approval",
                        &format!("plan_uid={pluid_for_db} reason=plan_invalid"),
                    );
                    return Ok(Err(AiApprovalError::PlanInvalid {
                        plan_uid: pluid_for_db,
                        broken_dependency_count: impact_summary.broken_dependency_count,
                        active_items_count: impact_summary.active_items_count,
                        reason,
                    }));
                }

                if now > row.expires_at_ms {
                    let _ = record_denied_audit(
                        conn,
                        &rid_for_db,
                        &actor_for_db,
                        "ai.change_plan_submitted_for_approval",
                        &format!("plan_uid={pluid_for_db} reason=plan_expired"),
                    );
                    return Ok(Err(AiApprovalError::PlanExpired {
                        plan_uid: pluid_for_db,
                        expires_at_ms: row.expires_at_ms,
                        recovery_options: vec!["repreview".to_owned()],
                    }));
                }

                let mut input_versions: Vec<BoundResourceVersion> =
                    serde_json::from_str(&row.input_versions_json).unwrap_or_default();
                let mut target_versions: Vec<BoundResourceVersion> =
                    serde_json::from_str(&row.target_versions_json).unwrap_or_default();
                redact_bound_versions_for_actor(conn, &auth_actor, &mut input_versions)?;
                redact_bound_versions_for_actor(conn, &auth_actor, &mut target_versions)?;
                let conflicts =
                    evaluate_live_conflicts(conn, &auth_actor, &input_versions, &target_versions)?;
                if !conflicts.is_empty() {
                    let _ = record_denied_audit(
                        conn,
                        &rid_for_db,
                        &actor_for_db,
                        "ai.change_plan_submitted_for_approval",
                        &format!("plan_uid={pluid_for_db} reason=version_conflict"),
                    );
                    return Ok(Err(AiApprovalError::VersionConflict {
                        approval_uid: None,
                        plan_uid: pluid_for_db,
                        conflicts,
                        recovery_options: vec![
                            "reload".to_owned(),
                            "keep_copy".to_owned(),
                            "repreview".to_owned(),
                        ],
                    }));
                }

                let items = load_plan_items(conn, &pluid_for_db)?;
                let init_access =
                    load_subject_live_access(conn, Some(project_id), &row.initiator_uid)?;
                let exec_access =
                    load_subject_live_access(conn, Some(project_id), &row.executor_uid)?;
                let initiator_kind = if init_access.is_agent { "agent" } else { "human" };
                let executor_kind = if exec_access.is_agent { "agent" } else { "human" };
                let (active_item_uids, req_perm) =
                    compute_required_permission(&items, exec_access.exists);

                let bound_active_json =
                    serde_json::to_string(&active_item_uids).unwrap_or_else(|_| "[]".to_owned());
                let req_perm_json =
                    serde_json::to_string(&req_perm).unwrap_or_else(|_| "{}".to_owned());

                let tx = conn.unchecked_transaction()?;
                tx.execute(
                    "UPDATE ai_approvals
                     SET status = 'superseded',
                         decision_reason = 'resubmitted',
                         updated_at_ms = ?1
                     WHERE plan_uid = ?2 AND status = 'pending'",
                    params![now, &pluid_for_db],
                )?;

                tx.execute(
                    "UPDATE ai_change_plans
                     SET status = 'pending_approval', conflict_details_json = '{}', updated_at_ms = ?1
                     WHERE plan_uid = ?2",
                    params![now, &pluid_for_db],
                )?;

                tx.execute(
                    "INSERT INTO ai_approvals (
                        approval_uid, plan_uid, project_id, project_uid, approval_kind,
                        channel, initiator_uid, initiator_kind, executor_uid, executor_kind,
                        bound_plan_hash, bound_input_versions_json, bound_target_versions_json,
                        bound_active_item_uids_json, required_permission_json, status,
                        decision_mode, preauth_uid, decided_by_uid, decided_by_kind,
                        decision_reason, lock_verified_at_ms, verified_resource_keys_json,
                        consumed_by_run_uid, consumed_at_ms, expires_at_ms,
                        created_at_ms, updated_at_ms, decided_at_ms
                     ) VALUES (
                        ?1, ?2, ?3, ?4, 'write_approval',
                        ?5, ?6, ?7, ?8, ?9,
                        ?10, ?11, ?12,
                        ?13, ?14, 'pending',
                        'manual', NULL, NULL, NULL,
                        '', NULL, '[]',
                        NULL, NULL, ?15,
                        ?16, ?16, NULL
                     )",
                    params![
                        &apr_uid_for_db,
                        &pluid_for_db,
                        project_id,
                        &puid_for_db,
                        &row.channel,
                        &row.initiator_uid,
                        initiator_kind,
                        &row.executor_uid,
                        executor_kind,
                        &row.plan_hash,
                        &row.input_versions_json,
                        &row.target_versions_json,
                        &bound_active_json,
                        &req_perm_json,
                        row.expires_at_ms,
                        now,
                    ],
                )?;

                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ai.change_plan_submitted_for_approval', 'allowed', ?3, ?4)",
                    params![
                        &rid_for_db,
                        &actor_for_db,
                        format!(
                            "plan_uid={pluid_for_db} approval_uid={apr_uid_for_db} plan_hash={}",
                            row.plan_hash
                        ),
                        now.to_string(),
                    ],
                )?;
                tx.commit()?;

                row.status = "pending_approval".to_owned();
                row.conflict_details_json = "{}".to_owned();
                row.updated_at_ms = now;

                let stored_apr = load_stored_approval(conn, project_id, &apr_uid_for_db)?
                    .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
                let eligible_approvers = collect_eligible_human_approver_uids(
                    conn,
                    project_id,
                    &req_perm,
                    if !caller_access.is_agent {
                        Some(&actor_for_db)
                    } else {
                        None
                    },
                )?;
                let approval = hydrate_approval_record(
                    conn,
                    &caller_access,
                    &actor_for_db,
                    &project_name,
                    stored_apr,
                    &row,
                    now,
                )?;
                let plan_detail = hydrate_plan_detail(conn, &auth_actor, row, now, true)?;

                Ok(Ok(SubmitOutcome {
                    plan: plan_detail,
                    approval,
                    eligible_approvers,
                }))
            })
            .await??;

        // Deliver in-app + SSE notifications to all eligible active human approvers
        // (using `notify_allow_self` so solo-admin built-in AI plans also notify self).
        for recipient_uid in res.eligible_approvers {
            let _ = self
                .notifications
                .notify_allow_self(NotifyInput {
                    recipient_uid,
                    project_uid: Some(puid.clone()),
                    kind: "ai_pending_approval".to_owned(),
                    resource_type: "ai_approval".to_owned(),
                    resource_uid: res.approval.approval_uid.clone(),
                    actor_uid: res.approval.initiator_uid.clone(),
                    title: res.approval.plan_title.clone(),
                    detail: format!(
                        "plan_uid={} approval_uid={}",
                        res.approval.plan_uid, res.approval.approval_uid
                    ),
                })
                .await;
        }
        self.emit_approval_sse(&res.approval).await;

        Ok((res.plan, res.approval))
    }

    /// Approve a pending write approval:
    /// 1. Human-only (Agent blocked with `AgentSelfApprovalForbidden`)
    /// 2. Live approver write permission (`ApproverWritePermissionRequired`)
    /// 3. Kind (`write_approval`) & status (`pending`) check
    /// 4. Expiry check (persists `expired` on approval & plan)
    /// 5. Plan hash binding check (`bound_plan_hash == plan.plan_hash` & optional `expected_plan_hash`)
    /// 6. Live initiator & executor permission re-check (`PermissionChanged`)
    /// 7. Deterministically re-acquire write leases on target resources (`ResourceLocked` on contention)
    /// 8. Re-verify live input & target versions UNDER lock (`VersionConflict`)
    /// 9. Atomically commit `ai_approvals.status = 'approved'` & `ai_change_plans.status = 'approved'`
    ///    (ZERO business table writes in T119)
    /// 10. Guaranteed release of all temporary verification leases + notification & SSE event
    #[allow(clippy::too_many_arguments)]
    pub async fn approve(
        &self,
        actor_uid: &str,
        _is_root_admin: bool,
        request_id: &str,
        project_uid: &str,
        approval_uid: &str,
        input: ApprovePlanInput,
        now_override: Option<i64>,
    ) -> Result<ApprovalRecord, AiApprovalError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let apruid = approval_uid.trim().to_owned();
        let rid = request_id.to_owned();
        let now = now_ms(now_override);
        let expected_hash = input
            .expected_plan_hash
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let note = input
            .note
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .chars()
            .take(500)
            .collect::<String>();

        struct PreLockContext {
            project_id: i64,
            project_name: String,
            plan_uid: String,
            target_lock_keys: Vec<String>,
        }

        // Phase 1: Pre-lock checks (Steps 1–6) and resolve deterministic target lock keys.
        let actor_p1 = actor.clone();
        let puid_p1 = puid.clone();
        let apruid_p1 = apruid.clone();
        let rid_p1 = rid.clone();
        let expected_hash_p1 = expected_hash.clone();

        let pre = self
            .pool
            .write(move |conn| -> Result<Result<PreLockContext, AiApprovalError>, DbError> {
                // Step 1: Human-only check (before anything else so Agents ALWAYS get 403 AGENT_SELF_APPROVAL_FORBIDDEN).
                let global_caller = load_subject_live_access(conn, None, &actor_p1)?;
                if global_caller.is_agent {
                    let _ = record_denied_audit(
                        conn,
                        &rid_p1,
                        &actor_p1,
                        "ai.approval_approve",
                        &format!("approval_uid={apruid_p1} reason=agent_self_approval_forbidden"),
                    );
                    return Ok(Err(AiApprovalError::AgentSelfApprovalForbidden(
                        "agent accounts cannot approve or self-approve change plans".to_owned(),
                    )));
                }
                if !global_caller.exists || !global_caller.is_active {
                    let _ = record_denied_audit(
                        conn,
                        &rid_p1,
                        &actor_p1,
                        "ai.approval_approve",
                        &format!("approval_uid={apruid_p1} reason=inactive_approver"),
                    );
                    return Ok(Err(AiApprovalError::ApproverWritePermissionRequired(
                        "active human account with write permission is required".to_owned(),
                    )));
                }

                let Some((project_id, project_name)) = load_active_project(conn, &puid_p1)? else {
                    return Ok(Err(AiApprovalError::NotFound(format!(
                        "project not found: {puid_p1}"
                    ))));
                };

                // Step 2a: Base approver write permission on project (viewer/non-member -> 403).
                let caller_access = load_subject_live_access(conn, Some(project_id), &actor_p1)?;
                let base_write = RequiredPermissionSpec {
                    requires_write: true,
                    requires_delete: false,
                    requires_project_admin: false,
                    action_kinds: Vec::new(),
                    executor_registered: false,
                };
                if !caller_access.can_human_approve(&base_write) {
                    let _ = record_denied_audit(
                        conn,
                        &rid_p1,
                        &actor_p1,
                        "ai.approval_approve",
                        &format!(
                            "project_uid={puid_p1} approval_uid={apruid_p1} reason=approver_write_permission_required"
                        ),
                    );
                    return Ok(Err(AiApprovalError::ApproverWritePermissionRequired(
                        "approver must have active write permission on the project".to_owned(),
                    )));
                }

                let Some(apr) = load_stored_approval(conn, project_id, &apruid_p1)? else {
                    return Ok(Err(AiApprovalError::NotFound(format!(
                        "approval not found: {apruid_p1}"
                    ))));
                };
                let Some(plan) = load_stored_plan(conn, project_id, &apr.plan_uid)? else {
                    return Ok(Err(AiApprovalError::NotFound(format!(
                        "change plan not found: {}",
                        apr.plan_uid
                    ))));
                };

                // Step 2b: Plan-specific required permissions (delete / project_admin).
                let req_perm: RequiredPermissionSpec =
                    serde_json::from_str(&apr.required_permission_json).unwrap_or(base_write);
                if !caller_access.can_human_approve(&req_perm) {
                    let _ = record_denied_audit(
                        conn,
                        &rid_p1,
                        &actor_p1,
                        "ai.approval_approve",
                        &format!(
                            "project_uid={puid_p1} approval_uid={apruid_p1} reason=approver_plan_permission_required"
                        ),
                    );
                    return Ok(Err(AiApprovalError::ApproverWritePermissionRequired(
                        "approver lacks required privilege for items in this change plan".to_owned(),
                    )));
                }

                // Step 3: Approval kind & pending status check.
                if apr.approval_kind != "write_approval" {
                    let _ = record_denied_audit(
                        conn,
                        &rid_p1,
                        &actor_p1,
                        "ai.approval_approve",
                        &format!("approval_uid={apruid_p1} reason=deliverable_review_not_write"),
                    );
                    return Ok(Err(AiApprovalError::DeliverableReviewNotWriteApproval(
                        "only write_approval records can authorize writes".to_owned(),
                    )));
                }
                if apr.status != "pending" {
                    let _ = record_denied_audit(
                        conn,
                        &rid_p1,
                        &actor_p1,
                        "ai.approval_approve",
                        &format!(
                            "approval_uid={apruid_p1} reason=already_decided status={}",
                            apr.status
                        ),
                    );
                    return Ok(Err(AiApprovalError::AlreadyDecided {
                        approval_uid: apr.approval_uid,
                        current_status: apr.status,
                    }));
                }

                // Step 4: Expiry check (persist `expired` state).
                let effective_exp = apr.expires_at_ms.min(plan.expires_at_ms);
                if now > apr.expires_at_ms || now > plan.expires_at_ms {
                    let tx = conn.unchecked_transaction()?;
                    tx.execute(
                        "UPDATE ai_approvals
                         SET status = 'expired', decision_reason = 'expired', updated_at_ms = ?1
                         WHERE approval_uid = ?2 AND status = 'pending'",
                        params![now, &apruid_p1],
                    )?;
                    tx.execute(
                        "UPDATE ai_change_plans
                         SET status = 'expired', updated_at_ms = ?1
                         WHERE plan_uid = ?2 AND status = 'pending_approval'",
                        params![now, &apr.plan_uid],
                    )?;
                    let _ = record_denied_audit(
                        &tx,
                        &rid_p1,
                        &actor_p1,
                        "ai.approval_approve",
                        &format!("approval_uid={apruid_p1} reason=approval_expired"),
                    );
                    tx.commit()?;
                    return Ok(Err(AiApprovalError::ApprovalExpired {
                        approval_uid: apr.approval_uid,
                        plan_uid: apr.plan_uid,
                        expires_at_ms: effective_exp,
                        recovery_options: vec!["repreview".to_owned()],
                    }));
                }

                // Step 5: Plan hash binding check.
                if apr.bound_plan_hash != plan.plan_hash {
                    let _ = record_denied_audit(
                        conn,
                        &rid_p1,
                        &actor_p1,
                        "ai.approval_approve",
                        &format!("approval_uid={apruid_p1} reason=plan_hash_changed"),
                    );
                    return Ok(Err(AiApprovalError::PlanChanged {
                        approval_uid: apr.approval_uid,
                        plan_uid: apr.plan_uid,
                        bound_plan_hash: apr.bound_plan_hash,
                        current_plan_hash: plan.plan_hash,
                        recovery_options: vec!["repreview".to_owned()],
                    }));
                }
                if let Some(ref exp_h) = expected_hash_p1
                    && (exp_h != &apr.bound_plan_hash || exp_h != &plan.plan_hash)
                {
                    let _ = record_denied_audit(
                        conn,
                        &rid_p1,
                        &actor_p1,
                        "ai.approval_approve",
                        &format!("approval_uid={apruid_p1} reason=expected_plan_hash_mismatch"),
                    );
                    return Ok(Err(AiApprovalError::PlanChanged {
                        approval_uid: apr.approval_uid,
                        plan_uid: apr.plan_uid,
                        bound_plan_hash: apr.bound_plan_hash,
                        current_plan_hash: plan.plan_hash,
                        recovery_options: vec!["repreview".to_owned()],
                    }));
                }

                // Step 6: Live initiator & executor permission re-check.
                let init_access =
                    load_subject_live_access(conn, Some(project_id), &apr.initiator_uid)?;
                if !init_access.satisfies_write_permission(&req_perm) {
                    let _ = record_denied_audit(
                        conn,
                        &rid_p1,
                        &actor_p1,
                        "ai.approval_approve",
                        &format!(
                            "approval_uid={apruid_p1} initiator_uid={} reason=initiator_permission_changed",
                            apr.initiator_uid
                        ),
                    );
                    return Ok(Err(AiApprovalError::PermissionChanged(
                        "initiator no longer holds active write permission on the project"
                            .to_owned(),
                    )));
                }
                if apr.executor_uid != apr.initiator_uid {
                    let exec_access =
                        load_subject_live_access(conn, Some(project_id), &apr.executor_uid)?;
                    if (exec_access.exists || req_perm.executor_registered)
                        && !exec_access.satisfies_write_permission(&req_perm)
                    {
                        let _ = record_denied_audit(
                            conn,
                            &rid_p1,
                            &actor_p1,
                            "ai.approval_approve",
                            &format!(
                                "approval_uid={apruid_p1} executor_uid={} reason=executor_permission_changed",
                                apr.executor_uid
                            ),
                        );
                        return Ok(Err(AiApprovalError::PermissionChanged(
                            "executor no longer holds active write permission on the project"
                                .to_owned(),
                        )));
                    }
                }

                let bound_target_versions: Vec<BoundResourceVersion> =
                    serde_json::from_str(&apr.bound_target_versions_json).unwrap_or_default();
                let target_lock_keys = collect_target_lock_keys(
                    conn,
                    project_id,
                    &bound_target_versions,
                    &apr.plan_uid,
                )?;

                Ok(Ok(PreLockContext {
                    project_id,
                    project_name,
                    plan_uid: apr.plan_uid,
                    target_lock_keys,
                }))
            })
            .await??;

        // Step 7: Deterministically re-acquire write leases on target resources.
        let mut acquired_leases: Vec<(String, String)> =
            Vec::with_capacity(pre.target_lock_keys.len());
        for key in &pre.target_lock_keys {
            match self
                .edit_lock
                .acquire_lease(key, &actor, "human", APPROVAL_LOCK_VERIFY_TTL_MS, now)
                .await
            {
                Ok(lease) => {
                    acquired_leases.push((lease.resource_key, lease.lease_token));
                }
                Err(EditLockError::AlreadyLocked {
                    holder_uid,
                    expires_at_ms,
                }) => {
                    self.release_leases(&acquired_leases).await;
                    self.audit_denied(
                        &actor,
                        &rid,
                        "ai.approval_approve",
                        &format!(
                            "approval_uid={apruid} reason=resource_locked key={key} holder={holder_uid}"
                        ),
                    )
                    .await;
                    return Err(AiApprovalError::ResourceLocked {
                        resource_key: key.clone(),
                        holder_uid,
                        expires_at_ms,
                    });
                }
                Err(e) => {
                    self.release_leases(&acquired_leases).await;
                    return Err(AiApprovalError::Conflict(format!(
                        "failed to acquire write lease for {key}: {e}"
                    )));
                }
            }
        }

        // Steps 8 & 9: Re-verify live input & target versions UNDER lock and commit approval atomically.
        let verified_keys = pre.target_lock_keys.clone();
        let project_id = pre.project_id;
        let project_name = pre.project_name.clone();
        let plan_uid_p2 = pre.plan_uid.clone();
        let actor_p2 = actor.clone();
        let apruid_p2 = apruid.clone();
        let rid_p2 = rid.clone();
        let note_p2 = note.clone();

        let commit_res = self
            .pool
            .write(move |conn| -> Result<Result<ApprovalRecord, AiApprovalError>, DbError> {
                let Some(mut apr) = load_stored_approval(conn, project_id, &apruid_p2)? else {
                    return Ok(Err(AiApprovalError::NotFound(format!(
                        "approval not found: {apruid_p2}"
                    ))));
                };
                if apr.status != "pending" {
                    return Ok(Err(AiApprovalError::AlreadyDecided {
                        approval_uid: apr.approval_uid,
                        current_status: apr.status,
                    }));
                }
                let Some(mut plan) = load_stored_plan(conn, project_id, &plan_uid_p2)? else {
                    return Ok(Err(AiApprovalError::NotFound(format!(
                        "change plan not found: {plan_uid_p2}"
                    ))));
                };
                if apr.bound_plan_hash != plan.plan_hash {
                    return Ok(Err(AiApprovalError::PlanChanged {
                        approval_uid: apr.approval_uid,
                        plan_uid: apr.plan_uid,
                        bound_plan_hash: apr.bound_plan_hash,
                        current_plan_hash: plan.plan_hash,
                        recovery_options: vec!["repreview".to_owned()],
                    }));
                }
                if now > apr.expires_at_ms || now > plan.expires_at_ms {
                    let effective_exp = apr.expires_at_ms.min(plan.expires_at_ms);
                    let tx = conn.unchecked_transaction()?;
                    tx.execute(
                        "UPDATE ai_approvals
                         SET status = 'expired', decision_reason = 'expired', updated_at_ms = ?1
                         WHERE approval_uid = ?2 AND status = 'pending'",
                        params![now, &apruid_p2],
                    )?;
                    tx.execute(
                        "UPDATE ai_change_plans
                         SET status = 'expired', updated_at_ms = ?1
                         WHERE plan_uid = ?2 AND status = 'pending_approval'",
                        params![now, &plan_uid_p2],
                    )?;
                    tx.commit()?;
                    return Ok(Err(AiApprovalError::ApprovalExpired {
                        approval_uid: apr.approval_uid,
                        plan_uid: apr.plan_uid,
                        expires_at_ms: effective_exp,
                        recovery_options: vec!["repreview".to_owned()],
                    }));
                }

                let caller_access = load_subject_live_access(conn, Some(project_id), &actor_p2)?;
                let auth_actor = caller_access.to_authorized_actor(project_id, &actor_p2);

                let mut bound_inputs: Vec<BoundResourceVersion> =
                    serde_json::from_str(&apr.bound_input_versions_json).unwrap_or_default();
                let mut bound_targets: Vec<BoundResourceVersion> =
                    serde_json::from_str(&apr.bound_target_versions_json).unwrap_or_default();
                redact_bound_versions_for_actor(conn, &auth_actor, &mut bound_inputs)?;
                redact_bound_versions_for_actor(conn, &auth_actor, &mut bound_targets)?;

                let conflicts =
                    evaluate_live_conflicts(conn, &auth_actor, &bound_inputs, &bound_targets)?;
                if !conflicts.is_empty() {
                    let recovery_options = vec![
                        "reload".to_owned(),
                        "keep_copy".to_owned(),
                        "repreview".to_owned(),
                    ];
                    let details = ConflictDetails {
                        conflicts: conflicts.clone(),
                        recovery_options: recovery_options.clone(),
                    };
                    let details_json =
                        serde_json::to_string(&details).unwrap_or_else(|_| "{}".to_owned());
                    let tx = conn.unchecked_transaction()?;
                    tx.execute(
                        "UPDATE ai_change_plans
                         SET conflict_details_json = ?1, updated_at_ms = ?2
                         WHERE plan_uid = ?3",
                        params![&details_json, now, &plan_uid_p2],
                    )?;
                    let _ = record_denied_audit(
                        &tx,
                        &rid_p2,
                        &actor_p2,
                        "ai.approval_approve",
                        &format!(
                            "approval_uid={apruid_p2} plan_uid={plan_uid_p2} reason=version_conflict count={}",
                            conflicts.len()
                        ),
                    );
                    tx.commit()?;
                    return Ok(Err(AiApprovalError::VersionConflict {
                        approval_uid: Some(apr.approval_uid),
                        plan_uid: apr.plan_uid,
                        conflicts,
                        recovery_options,
                    }));
                }

                let verified_keys_json =
                    serde_json::to_string(&verified_keys).unwrap_or_else(|_| "[]".to_owned());
                let tx = conn.unchecked_transaction()?;
                let updated = tx.execute(
                    "UPDATE ai_approvals
                     SET status = 'approved',
                         decided_by_uid = ?1,
                         decided_by_kind = 'human',
                         decision_reason = ?2,
                         lock_verified_at_ms = ?3,
                         verified_resource_keys_json = ?4,
                         decided_at_ms = ?3,
                         updated_at_ms = ?3
                     WHERE approval_uid = ?5 AND status = 'pending'",
                    params![&actor_p2, &note_p2, now, &verified_keys_json, &apruid_p2],
                )?;
                if updated == 0 {
                    return Ok(Err(AiApprovalError::AlreadyDecided {
                        approval_uid: apr.approval_uid,
                        current_status: "changed".to_owned(),
                    }));
                }
                tx.execute(
                    "UPDATE ai_change_plans
                     SET status = 'approved', conflict_details_json = '{}', updated_at_ms = ?1
                     WHERE plan_uid = ?2",
                    params![now, &plan_uid_p2],
                )?;
                crate::agent_dispatch::sync_ai_approval_decision_tx(
                    &tx,
                    &actor_p2,
                    &apruid_p2,
                    true,
                    &note_p2,
                    &rid_p2,
                    now,
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ai.approval_approved', 'allowed', ?3, ?4)",
                    params![
                        &rid_p2,
                        &actor_p2,
                        format!(
                            "approval_uid={apruid_p2} plan_uid={plan_uid_p2} plan_hash={} locked_keys={}",
                            apr.bound_plan_hash,
                            verified_keys.len()
                        ),
                        now.to_string(),
                    ],
                )?;
                tx.commit()?;

                apr.status = "approved".to_owned();
                apr.decided_by_uid = Some(actor_p2.clone());
                apr.decided_by_kind = Some("human".to_owned());
                apr.decision_reason = note_p2;
                apr.lock_verified_at_ms = Some(now);
                apr.verified_resource_keys_json = verified_keys_json;
                apr.decided_at_ms = Some(now);
                apr.updated_at_ms = now;

                plan.status = "approved".to_owned();
                plan.conflict_details_json = "{}".to_owned();
                plan.updated_at_ms = now;

                let rec = hydrate_approval_record(
                    conn,
                    &caller_access,
                    &actor_p2,
                    &project_name,
                    apr,
                    &plan,
                    now,
                )?;
                Ok(Ok(rec))
            })
            .await;

        // Step 10: ALWAYS release temporary verification leases regardless of outcome!
        self.release_leases(&acquired_leases).await;

        let approved = commit_res??;
        if approved.initiator_uid != actor && approved.initiator_kind == "human" {
            let _ = self
                .notifications
                .notify(NotifyInput {
                    recipient_uid: approved.initiator_uid.clone(),
                    project_uid: Some(puid.clone()),
                    kind: "ai_approval_decided".to_owned(),
                    resource_type: "ai_approval".to_owned(),
                    resource_uid: approved.approval_uid.clone(),
                    actor_uid: actor,
                    title: approved.plan_title.clone(),
                    detail: "approved".to_owned(),
                })
                .await;
        }
        self.emit_approval_sse(&approved).await;
        Ok(approved)
    }

    /// Reject a pending write approval (human + write-permission check, ZERO leases/business writes).
    #[allow(clippy::too_many_arguments)]
    pub async fn reject(
        &self,
        actor_uid: &str,
        _is_root_admin: bool,
        request_id: &str,
        project_uid: &str,
        approval_uid: &str,
        input: RejectApprovalInput,
        now_override: Option<i64>,
    ) -> Result<ApprovalRecord, AiApprovalError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let apruid = approval_uid.trim().to_owned();
        let rid = request_id.to_owned();
        let now = now_ms(now_override);
        let reason: String = input
            .reason
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .chars()
            .take(500)
            .collect();

        let actor_db = actor.clone();
        let puid_db = puid.clone();
        let apruid_db = apruid.clone();
        let rid_db = rid.clone();
        let reason_db = reason.clone();

        let rejected = self
            .pool
            .write(move |conn| -> Result<Result<ApprovalRecord, AiApprovalError>, DbError> {
                let global_caller = load_subject_live_access(conn, None, &actor_db)?;
                if global_caller.is_agent {
                    let _ = record_denied_audit(
                        conn,
                        &rid_db,
                        &actor_db,
                        "ai.approval_reject",
                        &format!("approval_uid={apruid_db} reason=agent_forbidden"),
                    );
                    return Ok(Err(AiApprovalError::AgentSelfApprovalForbidden(
                        "agent accounts cannot reject write approvals".to_owned(),
                    )));
                }
                if !global_caller.exists || !global_caller.is_active {
                    return Ok(Err(AiApprovalError::ApproverWritePermissionRequired(
                        "active human account with write permission is required".to_owned(),
                    )));
                }

                let Some((project_id, project_name)) = load_active_project(conn, &puid_db)? else {
                    return Ok(Err(AiApprovalError::NotFound(format!(
                        "project not found: {puid_db}"
                    ))));
                };
                let caller_access = load_subject_live_access(conn, Some(project_id), &actor_db)?;
                let base_write = RequiredPermissionSpec {
                    requires_write: true,
                    requires_delete: false,
                    requires_project_admin: false,
                    action_kinds: Vec::new(),
                    executor_registered: false,
                };
                if !caller_access.can_human_approve(&base_write) {
                    let _ = record_denied_audit(
                        conn,
                        &rid_db,
                        &actor_db,
                        "ai.approval_reject",
                        &format!(
                            "project_uid={puid_db} approval_uid={apruid_db} reason=approver_write_permission_required"
                        ),
                    );
                    return Ok(Err(AiApprovalError::ApproverWritePermissionRequired(
                        "approver must have active write permission on the project".to_owned(),
                    )));
                }

                let Some(mut apr) = load_stored_approval(conn, project_id, &apruid_db)? else {
                    return Ok(Err(AiApprovalError::NotFound(format!(
                        "approval not found: {apruid_db}"
                    ))));
                };
                let Some(mut plan) = load_stored_plan(conn, project_id, &apr.plan_uid)? else {
                    return Ok(Err(AiApprovalError::NotFound(format!(
                        "change plan not found: {}",
                        apr.plan_uid
                    ))));
                };
                if apr.status != "pending" {
                    return Ok(Err(AiApprovalError::AlreadyDecided {
                        approval_uid: apr.approval_uid,
                        current_status: apr.status,
                    }));
                }

                let tx = conn.unchecked_transaction()?;
                tx.execute(
                    "UPDATE ai_approvals
                     SET status = 'rejected',
                         decided_by_uid = ?1,
                         decided_by_kind = 'human',
                         decision_reason = ?2,
                         decided_at_ms = ?3,
                         updated_at_ms = ?3
                     WHERE approval_uid = ?4 AND status = 'pending'",
                    params![&actor_db, &reason_db, now, &apruid_db],
                )?;
                tx.execute(
                    "UPDATE ai_change_plans
                     SET status = 'rejected', updated_at_ms = ?1
                     WHERE plan_uid = ?2",
                    params![now, &apr.plan_uid],
                )?;
                crate::agent_dispatch::sync_ai_approval_decision_tx(
                    &tx,
                    &actor_db,
                    &apruid_db,
                    false,
                    &reason_db,
                    &rid_db,
                    now,
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ai.approval_rejected', 'allowed', ?3, ?4)",
                    params![
                        &rid_db,
                        &actor_db,
                        format!(
                            "approval_uid={apruid_db} plan_uid={} reason={}",
                            apr.plan_uid,
                            redact_secrets(&reason_db)
                        ),
                        now.to_string(),
                    ],
                )?;
                tx.commit()?;

                apr.status = "rejected".to_owned();
                apr.decided_by_uid = Some(actor_db.clone());
                apr.decided_by_kind = Some("human".to_owned());
                apr.decision_reason = reason_db;
                apr.decided_at_ms = Some(now);
                apr.updated_at_ms = now;
                plan.status = "rejected".to_owned();
                plan.updated_at_ms = now;

                let rec = hydrate_approval_record(
                    conn,
                    &caller_access,
                    &actor_db,
                    &project_name,
                    apr,
                    &plan,
                    now,
                )?;
                Ok(Ok(rec))
            })
            .await??;

        if rejected.initiator_uid != actor && rejected.initiator_kind == "human" {
            let _ = self
                .notifications
                .notify(NotifyInput {
                    recipient_uid: rejected.initiator_uid.clone(),
                    project_uid: Some(puid.clone()),
                    kind: "ai_approval_decided".to_owned(),
                    resource_type: "ai_approval".to_owned(),
                    resource_uid: rejected.approval_uid.clone(),
                    actor_uid: actor,
                    title: rejected.plan_title.clone(),
                    detail: "rejected".to_owned(),
                })
                .await;
        }
        self.emit_approval_sse(&rejected).await;
        Ok(rejected)
    }

    /// Revoke a `pending` or unconsumed `approved` write approval.
    /// Allowed for active human `initiator_uid`, `project_admin`, or `root_admin`.
    #[allow(clippy::too_many_arguments)]
    pub async fn revoke(
        &self,
        actor_uid: &str,
        _is_root_admin: bool,
        request_id: &str,
        project_uid: &str,
        approval_uid: &str,
        input: RevokeApprovalInput,
        now_override: Option<i64>,
    ) -> Result<ApprovalRecord, AiApprovalError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let apruid = approval_uid.trim().to_owned();
        let rid = request_id.to_owned();
        let now = now_ms(now_override);
        let reason: String = input
            .reason
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .chars()
            .take(500)
            .collect();

        let actor_db = actor.clone();
        let puid_db = puid.clone();
        let apruid_db = apruid.clone();
        let rid_db = rid.clone();
        let reason_db = reason.clone();

        let revoked = self
            .pool
            .write(move |conn| -> Result<Result<ApprovalRecord, AiApprovalError>, DbError> {
                let global_caller = load_subject_live_access(conn, None, &actor_db)?;
                if global_caller.is_agent {
                    let _ = record_denied_audit(
                        conn,
                        &rid_db,
                        &actor_db,
                        "ai.approval_revoke",
                        &format!("approval_uid={apruid_db} reason=agent_forbidden"),
                    );
                    return Ok(Err(AiApprovalError::AgentSelfApprovalForbidden(
                        "agent accounts cannot revoke write approvals".to_owned(),
                    )));
                }
                if !global_caller.exists || !global_caller.is_active {
                    return Ok(Err(AiApprovalError::Forbidden(
                        "active human account required to revoke approval".to_owned(),
                    )));
                }

                let Some((project_id, project_name)) = load_active_project(conn, &puid_db)? else {
                    return Ok(Err(AiApprovalError::NotFound(format!(
                        "project not found: {puid_db}"
                    ))));
                };
                let caller_access = load_subject_live_access(conn, Some(project_id), &actor_db)?;
                let Some(mut apr) = load_stored_approval(conn, project_id, &apruid_db)? else {
                    return Ok(Err(AiApprovalError::NotFound(format!(
                        "approval not found: {apruid_db}"
                    ))));
                };
                let Some(mut plan) = load_stored_plan(conn, project_id, &apr.plan_uid)? else {
                    return Ok(Err(AiApprovalError::NotFound(format!(
                        "change plan not found: {}",
                        apr.plan_uid
                    ))));
                };

                let is_initiator = apr.initiator_uid == actor_db;
                let is_admin = caller_access.is_root_admin
                    || caller_access.project_role.as_deref() == Some("project_admin");
                let is_approver = apr.decided_by_uid.as_deref() == Some(actor_db.as_str());
                if !(is_initiator || is_admin || is_approver) {
                    let _ = record_denied_audit(
                        conn,
                        &rid_db,
                        &actor_db,
                        "ai.approval_revoke",
                        &format!("approval_uid={apruid_db} reason=revoke_forbidden"),
                    );
                    return Ok(Err(AiApprovalError::Forbidden(
                        "only the initiator, approver, project_admin, or root_admin can revoke an approval"
                            .to_owned(),
                    )));
                }

                if !matches!(apr.status.as_str(), "pending" | "approved")
                    || apr.consumed_at_ms.is_some()
                {
                    return Ok(Err(AiApprovalError::AlreadyDecided {
                        approval_uid: apr.approval_uid,
                        current_status: apr.status,
                    }));
                }

                let tx = conn.unchecked_transaction()?;
                tx.execute(
                    "UPDATE ai_approvals
                     SET status = 'revoked',
                         decided_by_uid = ?1,
                         decided_by_kind = 'human',
                         decision_reason = ?2,
                         decided_at_ms = COALESCE(decided_at_ms, ?3),
                         updated_at_ms = ?3
                     WHERE approval_uid = ?4 AND status IN ('pending', 'approved') AND consumed_at_ms IS NULL",
                    params![&actor_db, &reason_db, now, &apruid_db],
                )?;
                tx.execute(
                    "UPDATE ai_change_plans
                     SET status = 'revoked', updated_at_ms = ?1
                     WHERE plan_uid = ?2",
                    params![now, &apr.plan_uid],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ai.approval_revoked', 'allowed', ?3, ?4)",
                    params![
                        &rid_db,
                        &actor_db,
                        format!(
                            "approval_uid={apruid_db} plan_uid={} reason={}",
                            apr.plan_uid,
                            redact_secrets(&reason_db)
                        ),
                        now.to_string(),
                    ],
                )?;
                tx.commit()?;

                apr.status = "revoked".to_owned();
                apr.decided_by_uid = Some(actor_db.clone());
                apr.decided_by_kind = Some("human".to_owned());
                apr.decision_reason = reason_db;
                apr.decided_at_ms = apr.decided_at_ms.or(Some(now));
                apr.updated_at_ms = now;
                plan.status = "revoked".to_owned();
                plan.updated_at_ms = now;

                let rec = hydrate_approval_record(
                    conn,
                    &caller_access,
                    &actor_db,
                    &project_name,
                    apr,
                    &plan,
                    now,
                )?;
                Ok(Ok(rec))
            })
            .await??;

        self.emit_approval_sse(&revoked).await;
        Ok(revoked)
    }

    /// List approvals for a project (newest first), optionally filtered by `status` and/or `plan_uid`.
    pub async fn list_project_approvals(
        &self,
        actor_uid: &str,
        _is_root_admin: bool,
        project_uid: &str,
        filter: ListProjectApprovalsFilter,
        now_override: Option<i64>,
    ) -> Result<Vec<ApprovalRecord>, AiApprovalError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let status_f = filter
            .status
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let plan_f = filter
            .plan_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let now = now_ms(now_override);

        self.pool
            .read(
                move |conn| -> Result<Result<Vec<ApprovalRecord>, AiApprovalError>, DbError> {
                    let Some((project_id, project_name)) = load_active_project(conn, &puid)? else {
                        return Ok(Err(AiApprovalError::NotFound(format!(
                            "project not found: {puid}"
                        ))));
                    };
                    let access = load_subject_live_access(conn, Some(project_id), &actor)?;
                    if !access.exists
                        || !access.is_active
                        || (!access.is_root_admin && access.project_role.is_none())
                    {
                        return Ok(Err(AiApprovalError::Forbidden(
                            "project membership required to view approvals".to_owned(),
                        )));
                    }

                    let mut stmt = conn.prepare(
                        "SELECT approval_uid, plan_uid, project_id, project_uid, approval_kind,
                            channel, initiator_uid, initiator_kind, executor_uid, executor_kind,
                            bound_plan_hash, bound_input_versions_json, bound_target_versions_json,
                            bound_active_item_uids_json, required_permission_json, status,
                            decision_mode, preauth_uid, decided_by_uid, decided_by_kind,
                            decision_reason, lock_verified_at_ms, verified_resource_keys_json,
                            consumed_by_run_uid, consumed_at_ms, expires_at_ms,
                            created_at_ms, updated_at_ms, decided_at_ms
                     FROM ai_approvals
                     WHERE project_id = ?1
                     ORDER BY created_at_ms DESC, id DESC",
                    )?;
                    let rows = stmt
                        .query_map(params![project_id], row_to_stored_approval)?
                        .collect::<Result<Vec<_>, _>>()?;

                    let mut out = Vec::new();
                    for row in rows {
                        if let Some(ref st) = status_f
                            && !row.status.eq_ignore_ascii_case(st)
                        {
                            continue;
                        }
                        if let Some(ref pf) = plan_f
                            && &row.plan_uid != pf
                        {
                            continue;
                        }
                        if let Some(plan) = load_stored_plan(conn, project_id, &row.plan_uid)? {
                            out.push(hydrate_approval_record(
                                conn,
                                &access,
                                &actor,
                                &project_name,
                                row,
                                &plan,
                                now,
                            )?);
                        }
                    }
                    Ok(Ok(out))
                },
            )
            .await?
    }

    /// List all pending approvals across accessible projects where the caller is an active human
    /// holding live write permission. Agents, viewers, and revoked members always receive `[]`.
    pub async fn list_my_pending_approvals(
        &self,
        actor_uid: &str,
        _is_root_admin: bool,
        project_uid_filter: Option<&str>,
        now_override: Option<i64>,
    ) -> Result<Vec<ApprovalRecord>, AiApprovalError> {
        let actor = actor_uid.trim().to_owned();
        let proj_filter = project_uid_filter
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let now = now_ms(now_override);

        let list = self
            .pool
            .read(move |conn| -> Result<Vec<ApprovalRecord>, DbError> {
                let global = load_subject_live_access(conn, None, &actor)?;
                if !global.exists || !global.is_active || global.is_agent {
                    return Ok(Vec::new());
                }

                let mut stmt = conn.prepare(
                    "SELECT a.approval_uid, a.plan_uid, a.project_id, a.project_uid, a.approval_kind,
                            a.channel, a.initiator_uid, a.initiator_kind, a.executor_uid, a.executor_kind,
                            a.bound_plan_hash, a.bound_input_versions_json, a.bound_target_versions_json,
                            a.bound_active_item_uids_json, a.required_permission_json, a.status,
                            a.decision_mode, a.preauth_uid, a.decided_by_uid, a.decided_by_kind,
                            a.decision_reason, a.lock_verified_at_ms, a.verified_resource_keys_json,
                            a.consumed_by_run_uid, a.consumed_at_ms, a.expires_at_ms,
                            a.created_at_ms, a.updated_at_ms, a.decided_at_ms,
                            pr.name
                     FROM ai_approvals a
                     JOIN projects pr ON pr.id = a.project_id
                     WHERE a.status = 'pending'
                       AND a.approval_kind = 'write_approval'
                       AND pr.deleted_at_ms IS NULL
                       AND pr.status = 'active'
                     ORDER BY a.created_at_ms DESC, a.id DESC",
                )?;
                let rows = stmt
                    .query_map([], |r| {
                        let stored = row_to_stored_approval(r)?;
                        let project_name: String = r.get(29)?;
                        Ok((stored, project_name))
                    })?
                    .collect::<Result<Vec<_>, _>>()?;

                let mut out = Vec::new();
                for (row, project_name) in rows {
                    if let Some(ref pf) = proj_filter
                        && &row.project_uid != pf
                    {
                        continue;
                    }
                    let access = load_subject_live_access(conn, Some(row.project_id), &actor)?;
                    let req: RequiredPermissionSpec =
                        serde_json::from_str(&row.required_permission_json).unwrap_or(
                            RequiredPermissionSpec {
                                requires_write: true,
                                requires_delete: false,
                                requires_project_admin: false,
                                action_kinds: Vec::new(),
                                executor_registered: false,
                            },
                        );
                    if !access.can_human_approve(&req) {
                        continue;
                    }
                    if let Some(plan) = load_stored_plan(conn, row.project_id, &row.plan_uid)? {
                        out.push(hydrate_approval_record(
                            conn,
                            &access,
                            &actor,
                            &project_name,
                            row,
                            &plan,
                            now,
                        )?);
                    }
                }
                Ok(out)
            })
            .await?;
        Ok(list)
    }

    /// Fetch a single approval with live expiry/conflict/hash/permission hydration.
    pub async fn get_approval(
        &self,
        actor_uid: &str,
        _is_root_admin: bool,
        project_uid: &str,
        approval_uid: &str,
        now_override: Option<i64>,
    ) -> Result<ApprovalRecord, AiApprovalError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let apruid = approval_uid.trim().to_owned();
        let now = now_ms(now_override);

        self.pool
            .read(
                move |conn| -> Result<Result<ApprovalRecord, AiApprovalError>, DbError> {
                    let Some((project_id, project_name)) = load_active_project(conn, &puid)? else {
                        return Ok(Err(AiApprovalError::NotFound(format!(
                            "project not found: {puid}"
                        ))));
                    };
                    let access = load_subject_live_access(conn, Some(project_id), &actor)?;
                    if !access.exists
                        || !access.is_active
                        || (!access.is_root_admin && access.project_role.is_none())
                    {
                        return Ok(Err(AiApprovalError::Forbidden(
                            "project membership required to view approval".to_owned(),
                        )));
                    }
                    let Some(row) = load_stored_approval(conn, project_id, &apruid)? else {
                        return Ok(Err(AiApprovalError::NotFound(format!(
                            "approval not found: {apruid}"
                        ))));
                    };
                    let Some(plan) = load_stored_plan(conn, project_id, &row.plan_uid)? else {
                        return Ok(Err(AiApprovalError::NotFound(format!(
                            "change plan not found: {}",
                            row.plan_uid
                        ))));
                    };
                    let rec = hydrate_approval_record(
                        conn,
                        &access,
                        &actor,
                        &project_name,
                        row,
                        &plan,
                        now,
                    )?;
                    Ok(Ok(rec))
                },
            )
            .await?
    }

    /// Commit-time gate verifying that an approval is a valid, unconsumed, non-expired,
    /// non-conflicting `write_approval` whose approver, initiator, and executor still hold
    /// live write permissions (`R10/10.3#12c`, `R10/10.3#12d`).
    /// Passing any non-`write_approval` kind (e.g. `"deliverable_review"`) is strictly rejected
    /// with `DeliverableReviewNotWriteApproval` and NEVER mutates approval or plan state.
    pub async fn verify_approval_for_commit(
        &self,
        project_uid: &str,
        approval_uid: &str,
        expected_plan_uid: &str,
        approval_kind: &str,
        now_override: Option<i64>,
    ) -> Result<ApprovalRecord, AiApprovalError> {
        let puid = project_uid.trim().to_owned();
        let apruid = approval_uid.trim().to_owned();
        let exp_plan = expected_plan_uid.trim().to_owned();
        let kind = approval_kind.trim().to_owned();
        let now = now_ms(now_override);

        if kind != "write_approval" {
            self.audit_denied(
                "system",
                "approval-commit-verify",
                "ai.approval_verify_commit",
                &format!("approval_uid={apruid} kind={kind} reason=deliverable_review_not_write"),
            )
            .await;
            return Err(AiApprovalError::DeliverableReviewNotWriteApproval(
                "deliverable review cannot substitute for write approval".to_owned(),
            ));
        }

        self.pool
            .read(
                move |conn| -> Result<Result<ApprovalRecord, AiApprovalError>, DbError> {
                    let Some((project_id, project_name)) = load_active_project(conn, &puid)? else {
                        return Ok(Err(AiApprovalError::NotFound(format!(
                            "project not found: {puid}"
                        ))));
                    };
                    let Some(apr) = load_stored_approval(conn, project_id, &apruid)? else {
                        return Ok(Err(AiApprovalError::NotFound(format!(
                            "approval not found: {apruid}"
                        ))));
                    };
                    if apr.plan_uid != exp_plan {
                        return Ok(Err(AiApprovalError::InvalidInput(format!(
                            "approval {apruid} is bound to plan {}, not {exp_plan}",
                            apr.plan_uid
                        ))));
                    }
                    if apr.approval_kind != "write_approval" {
                        return Ok(Err(AiApprovalError::DeliverableReviewNotWriteApproval(
                            "deliverable review cannot substitute for write approval".to_owned(),
                        )));
                    }
                    let Some(plan) = load_stored_plan(conn, project_id, &apr.plan_uid)? else {
                        return Ok(Err(AiApprovalError::NotFound(format!(
                            "change plan not found: {}",
                            apr.plan_uid
                        ))));
                    };

                    if apr.status == "expired"
                        || now > apr.expires_at_ms
                        || now > plan.expires_at_ms
                    {
                        return Ok(Err(AiApprovalError::ApprovalExpired {
                            approval_uid: apr.approval_uid,
                            plan_uid: apr.plan_uid,
                            expires_at_ms: apr.expires_at_ms.min(plan.expires_at_ms),
                            recovery_options: vec!["repreview".to_owned()],
                        }));
                    }
                    if apr.status != "approved" || apr.consumed_at_ms.is_some() {
                        return Ok(Err(AiApprovalError::AlreadyDecided {
                            approval_uid: apr.approval_uid,
                            current_status: if apr.consumed_at_ms.is_some() {
                                "consumed".to_owned()
                            } else {
                                apr.status
                            },
                        }));
                    }
                    if apr.bound_plan_hash != plan.plan_hash {
                        return Ok(Err(AiApprovalError::PlanChanged {
                            approval_uid: apr.approval_uid,
                            plan_uid: apr.plan_uid,
                            bound_plan_hash: apr.bound_plan_hash,
                            current_plan_hash: plan.plan_hash,
                            recovery_options: vec!["repreview".to_owned()],
                        }));
                    }

                    let req_perm: RequiredPermissionSpec = serde_json::from_str(
                        &apr.required_permission_json,
                    )
                    .unwrap_or(RequiredPermissionSpec {
                        requires_write: true,
                        requires_delete: false,
                        requires_project_admin: false,
                        action_kinds: Vec::new(),
                        executor_registered: false,
                    });

                    let Some(approver_uid) = apr.decided_by_uid.clone() else {
                        return Ok(Err(AiApprovalError::PermissionChanged(
                            "approval has no recorded human approver".to_owned(),
                        )));
                    };
                    let approver_access =
                        load_subject_live_access(conn, Some(project_id), &approver_uid)?;
                    if !approver_access.can_human_approve(&req_perm) {
                        return Ok(Err(AiApprovalError::PermissionChanged(
                            "approver no longer holds active human write permission".to_owned(),
                        )));
                    }
                    let init_access =
                        load_subject_live_access(conn, Some(project_id), &apr.initiator_uid)?;
                    if !init_access.satisfies_write_permission(&req_perm) {
                        return Ok(Err(AiApprovalError::PermissionChanged(
                            "initiator no longer holds active write permission".to_owned(),
                        )));
                    }
                    if apr.executor_uid != apr.initiator_uid {
                        let exec_access =
                            load_subject_live_access(conn, Some(project_id), &apr.executor_uid)?;
                        if (exec_access.exists || req_perm.executor_registered)
                            && !exec_access.satisfies_write_permission(&req_perm)
                        {
                            return Ok(Err(AiApprovalError::PermissionChanged(
                                "executor no longer holds active write permission".to_owned(),
                            )));
                        }
                    }

                    let auth_actor = approver_access.to_authorized_actor(project_id, &approver_uid);
                    let mut bound_inputs: Vec<BoundResourceVersion> =
                        serde_json::from_str(&apr.bound_input_versions_json).unwrap_or_default();
                    let mut bound_targets: Vec<BoundResourceVersion> =
                        serde_json::from_str(&apr.bound_target_versions_json).unwrap_or_default();
                    redact_bound_versions_for_actor(conn, &auth_actor, &mut bound_inputs)?;
                    redact_bound_versions_for_actor(conn, &auth_actor, &mut bound_targets)?;
                    let conflicts =
                        evaluate_live_conflicts(conn, &auth_actor, &bound_inputs, &bound_targets)?;
                    if !conflicts.is_empty() {
                        return Ok(Err(AiApprovalError::VersionConflict {
                            approval_uid: Some(apr.approval_uid),
                            plan_uid: apr.plan_uid,
                            conflicts,
                            recovery_options: vec![
                                "reload".to_owned(),
                                "keep_copy".to_owned(),
                                "repreview".to_owned(),
                            ],
                        }));
                    }

                    let rec = hydrate_approval_record(
                        conn,
                        &approver_access,
                        &approver_uid,
                        &project_name,
                        apr,
                        &plan,
                        now,
                    )?;
                    Ok(Ok(rec))
                },
            )
            .await?
    }
}

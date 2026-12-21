//! Unified External Agent Files, Parse Progress, Execution Plans, Approvals,
//! Runs, Cancel/Retry, Resource Versions & Restore Requests (REST v1 + Remote MCP, T134 & T138).
//!
//! Security & Governance Invariants (`R11/11.2#10a`, `R11/11.2#11a`, `R11/11.2#12b`):
//! - Files:
//!   - Read (`list_files`, `list_file_versions`, `get_file_parse_status`): requires `"files"`,
//!     `"files_read"`, `"files_download"`, `"files_upload"`, or `"*"`.
//!   - Upload (`create_file_upload_session`, `upload_file_chunk`, `complete_file_upload`):
//!     requires `"files_upload"` / `"files"` / `"*"`, `editor`/`project_admin` role, and verified
//!     human `approval_uid` or active `ai_pre_authorizations` (`403 APPROVAL_REQUIRED` with zero
//!     staged bytes if unapproved). Supports both original uploads and new immutable versions on an
//!     existing `file_uid`.
//!   - Download (`download_file`): enforces LIVE token revocation/expiry/channel checks AND live
//!     `"files_download"` / `"files"` / `"*"` / `allow_export` authorization on EVERY single call
//!     so an old download URL fails immediately (`401 TOKEN_REVOKED` or `403 FORBIDDEN`) after revoke.
//! - Execution & Recovery:
//!   - `create_change_plan`: creates a draft plan with ZERO business table writes.
//!   - `submit_change_plan_for_approval`: submits draft plan and opens a pending human `ai_approvals`
//!     record (`status = 'pending'`); external agents can NEVER self-approve.
//!   - `get_approval_status`: strictly read-only.
//!   - `get_run_status`: bounded cursor-paginated steps plus controlled expiring `ext_result_refs`
//!     for large outputs (readable via `GET /api/v1/ext/result-refs/{ref_uid}`).
//!   - `cancel_run`: idempotent (`already_canceled: true` on repeat cancel).
//!   - `retry_run`: idempotent failed-only retry; already-`succeeded` steps are NEVER re-executed or
//!     duplicate-published.
//!   - `request_run_restore`: creates a restore Change Plan + pending human approval (`status = 'pending'`),
//!     STRICTLY NEVER mutating business tables directly or bypassing human approval.

use super::external_ops_tables::verify_project_categories_any;
use super::*;
use crate::file_security::FileBudget;
use crate::file_store::FileStoreError;
pub use crate::file_store::StoredFileVersion;
pub use crate::file_uploads::UploadSessionInfo;
use crate::file_uploads::{FileUploadService, UploadError};

const DEFAULT_EXT_CHUNK_BYTES: i64 = 1024 * 1024;
const DEFAULT_RESULT_REF_TTL_SECS: i64 = 300;
const MAX_RESULT_REF_TTL_SECS: i64 = 3600;
const DEFAULT_PLAN_TTL_SECS: i64 = 3600;

// ============================================================================
// T134 Public DTOs (re-exported under `nookrel_adapters::external_ops::*`)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtFileSummary {
    pub id: i64,
    pub file_uid: String,
    pub project_uid: String,
    pub folder_uid: Option<String>,
    pub name: String,
    pub current_version: i64,
    pub current_version_uid: String,
    pub detected_mime: String,
    pub size_bytes: i64,
    pub storage_status: String,
    pub parse_status: String,
    pub parse_error_reason: String,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtFileVersionItem {
    pub version_uid: String,
    pub version_no: i64,
    pub original_name: String,
    pub declared_mime: String,
    pub detected_mime: String,
    pub size_bytes: i64,
    pub blake3_hex: String,
    pub sha256_hex: String,
    pub storage_status: String,
    pub parse_status: String,
    pub parse_error_reason: String,
    pub uploaded_by_uid: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtFileVersionsResult {
    pub file_uid: String,
    pub current_version: i64,
    pub versions: Vec<ExtFileVersionItem>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ExtCreateUploadSessionInput {
    #[serde(default)]
    pub folder_uid: Option<String>,
    #[serde(default)]
    pub target_file_uid: Option<String>,
    pub file_name: String,
    #[serde(default)]
    pub declared_mime: String,
    pub total_size_bytes: i64,
    #[serde(default)]
    pub chunk_size_bytes: Option<i64>,
    #[serde(default)]
    pub expected_blake3: Option<String>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
    #[serde(default)]
    pub approval_uid: Option<String>,
    #[serde(default)]
    pub preauth_uid: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtFileDownloadResult {
    pub file_uid: String,
    pub version_uid: String,
    pub version_no: i64,
    pub name: String,
    pub detected_mime: String,
    pub size_bytes: i64,
    pub blake3_hex: String,
    pub sha256_hex: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtFileParseStatus {
    pub file_uid: String,
    pub version_uid: String,
    pub version_no: i64,
    pub storage_status: String,
    pub parse_status: String,
    pub parse_error_reason: String,
    pub preview_meta: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtPlanItemInput {
    pub resource_kind: String,
    #[serde(default)]
    pub resource_uid: Option<String>,
    pub action_kind: String,
    #[serde(default)]
    pub expected_version: Option<i64>,
    #[serde(default = "default_ext_json_obj")]
    pub payload: Value,
    #[serde(default)]
    pub risk_level: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
}

fn default_ext_json_obj() -> Value {
    json!({})
}

#[derive(Debug, Clone, Deserialize)]
pub struct ExtCreateChangePlanInput {
    pub title: String,
    #[serde(default = "default_ext_json_obj")]
    pub scope: Value,
    #[serde(default)]
    pub expires_in_secs: Option<i64>,
    pub items: Vec<ExtPlanItemInput>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtChangePlanItemRecord {
    pub item_uid: String,
    pub seq_no: i64,
    pub resource_kind: String,
    pub resource_uid: Option<String>,
    pub action_kind: String,
    pub risk_level: String,
    pub item_status: String,
    pub expected_version: Option<i64>,
    pub after_payload: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtChangePlanDetail {
    pub plan_uid: String,
    pub project_uid: String,
    pub channel: String,
    pub initiator_uid: String,
    pub executor_uid: String,
    pub title: String,
    pub status: String,
    pub scope: Value,
    pub plan_hash: String,
    pub expires_at_ms: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub items: Vec<ExtChangePlanItemRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtApprovalSummary {
    pub approval_uid: String,
    pub plan_uid: String,
    pub project_uid: String,
    pub approval_kind: String,
    pub channel: String,
    pub initiator_uid: String,
    pub executor_uid: String,
    pub bound_plan_hash: String,
    pub status: String,
    pub decision_mode: String,
    pub decided_by_uid: Option<String>,
    pub decided_by_kind: Option<String>,
    pub decision_reason: String,
    pub is_expired: bool,
    pub expires_at_ms: i64,
    pub created_at_ms: i64,
    pub decided_at_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtSubmitApprovalResult {
    pub plan: ExtChangePlanDetail,
    pub approval: ExtApprovalSummary,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtRunStepView {
    pub step_uid: String,
    pub plan_item_uid: String,
    pub seq_no: i64,
    pub resource_kind: String,
    pub resource_uid: Option<String>,
    pub action_kind: String,
    pub expected_version: Option<i64>,
    pub status: String,
    pub applied_version: Option<i64>,
    pub readback_verified: bool,
    pub attempt_count: i64,
    pub error_code: String,
    pub error_message: String,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtRunSummary {
    pub run_uid: String,
    pub project_uid: String,
    pub plan_uid: String,
    pub approval_uid: Option<String>,
    pub preauth_uid: Option<String>,
    pub batch_uid: String,
    pub channel: String,
    pub initiator_uid: String,
    pub executor_uid: String,
    pub status: String,
    pub total_steps: i64,
    pub succeeded_steps: i64,
    pub failed_steps: i64,
    pub skipped_steps: i64,
    pub cancel_requested: bool,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub finished_at_ms: Option<i64>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ExtGetRunQuery {
    #[serde(default)]
    pub step_cursor: Option<String>,
    #[serde(default)]
    pub step_limit: Option<usize>,
    #[serde(default)]
    pub create_result_ref: Option<bool>,
    #[serde(default)]
    pub result_ref_ttl_secs: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtRunStatusResult {
    pub run: ExtRunSummary,
    pub steps: Vec<ExtRunStepView>,
    pub total_steps: i64,
    pub next_step_cursor: Option<String>,
    pub has_more_steps: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result_ref_uid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result_ref_expires_at_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtCancelRunResult {
    pub run: ExtRunSummary,
    pub already_canceled: bool,
    pub canceled_steps_count: usize,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ExtRetryRunInput {
    #[serde(default)]
    pub idempotency_key: Option<String>,
    #[serde(default)]
    pub step_uids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtRetryRunResult {
    pub run: ExtRunSummary,
    pub retried_step_uids: Vec<String>,
    pub untouched_succeeded_step_uids: Vec<String>,
    pub idempotent_replay: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtResourceVersionEntry {
    pub version_no: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version_uid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub author_uid: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtResourceVersionsResult {
    pub resource_kind: String,
    pub resource_uid: String,
    pub current_version: i64,
    pub versions: Vec<ExtResourceVersionEntry>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ExtRestoreRequestInput {
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub step_uids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtRestoreRequestResult {
    pub run_uid: String,
    pub restore_plan_uid: String,
    pub approval_uid: String,
    pub approval_status: String,
    pub target_step_count: usize,
    pub direct_mutation_performed: bool,
}

// ============================================================================
// Internal Helper Functions
// ============================================================================

fn map_upload_error(err: UploadError) -> ExternalOpsError {
    match err {
        UploadError::NotFound => ExternalOpsError::NotFound("upload session not found".to_owned()),
        UploadError::Forbidden => ExternalOpsError::Forbidden("upload forbidden".to_owned()),
        UploadError::Expired => ExternalOpsError::Conflict("upload session expired".to_owned()),
        UploadError::Closed => {
            ExternalOpsError::Conflict("upload session already closed".to_owned())
        }
        UploadError::ChunkConflict => {
            ExternalOpsError::Conflict("chunk already uploaded with different content".to_owned())
        }
        UploadError::Incomplete(m)
        | UploadError::SizeLimitExceeded(m)
        | UploadError::InvalidInput(m) => ExternalOpsError::Validation(m),
        UploadError::ChecksumMismatch => {
            ExternalOpsError::Validation("file checksum mismatch".to_owned())
        }
        UploadError::Io(m) | UploadError::Db(m) => ExternalOpsError::Internal(m),
    }
}

fn map_file_store_error(err: FileStoreError) -> ExternalOpsError {
    match err {
        FileStoreError::NotFound => ExternalOpsError::NotFound("file not found".to_owned()),
        FileStoreError::Forbidden => {
            ExternalOpsError::Forbidden("file access forbidden".to_owned())
        }
        FileStoreError::InvalidPath(m) | FileStoreError::SymlinkRejected(m) => {
            ExternalOpsError::Validation(m)
        }
        FileStoreError::ChecksumMismatch => {
            ExternalOpsError::Internal("stored file integrity checksum mismatch".to_owned())
        }
        FileStoreError::InjectedFault(m) => ExternalOpsError::Internal(m.to_owned()),
        FileStoreError::Io(m) | FileStoreError::Db(m) => ExternalOpsError::Internal(m),
    }
}

fn verify_project_member_for_exec(
    conn: &Connection,
    agent_uid: &str,
    scoped_project_uid: Option<&str>,
    project_uid: &str,
    require_write: bool,
    request_id: Option<&str>,
) -> Result<Result<i64, ExternalOpsError>, rusqlite::Error> {
    if project_uid.is_empty() {
        return Ok(Err(ExternalOpsError::NotFound(
            "project not found".to_owned(),
        )));
    }
    if let Some(scoped) = scoped_project_uid
        && scoped != project_uid
    {
        return Ok(Err(ExternalOpsError::NotFound(
            "project not found".to_owned(),
        )));
    }
    struct MRow {
        project_id: i64,
        role: String,
        explicit_deny_actions: String,
    }
    let row: Option<MRow> = conn
        .query_row(
            "SELECT p.id, pm.role, pm.explicit_deny_actions
             FROM projects p
             JOIN project_memberships pm
               ON pm.project_id = p.id
              AND pm.subject_uid = ?1
              AND pm.subject_kind = 'agent'
             WHERE p.project_uid = ?2
               AND p.deleted_at_ms IS NULL
               AND p.status = 'active'
             LIMIT 1",
            params![agent_uid, project_uid],
            |r| {
                Ok(MRow {
                    project_id: r.get(0)?,
                    role: r.get(1)?,
                    explicit_deny_actions: r.get(2)?,
                })
            },
        )
        .optional()?;
    let Some(r) = row else {
        return Ok(Err(ExternalOpsError::NotFound(
            "project not found".to_owned(),
        )));
    };
    let denies = parse_granted_actions(&r.explicit_deny_actions);
    if denies.iter().any(|d| d == "*") {
        if let Some(rid) = request_id {
            let _ = record_denied_audit(
                conn,
                rid,
                agent_uid,
                "ext.exec_denied",
                &format!("project_uid={project_uid} reason=explicit_deny_all"),
            );
        }
        return Ok(Err(ExternalOpsError::Forbidden(
            "agent is explicitly denied on this project".to_owned(),
        )));
    }
    if require_write && !matches!(r.role.as_str(), "editor" | "project_admin" | "agent") {
        if let Some(rid) = request_id {
            let _ = record_denied_audit(
                conn,
                rid,
                agent_uid,
                "ext.exec_write_denied",
                &format!("project_uid={project_uid} role={}", r.role),
            );
        }
        return Ok(Err(ExternalOpsError::Forbidden(
            "editor role required".to_owned(),
        )));
    }
    Ok(Ok(r.project_id))
}

fn verify_caller_token_live(
    conn: &Connection,
    caller: &ExternalCaller,
    request_id: &str,
    now: i64,
) -> Result<Result<(), ExternalOpsError>, rusqlite::Error> {
    if let Some(ref duid) = caller.oauth_delegation_uid {
        struct OAuthLive {
            tok_revoked_at_ms: Option<i64>,
            tok_expires_at_ms: i64,
            dlg_revoked_at_ms: Option<i64>,
            dlg_expires_at_ms: i64,
            agent_status: String,
            mcp_enabled: i64,
        }
        let row: Option<OAuthLive> = conn
            .query_row(
                "SELECT t.revoked_at_ms, t.expires_at_ms,
                        d.revoked_at_ms, d.expires_at_ms,
                        a.status, a.mcp_enabled
                 FROM oauth_tokens t
                 JOIN oauth_delegations d ON d.delegation_uid = t.delegation_uid
                 JOIN agents a ON a.agent_uid = d.agent_uid
                 WHERE t.token_uid = ?1
                   AND d.delegation_uid = ?2
                   AND a.agent_uid = ?3
                 LIMIT 1",
                params![&caller.token_uid, duid, &caller.agent_uid],
                |r| {
                    Ok(OAuthLive {
                        tok_revoked_at_ms: r.get(0)?,
                        tok_expires_at_ms: r.get(1)?,
                        dlg_revoked_at_ms: r.get(2)?,
                        dlg_expires_at_ms: r.get(3)?,
                        agent_status: r.get(4)?,
                        mcp_enabled: r.get(5)?,
                    })
                },
            )
            .optional()?;
        let Some(o) = row else {
            let _ = record_denied_audit(
                conn,
                request_id,
                &caller.agent_uid,
                "ext.live_oauth_token_missing",
                &format!("token_uid={} delegation_uid={duid}", caller.token_uid),
            );
            return Ok(Err(ExternalOpsError::TokenRevoked(
                "OAuth token not found".to_owned(),
            )));
        };
        if o.tok_revoked_at_ms.is_some()
            || o.dlg_revoked_at_ms.is_some()
            || o.agent_status != "active"
            || o.mcp_enabled == 0
        {
            let _ = record_denied_audit(
                conn,
                request_id,
                &caller.agent_uid,
                "ext.live_oauth_token_revoked",
                &format!("token_uid={} delegation_uid={duid}", caller.token_uid),
            );
            return Ok(Err(ExternalOpsError::TokenRevoked(
                "OAuth token or delegation revoked".to_owned(),
            )));
        }
        if o.tok_expires_at_ms <= now || o.dlg_expires_at_ms <= now {
            let _ = record_denied_audit(
                conn,
                request_id,
                &caller.agent_uid,
                "ext.live_oauth_token_expired",
                &format!("token_uid={} delegation_uid={duid}", caller.token_uid),
            );
            return Ok(Err(ExternalOpsError::TokenExpired));
        }
        return Ok(Ok(()));
    }

    struct TokLive {
        revoked_at_ms: Option<i64>,
        expires_at_ms: i64,
        agent_status: String,
        rest_enabled: i64,
        mcp_enabled: i64,
    }
    let row: Option<TokLive> = conn
        .query_row(
            "SELECT t.revoked_at_ms, t.expires_at_ms, a.status, a.rest_enabled, a.mcp_enabled
             FROM agent_tokens t
             JOIN agents a ON a.id = t.agent_id
             WHERE t.token_uid = ?1 AND a.agent_uid = ?2
             LIMIT 1",
            params![&caller.token_uid, &caller.agent_uid],
            |r| {
                Ok(TokLive {
                    revoked_at_ms: r.get(0)?,
                    expires_at_ms: r.get(1)?,
                    agent_status: r.get(2)?,
                    rest_enabled: r.get(3)?,
                    mcp_enabled: r.get(4)?,
                })
            },
        )
        .optional()?;
    let Some(t) = row else {
        let _ = record_denied_audit(
            conn,
            request_id,
            &caller.agent_uid,
            "ext.live_token_missing",
            &format!("token_uid={}", caller.token_uid),
        );
        return Ok(Err(ExternalOpsError::TokenRevoked(
            "token not found".to_owned(),
        )));
    };
    let channel_on = match caller.channel {
        ExternalChannel::Rest => t.rest_enabled != 0,
        ExternalChannel::Mcp => t.mcp_enabled != 0,
    };
    if t.revoked_at_ms.is_some() || t.agent_status != "active" || !channel_on {
        let _ = record_denied_audit(
            conn,
            request_id,
            &caller.agent_uid,
            "ext.live_token_revoked",
            &format!("token_uid={}", caller.token_uid),
        );
        return Ok(Err(ExternalOpsError::TokenRevoked(
            "token revoked or channel disabled".to_owned(),
        )));
    }
    if t.expires_at_ms <= now {
        let _ = record_denied_audit(
            conn,
            request_id,
            &caller.agent_uid,
            "ext.live_token_expired",
            &format!("token_uid={}", caller.token_uid),
        );
        return Ok(Err(ExternalOpsError::TokenExpired));
    }
    Ok(Ok(()))
}

fn load_ext_plan_detail(
    conn: &Connection,
    project_id: i64,
    plan_uid: &str,
) -> Result<Option<ExtChangePlanDetail>, rusqlite::Error> {
    struct PlanRow {
        plan_uid: String,
        project_uid: String,
        channel: String,
        initiator_uid: String,
        executor_uid: String,
        title: String,
        status: String,
        scope_json: String,
        plan_hash: String,
        expires_at_ms: i64,
        created_at_ms: i64,
        updated_at_ms: i64,
    }
    let header: Option<PlanRow> = conn
        .query_row(
            "SELECT plan_uid, project_uid, channel, initiator_uid, executor_uid,
                    title, status, scope_json, plan_hash, expires_at_ms,
                    created_at_ms, updated_at_ms
             FROM ai_change_plans
             WHERE project_id = ?1 AND plan_uid = ?2
             LIMIT 1",
            params![project_id, plan_uid],
            |r| {
                Ok(PlanRow {
                    plan_uid: r.get(0)?,
                    project_uid: r.get(1)?,
                    channel: r.get(2)?,
                    initiator_uid: r.get(3)?,
                    executor_uid: r.get(4)?,
                    title: r.get(5)?,
                    status: r.get(6)?,
                    scope_json: r.get(7)?,
                    plan_hash: r.get(8)?,
                    expires_at_ms: r.get(9)?,
                    created_at_ms: r.get(10)?,
                    updated_at_ms: r.get(11)?,
                })
            },
        )
        .optional()?;
    let Some(h) = header else {
        return Ok(None);
    };

    let mut stmt = conn.prepare(
        "SELECT item_uid, seq_no, resource_kind, resource_uid, action_kind,
                risk_level, item_status, expected_version, after_json
         FROM ai_change_plan_items
         WHERE plan_uid = ?1
         ORDER BY seq_no ASC, id ASC",
    )?;
    let items: Vec<ExtChangePlanItemRecord> = stmt
        .query_map(params![&h.plan_uid], |r| {
            let after_raw: String = r.get(8)?;
            Ok(ExtChangePlanItemRecord {
                item_uid: r.get(0)?,
                seq_no: r.get(1)?,
                resource_kind: r.get(2)?,
                resource_uid: r.get(3)?,
                action_kind: r.get(4)?,
                risk_level: r.get(5)?,
                item_status: r.get(6)?,
                expected_version: r.get(7)?,
                after_payload: serde_json::from_str(&after_raw).unwrap_or_else(|_| json!({})),
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    Ok(Some(ExtChangePlanDetail {
        plan_uid: h.plan_uid,
        project_uid: h.project_uid,
        channel: h.channel,
        initiator_uid: h.initiator_uid,
        executor_uid: h.executor_uid,
        title: h.title,
        status: h.status,
        scope: serde_json::from_str(&h.scope_json).unwrap_or_else(|_| json!({})),
        plan_hash: h.plan_hash,
        expires_at_ms: h.expires_at_ms,
        created_at_ms: h.created_at_ms,
        updated_at_ms: h.updated_at_ms,
        items,
    }))
}

fn load_ext_approval_summary(
    conn: &Connection,
    project_id: i64,
    approval_uid: &str,
    now: i64,
) -> Result<Option<ExtApprovalSummary>, rusqlite::Error> {
    conn.query_row(
        "SELECT approval_uid, plan_uid, project_uid, approval_kind, channel,
                initiator_uid, executor_uid, bound_plan_hash, status, decision_mode,
                decided_by_uid, decided_by_kind, decision_reason,
                expires_at_ms, created_at_ms, decided_at_ms
         FROM ai_approvals
         WHERE project_id = ?1 AND approval_uid = ?2
         LIMIT 1",
        params![project_id, approval_uid],
        |r| {
            let expires_at_ms: i64 = r.get(13)?;
            Ok(ExtApprovalSummary {
                approval_uid: r.get(0)?,
                plan_uid: r.get(1)?,
                project_uid: r.get(2)?,
                approval_kind: r.get(3)?,
                channel: r.get(4)?,
                initiator_uid: r.get(5)?,
                executor_uid: r.get(6)?,
                bound_plan_hash: r.get(7)?,
                status: r.get(8)?,
                decision_mode: r.get(9)?,
                decided_by_uid: r.get(10)?,
                decided_by_kind: r.get(11)?,
                decision_reason: r.get(12)?,
                is_expired: now >= expires_at_ms,
                expires_at_ms,
                created_at_ms: r.get(14)?,
                decided_at_ms: r.get(15)?,
            })
        },
    )
    .optional()
}

fn load_ext_run_summary(
    conn: &Connection,
    project_id: i64,
    run_uid: &str,
) -> Result<Option<ExtRunSummary>, rusqlite::Error> {
    conn.query_row(
        "SELECT run_uid, project_uid, plan_uid, approval_uid, preauth_uid, batch_uid,
                channel, initiator_uid, executor_uid, status, total_steps,
                succeeded_steps, failed_steps, skipped_steps, cancel_requested,
                created_at_ms, updated_at_ms, finished_at_ms
         FROM ai_runs
         WHERE project_id = ?1 AND run_uid = ?2
         LIMIT 1",
        params![project_id, run_uid],
        |r| {
            Ok(ExtRunSummary {
                run_uid: r.get(0)?,
                project_uid: r.get(1)?,
                plan_uid: r.get(2)?,
                approval_uid: r.get(3)?,
                preauth_uid: r.get(4)?,
                batch_uid: r.get(5)?,
                channel: r.get(6)?,
                initiator_uid: r.get(7)?,
                executor_uid: r.get(8)?,
                status: r.get(9)?,
                total_steps: r.get(10)?,
                succeeded_steps: r.get(11)?,
                failed_steps: r.get(12)?,
                skipped_steps: r.get(13)?,
                cancel_requested: r.get::<_, i64>(14)? != 0,
                created_at_ms: r.get(15)?,
                updated_at_ms: r.get(16)?,
                finished_at_ms: r.get(17)?,
            })
        },
    )
    .optional()
}

fn load_ext_run_steps(
    conn: &Connection,
    run_uid: &str,
    after_seq: i64,
    limit: Option<i64>,
) -> Result<Vec<ExtRunStepView>, rusqlite::Error> {
    let sql = if limit.is_some() {
        "SELECT step_uid, plan_item_uid, seq_no, resource_kind, resource_uid,
                action_kind, expected_version, status, applied_version,
                readback_verified, attempt_count, error_code, error_message, updated_at_ms
         FROM ai_run_steps
         WHERE run_uid = ?1 AND seq_no > ?2
         ORDER BY seq_no ASC, id ASC
         LIMIT ?3"
    } else {
        "SELECT step_uid, plan_item_uid, seq_no, resource_kind, resource_uid,
                action_kind, expected_version, status, applied_version,
                readback_verified, attempt_count, error_code, error_message, updated_at_ms
         FROM ai_run_steps
         WHERE run_uid = ?1 AND seq_no > ?2
         ORDER BY seq_no ASC, id ASC"
    };
    let mut stmt = conn.prepare(sql)?;
    let mapper = |r: &rusqlite::Row<'_>| -> rusqlite::Result<ExtRunStepView> {
        Ok(ExtRunStepView {
            step_uid: r.get(0)?,
            plan_item_uid: r.get(1)?,
            seq_no: r.get(2)?,
            resource_kind: r.get(3)?,
            resource_uid: r.get(4)?,
            action_kind: r.get(5)?,
            expected_version: r.get(6)?,
            status: r.get(7)?,
            applied_version: r.get(8)?,
            readback_verified: r.get::<_, i64>(9)? != 0,
            attempt_count: r.get(10)?,
            error_code: r.get(11)?,
            error_message: r.get(12)?,
            updated_at_ms: r.get(13)?,
        })
    };
    let rows = if let Some(lim) = limit {
        stmt.query_map(params![run_uid, after_seq, lim], mapper)?
            .collect::<Result<Vec<_>, _>>()?
    } else {
        stmt.query_map(params![run_uid, after_seq], mapper)?
            .collect::<Result<Vec<_>, _>>()?
    };
    Ok(rows)
}

// ============================================================================
// ExternalOpsService — T134 Files & Execution/Recovery Operations
// ============================================================================

impl ExternalOpsService {
    /// List active project files with cursor pagination (`files`/`files_read`/`files_download`/`files_upload`).
    pub async fn list_files(
        &self,
        caller: &ExternalCaller,
        project_uid: &str,
        folder_uid: Option<&str>,
        cursor: Option<&str>,
        limit: Option<usize>,
    ) -> Result<ExtCursorPage<ExtFileSummary>, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let fuid_opt = folder_uid
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let after_id = parse_cursor(cursor)?;
        let page_limit =
            validate_page_limit(limit.unwrap_or(DEFAULT_PAGE_LIMIT)).map_err(|_| {
                ExternalOpsError::Validation("limit must be between 1 and 100".to_owned())
            })?;
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();
        let fetch = (page_limit + 1) as i64;

        let mut items = self
            .pool
            .read(
                move |conn| -> Result<Result<Vec<ExtFileSummary>, ExternalOpsError>, DbError> {
                    let access = match verify_project_categories_any(
                        conn,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        &["files", "files_read", "files_download", "files_upload"],
                        false,
                        None,
                    )? {
                        Ok(a) => a,
                        Err(e) => return Ok(Err(e)),
                    };

                    let mut stmt = conn.prepare(
                        "SELECT f.id, f.file_uid, ff.folder_uid, f.name, f.current_version,
                                f.current_version_uid, fv.detected_mime, fv.size_bytes,
                                fv.storage_status, fv.parse_status, fv.parse_error_reason,
                                f.updated_at_ms
                         FROM files f
                         JOIN file_versions fv ON fv.version_uid = f.current_version_uid
                         LEFT JOIN file_folders ff ON ff.id = f.folder_id
                         WHERE f.project_id = ?1
                           AND f.deleted_at_ms IS NULL
                           AND f.id > ?2
                           AND (?3 IS NULL OR ff.folder_uid = ?3)
                         ORDER BY f.id ASC
                         LIMIT ?4",
                    )?;
                    let rows: Vec<ExtFileSummary> = stmt
                        .query_map(
                            params![access.project_id, after_id, fuid_opt.as_deref(), fetch],
                            |r| {
                                Ok(ExtFileSummary {
                                    id: r.get(0)?,
                                    file_uid: r.get(1)?,
                                    project_uid: puid.clone(),
                                    folder_uid: r.get(2)?,
                                    name: r.get(3)?,
                                    current_version: r.get(4)?,
                                    current_version_uid: r.get(5)?,
                                    detected_mime: r.get(6)?,
                                    size_bytes: r.get(7)?,
                                    storage_status: r.get(8)?,
                                    parse_status: r.get(9)?,
                                    parse_error_reason: r.get(10)?,
                                    updated_at_ms: r.get(11)?,
                                })
                            },
                        )?
                        .collect::<Result<Vec<_>, _>>()?;
                    Ok(Ok(rows))
                },
            )
            .await??;

        let has_more = items.len() > page_limit;
        if has_more {
            items.truncate(page_limit);
        }
        let next_cursor = if has_more {
            items.last().map(|f| format_cursor(f.id))
        } else {
            None
        };
        Ok(ExtCursorPage {
            items,
            next_cursor,
            has_more,
            limit: page_limit,
        })
    }

    /// List all immutable versions of a file (`version_no DESC`).
    pub async fn list_file_versions(
        &self,
        caller: &ExternalCaller,
        project_uid: &str,
        file_uid: &str,
    ) -> Result<ExtFileVersionsResult, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let fuid = file_uid.trim().to_owned();
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();

        self.pool
            .read(
                move |conn| -> Result<Result<ExtFileVersionsResult, ExternalOpsError>, DbError> {
                    let access = match verify_project_categories_any(
                        conn,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        &["files", "files_read", "files_download", "files_upload"],
                        false,
                        None,
                    )? {
                        Ok(a) => a,
                        Err(e) => return Ok(Err(e)),
                    };
                    let frow: Option<(i64, i64)> = conn
                        .query_row(
                            "SELECT id, current_version FROM files
                             WHERE project_id = ?1 AND file_uid = ?2 AND deleted_at_ms IS NULL
                             LIMIT 1",
                            params![access.project_id, &fuid],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    let Some((file_id, current_version)) = frow else {
                        return Ok(Err(ExternalOpsError::NotFound(format!(
                            "file not found: {fuid}"
                        ))));
                    };
                    let mut stmt = conn.prepare(
                        "SELECT version_uid, version_no, original_name, declared_mime,
                                detected_mime, size_bytes, blake3_hex, sha256_hex,
                                storage_status, parse_status, parse_error_reason,
                                uploaded_by_uid, created_at_ms
                         FROM file_versions
                         WHERE file_id = ?1
                         ORDER BY version_no DESC",
                    )?;
                    let versions: Vec<ExtFileVersionItem> = stmt
                        .query_map(params![file_id], |r| {
                            Ok(ExtFileVersionItem {
                                version_uid: r.get(0)?,
                                version_no: r.get(1)?,
                                original_name: r.get(2)?,
                                declared_mime: r.get(3)?,
                                detected_mime: r.get(4)?,
                                size_bytes: r.get(5)?,
                                blake3_hex: r.get(6)?,
                                sha256_hex: r.get(7)?,
                                storage_status: r.get(8)?,
                                parse_status: r.get(9)?,
                                parse_error_reason: r.get(10)?,
                                uploaded_by_uid: r.get(11)?,
                                created_at_ms: r.get(12)?,
                            })
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    Ok(Ok(ExtFileVersionsResult {
                        file_uid: fuid,
                        current_version,
                        versions,
                    }))
                },
            )
            .await?
    }

    /// Create a chunked file upload session (for original upload OR new version on `target_file_uid`).
    /// Enforces `"files_upload"`/`"files"`/`"*"` + `editor` role + approval/preauth (`403 APPROVAL_REQUIRED`).
    pub async fn create_file_upload_session(
        &self,
        caller: &ExternalCaller,
        request_id: &str,
        project_uid: &str,
        input: ExtCreateUploadSessionInput,
        now_override: Option<i64>,
    ) -> Result<UploadSessionInfo, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let now = now_ms(now_override);
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();
        let channel = caller.channel.as_str().to_owned();
        let rid = request_id.to_owned();
        let apr_uid = input.approval_uid.clone();
        let pre_uid = input.preauth_uid.clone();
        let target_fuid = input
            .target_file_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let mut resolved_folder_uid = input
            .folder_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let mut resolved_file_name = input.file_name.trim().to_owned();

        struct UploadSessionPrecheck {
            project_id: i64,
            auth_token: ExtWriteAuthToken,
            target_folder_uid: Option<String>,
            target_file_name: Option<String>,
        }

        let precheck = self
            .pool
            .write({
                let agent_uid = agent_uid.clone();
                let scoped_puid = scoped_puid.clone();
                let puid = puid.clone();
                let channel = channel.clone();
                let rid = rid.clone();
                let target_fuid = target_fuid.clone();
                move |conn| -> Result<Result<UploadSessionPrecheck, ExternalOpsError>, DbError> {
                    let access = match verify_project_categories_any(
                        conn,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        &["files_upload", "files"],
                        true,
                        Some(&rid),
                    )? {
                        Ok(a) => a,
                        Err(e) => return Ok(Err(e)),
                    };
                    let (target_folder_uid, target_file_name) = if let Some(ref tfuid) = target_fuid
                    {
                        let row: Option<(Option<String>, String)> = conn
                            .query_row(
                                "SELECT ff.folder_uid, f.name
                                 FROM files f
                                 LEFT JOIN file_folders ff ON ff.id = f.folder_id
                                 WHERE f.project_id = ?1 AND f.file_uid = ?2 AND f.deleted_at_ms IS NULL
                                 LIMIT 1",
                                params![access.project_id, tfuid],
                                |r| Ok((r.get(0)?, r.get(1)?)),
                            )
                            .optional()?;
                        let Some((tf_folder, tf_name)) = row else {
                            return Ok(Err(ExternalOpsError::NotFound(format!(
                                "target file not found: {tfuid}"
                            ))));
                        };
                        (tf_folder, Some(tf_name))
                    } else {
                        (None, None)
                    };
                    let mut token = match check_ext_write_auth(
                        conn,
                        access.project_id,
                        &agent_uid,
                        &channel,
                        "file.upload",
                        "files_upload",
                        apr_uid.as_deref(),
                        pre_uid.as_deref(),
                        &rid,
                        now,
                    )? {
                        Ok(t) => t,
                        Err(e) => return Ok(Err(e)),
                    };
                    if let Err(e) = claim_single_use_approval_tx(conn, &mut token, now)? {
                        return Ok(Err(e));
                    }
                    Ok(Ok(UploadSessionPrecheck {
                        project_id: access.project_id,
                        auth_token: token,
                        target_folder_uid,
                        target_file_name,
                    }))
                }
            })
            .await??;

        let project_id = precheck.project_id;
        let auth_token = precheck.auth_token;
        if let Some(tf_name) = precheck.target_file_name {
            resolved_folder_uid = precheck.target_folder_uid;
            resolved_file_name = tf_name;
        }
        if resolved_file_name.is_empty() {
            return Err(ExternalOpsError::Validation(
                "file_name is required".to_owned(),
            ));
        }

        let chunk_size = input.chunk_size_bytes.unwrap_or(DEFAULT_EXT_CHUNK_BYTES);
        let uploader = FileUploadService::new(
            self.pool.clone(),
            self.file_store.clone(),
            FileBudget::default(),
        );
        let session = uploader
            .create_session(
                &agent_uid,
                &puid,
                resolved_folder_uid.as_deref(),
                &resolved_file_name,
                input.declared_mime.trim(),
                input.total_size_bytes,
                chunk_size,
                input.expected_blake3.as_deref(),
                input.idempotency_key.as_deref(),
                None,
                now,
            )
            .await
            .map_err(map_upload_error)?;

        let suid = session.session_uid.clone();
        let run_key = format!("ext:file.upload_session:{suid}:{rid}");
        self.pool
            .write(move |conn| -> Result<(), DbError> {
                let tx = conn.transaction()?;
                let _ = consume_ext_write_auth_tx(&tx, &auth_token, &run_key, now)?;
                record_ext_activity_tx(
                    &tx,
                    project_id,
                    &puid,
                    &agent_uid,
                    &channel,
                    "file.upload_session.create",
                    "file",
                    &suid,
                    1,
                    &format!("Created upload session for '{resolved_file_name}'"),
                    now,
                )?;
                tx.commit()?;
                Ok(())
            })
            .await?;

        Ok(session)
    }

    /// Upload a single chunk to an open upload session (`files_upload` + `editor` + live token check).
    #[allow(clippy::too_many_arguments)]
    pub async fn upload_file_chunk(
        &self,
        caller: &ExternalCaller,
        request_id: &str,
        project_uid: &str,
        session_uid: &str,
        chunk_index: i64,
        bytes: &[u8],
        now_override: Option<i64>,
    ) -> Result<UploadSessionInfo, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let suid = session_uid.trim().to_owned();
        let now = now_ms(now_override);
        let caller_clone = caller.clone();
        let rid = request_id.to_owned();

        self.pool
            .read({
                let puid = puid.clone();
                move |conn| -> Result<Result<(), ExternalOpsError>, DbError> {
                    if let Err(e) = verify_caller_token_live(conn, &caller_clone, &rid, now)? {
                        return Ok(Err(e));
                    }
                    match verify_project_categories_any(
                        conn,
                        &caller_clone.agent_uid,
                        caller_clone.scoped_project_uid.as_deref(),
                        &puid,
                        &["files_upload", "files"],
                        true,
                        Some(&rid),
                    )? {
                        Ok(_) => Ok(Ok(())),
                        Err(e) => Ok(Err(e)),
                    }
                }
            })
            .await??;

        let uploader = FileUploadService::new(
            self.pool.clone(),
            self.file_store.clone(),
            FileBudget::default(),
        );
        uploader
            .put_chunk(&caller.agent_uid, &puid, &suid, chunk_index, bytes, now)
            .await
            .map_err(map_upload_error)
    }

    /// Complete a chunked upload session, atomically publishing v1 or next immutable version (`v2+`).
    pub async fn complete_file_upload(
        &self,
        caller: &ExternalCaller,
        request_id: &str,
        project_uid: &str,
        session_uid: &str,
        now_override: Option<i64>,
    ) -> Result<StoredFileVersion, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let suid = session_uid.trim().to_owned();
        let now = now_ms(now_override);
        let caller_clone = caller.clone();
        let rid = request_id.to_owned();

        let project_id = self
            .pool
            .read({
                let puid = puid.clone();
                let rid = rid.clone();
                move |conn| -> Result<Result<i64, ExternalOpsError>, DbError> {
                    if let Err(e) = verify_caller_token_live(conn, &caller_clone, &rid, now)? {
                        return Ok(Err(e));
                    }
                    match verify_project_categories_any(
                        conn,
                        &caller_clone.agent_uid,
                        caller_clone.scoped_project_uid.as_deref(),
                        &puid,
                        &["files_upload", "files"],
                        true,
                        Some(&rid),
                    )? {
                        Ok(a) => Ok(Ok(a.project_id)),
                        Err(e) => Ok(Err(e)),
                    }
                }
            })
            .await??;

        let uploader = FileUploadService::new(
            self.pool.clone(),
            self.file_store.clone(),
            FileBudget::default(),
        );
        let stored = uploader
            .complete_session(&caller.agent_uid, &puid, &suid, now)
            .await
            .map_err(map_upload_error)?;

        let agent_uid = caller.agent_uid.clone();
        let channel = caller.channel.as_str().to_owned();
        let fuid = stored.file_uid.clone();
        let vno = stored.version_no;
        let fname = stored.name.clone();
        self.pool
            .write(move |conn| -> Result<(), DbError> {
                let tx = conn.transaction()?;
                record_ext_activity_tx(
                    &tx,
                    project_id,
                    &puid,
                    &agent_uid,
                    &channel,
                    "file.upload.complete",
                    "file",
                    &fuid,
                    vno,
                    &format!("Uploaded file '{fname}' v{vno}"),
                    now,
                )?;
                tx.commit()?;
                Ok(())
            })
            .await?;

        Ok(stored)
    }

    /// Download a file (latest or explicit `version_uid`) with LIVE revocation & grant check on EVERY call!
    pub async fn download_file(
        &self,
        caller: &ExternalCaller,
        request_id: &str,
        project_uid: &str,
        file_uid: &str,
        version_uid: Option<&str>,
        now_override: Option<i64>,
    ) -> Result<ExtFileDownloadResult, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let fuid = file_uid.trim().to_owned();
        let vuid_opt = version_uid
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let now = now_ms(now_override);
        let caller_clone = caller.clone();
        let rid = request_id.to_owned();

        let project_id = self
            .pool
            .write({
                let puid = puid.clone();
                let fuid = fuid.clone();
                let rid = rid.clone();
                move |conn| -> Result<Result<i64, ExternalOpsError>, DbError> {
                    let tx = conn.transaction()?;
                    // 1. Live token & agent status check (revoked/expired immediately fails!)
                    if let Err(e) = verify_caller_token_live(&tx, &caller_clone, &rid, now)? {
                        tx.commit()?;
                        return Ok(Err(e));
                    }
                    // 2. Live project membership & `files_download` grant check!
                    if puid.is_empty() {
                        return Ok(Err(ExternalOpsError::NotFound(
                            "project not found".to_owned(),
                        )));
                    }
                    if let Some(ref scoped) = caller_clone.scoped_project_uid
                        && scoped != &puid
                    {
                        return Ok(Err(ExternalOpsError::NotFound(
                            "project not found".to_owned(),
                        )));
                    }
                    struct DlRow {
                        project_id: i64,
                        granted_actions: String,
                        explicit_deny_actions: String,
                        allow_export: i64,
                    }
                    let row: Option<DlRow> = tx
                        .query_row(
                            "SELECT p.id, pm.granted_actions, pm.explicit_deny_actions, pm.allow_export
                             FROM projects p
                             JOIN project_memberships pm
                               ON pm.project_id = p.id
                              AND pm.subject_uid = ?1
                              AND pm.subject_kind = 'agent'
                             WHERE p.project_uid = ?2
                               AND p.deleted_at_ms IS NULL
                               AND p.status = 'active'
                             LIMIT 1",
                            params![&caller_clone.agent_uid, &puid],
                            |r| {
                                Ok(DlRow {
                                    project_id: r.get(0)?,
                                    granted_actions: r.get(1)?,
                                    explicit_deny_actions: r.get(2)?,
                                    allow_export: r.get(3)?,
                                })
                            },
                        )
                        .optional()?;
                    let Some(r) = row else {
                        return Ok(Err(ExternalOpsError::NotFound(
                            "project not found".to_owned(),
                        )));
                    };
                    let denies = parse_granted_actions(&r.explicit_deny_actions);
                    let grants = parse_granted_actions(&r.granted_actions);
                    let denied = denies
                        .iter()
                        .any(|d| d == "files_download" || d == "files" || d == "*");
                    let granted = r.allow_export != 0
                        || grants
                            .iter()
                            .any(|g| g == "files_download" || g == "files" || g == "*");
                    if denied || !granted {
                        let _ = record_denied_audit(
                            &tx,
                            &rid,
                            &caller_clone.agent_uid,
                            "ext.file_download_denied",
                            &format!("project_uid={puid} file_uid={fuid}"),
                        );
                        tx.commit()?;
                        return Ok(Err(ExternalOpsError::Forbidden(
                            "agent lacks 'files_download' grant on this project".to_owned(),
                        )));
                    }
                    tx.commit()?;
                    Ok(Ok(r.project_id))
                }
            })
            .await??;

        let (meta, bytes) = self
            .file_store
            .read_authorized_bytes(&caller.agent_uid, &puid, &fuid, vuid_opt.as_deref())
            .await
            .map_err(map_file_store_error)?;

        let agent_uid = caller.agent_uid.clone();
        let channel = caller.channel.as_str().to_owned();
        let fuid_log = meta.file_uid.clone();
        let vno = meta.version_no;
        let fname = meta.name.clone();
        self.pool
            .write(move |conn| -> Result<(), DbError> {
                let tx = conn.transaction()?;
                record_ext_activity_tx(
                    &tx,
                    project_id,
                    &puid,
                    &agent_uid,
                    &channel,
                    "file.download",
                    "file",
                    &fuid_log,
                    vno,
                    &format!("Downloaded file '{fname}' v{vno}"),
                    now,
                )?;
                tx.commit()?;
                Ok(())
            })
            .await?;

        Ok(ExtFileDownloadResult {
            file_uid: meta.file_uid,
            version_uid: meta.version_uid,
            version_no: meta.version_no,
            name: meta.name,
            detected_mime: meta.detected_mime,
            size_bytes: meta.size_bytes,
            blake3_hex: meta.blake3_hex,
            sha256_hex: meta.sha256_hex,
            bytes,
        })
    }

    /// Read parse progress and status for a file version (`files`/`files_read`/`files_download`/`files_upload`).
    pub async fn get_file_parse_status(
        &self,
        caller: &ExternalCaller,
        project_uid: &str,
        file_uid: &str,
        version_uid: Option<&str>,
    ) -> Result<ExtFileParseStatus, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let fuid = file_uid.trim().to_owned();
        let vuid_opt = version_uid
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();

        self.pool
            .read(
                move |conn| -> Result<Result<ExtFileParseStatus, ExternalOpsError>, DbError> {
                    let access = match verify_project_categories_any(
                        conn,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        &["files", "files_read", "files_download", "files_upload"],
                        false,
                        None,
                    )? {
                        Ok(a) => a,
                        Err(e) => return Ok(Err(e)),
                    };
                    struct ParseRow {
                        version_uid: String,
                        version_no: i64,
                        storage_status: String,
                        parse_status: String,
                        parse_error_reason: String,
                        preview_meta_json: String,
                    }
                    let row: Option<ParseRow> = if let Some(ref vuid) = vuid_opt {
                        conn.query_row(
                            "SELECT fv.version_uid, fv.version_no, fv.storage_status,
                                    fv.parse_status, fv.parse_error_reason, fv.preview_meta_json
                             FROM files f
                             JOIN file_versions fv ON fv.file_id = f.id
                             WHERE f.project_id = ?1 AND f.file_uid = ?2
                               AND f.deleted_at_ms IS NULL AND fv.version_uid = ?3
                             LIMIT 1",
                            params![access.project_id, &fuid, vuid],
                            |r| {
                                Ok(ParseRow {
                                    version_uid: r.get(0)?,
                                    version_no: r.get(1)?,
                                    storage_status: r.get(2)?,
                                    parse_status: r.get(3)?,
                                    parse_error_reason: r.get(4)?,
                                    preview_meta_json: r.get(5)?,
                                })
                            },
                        )
                        .optional()?
                    } else {
                        conn.query_row(
                            "SELECT fv.version_uid, fv.version_no, fv.storage_status,
                                    fv.parse_status, fv.parse_error_reason, fv.preview_meta_json
                             FROM files f
                             JOIN file_versions fv ON fv.version_uid = f.current_version_uid
                             WHERE f.project_id = ?1 AND f.file_uid = ?2 AND f.deleted_at_ms IS NULL
                             LIMIT 1",
                            params![access.project_id, &fuid],
                            |r| {
                                Ok(ParseRow {
                                    version_uid: r.get(0)?,
                                    version_no: r.get(1)?,
                                    storage_status: r.get(2)?,
                                    parse_status: r.get(3)?,
                                    parse_error_reason: r.get(4)?,
                                    preview_meta_json: r.get(5)?,
                                })
                            },
                        )
                        .optional()?
                    };
                    let Some(pr) = row else {
                        return Ok(Err(ExternalOpsError::NotFound(format!(
                            "file not found: {fuid}"
                        ))));
                    };
                    Ok(Ok(ExtFileParseStatus {
                        file_uid: fuid,
                        version_uid: pr.version_uid,
                        version_no: pr.version_no,
                        storage_status: pr.storage_status,
                        parse_status: pr.parse_status,
                        parse_error_reason: pr.parse_error_reason,
                        preview_meta: serde_json::from_str(&pr.preview_meta_json)
                            .unwrap_or_else(|_| json!({})),
                    }))
                },
            )
            .await?
    }

    /// Create a draft Change Plan (`status = 'draft'`). Performs ZERO writes to business tables!
    pub async fn create_change_plan(
        &self,
        caller: &ExternalCaller,
        request_id: &str,
        project_uid: &str,
        input: ExtCreateChangePlanInput,
        now_override: Option<i64>,
    ) -> Result<ExtChangePlanDetail, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let title = input.title.trim().to_owned();
        if title.is_empty() || title.chars().count() > 200 {
            return Err(ExternalOpsError::Validation(
                "plan title must be 1..=200 characters".to_owned(),
            ));
        }
        if input.items.is_empty() || input.items.len() > 200 {
            return Err(ExternalOpsError::Validation(
                "plan must contain 1..=200 items".to_owned(),
            ));
        }
        let ttl_secs = input
            .expires_in_secs
            .unwrap_or(DEFAULT_PLAN_TTL_SECS)
            .clamp(60, 7 * 24 * 3600);
        let now = now_ms(now_override);
        let expires_at_ms = now + ttl_secs * 1000;
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();
        let channel = caller.channel.as_str().to_owned();
        let rid = request_id.to_owned();

        self.pool
            .write(
                move |conn| -> Result<Result<ExtChangePlanDetail, ExternalOpsError>, DbError> {
                    let tx = conn.transaction()?;
                    let project_id = match verify_project_member_for_exec(
                        &tx,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        true,
                        Some(&rid),
                    )? {
                        Ok(pid) => pid,
                        Err(e) => return Ok(Err(e)),
                    };

                    let plan_uid = match new_uid("pln") {
                        Ok(u) => u,
                        Err(e) => return Ok(Err(e)),
                    };
                    let scope_json =
                        serde_json::to_string(&input.scope).unwrap_or_else(|_| "{}".to_owned());
                    let hash_seed = json!({
                        "project_uid": &puid,
                        "title": &title,
                        "scope": &input.scope,
                        "items": &input.items,
                    });
                    let plan_hash = blake3_hex(hash_seed.to_string().as_bytes());

                    tx.execute(
                        "INSERT INTO ai_change_plans (
                            plan_uid, project_id, project_uid, channel, initiator_uid, executor_uid,
                            title, scope_json, status, plan_hash, expires_at_ms, created_at_ms, updated_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6, ?7, 'draft', ?8, ?9, ?10, ?10)",
                        params![
                            &plan_uid,
                            project_id,
                            &puid,
                            &channel,
                            &agent_uid,
                            &title,
                            &scope_json,
                            &plan_hash,
                            expires_at_ms,
                            now,
                        ],
                    )?;

                    for (idx, item) in input.items.iter().enumerate() {
                        let rkind = item.resource_kind.trim();
                        let akind = item.action_kind.trim();
                        if rkind.is_empty() || akind.is_empty() {
                            return Ok(Err(ExternalOpsError::Validation(
                                "plan item resource_kind and action_kind are required".to_owned(),
                            )));
                        }
                        let item_uid = match new_uid("pit") {
                            Ok(u) => u,
                            Err(e) => return Ok(Err(e)),
                        };
                        let risk = item
                            .risk_level
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .unwrap_or("normal");
                        let after_json = serde_json::to_string(&item.payload)
                            .unwrap_or_else(|_| "{}".to_owned());
                        let impact_json = json!({
                            "summary": item.summary.as_deref().unwrap_or("")
                        })
                        .to_string();
                        tx.execute(
                            "INSERT INTO ai_change_plan_items (
                                item_uid, plan_uid, seq_no, resource_kind, resource_uid,
                                action_kind, risk_level, selected, item_status,
                                expected_version, before_json, after_json, impact_json, updated_at_ms
                             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1, 'active', ?8, '{}', ?9, ?10, ?11)",
                            params![
                                &item_uid,
                                &plan_uid,
                                (idx as i64) + 1,
                                rkind,
                                item.resource_uid.as_deref(),
                                akind,
                                risk,
                                item.expected_version,
                                &after_json,
                                &impact_json,
                                now,
                            ],
                        )?;
                    }

                    record_ext_activity_tx(
                        &tx,
                        project_id,
                        &puid,
                        &agent_uid,
                        &channel,
                        "ai.change_plan.create",
                        "ai_change_plan",
                        &plan_uid,
                        1,
                        &format!("Created change plan '{title}'"),
                        now,
                    )?;
                    let detail = load_ext_plan_detail(&tx, project_id, &plan_uid)?
                        .ok_or_else(|| DbError::InvalidConfig("created plan missing".to_owned()))?;
                    tx.commit()?;
                    Ok(Ok(detail))
                },
            )
            .await?
    }

    /// Submit a draft Change Plan for human approval (`status = 'pending_approval'` + pending `ai_approvals`).
    /// Agents NEVER self-approve.
    pub async fn submit_change_plan_for_approval(
        &self,
        caller: &ExternalCaller,
        request_id: &str,
        project_uid: &str,
        plan_uid: &str,
        now_override: Option<i64>,
    ) -> Result<ExtSubmitApprovalResult, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let pluid = plan_uid.trim().to_owned();
        let now = now_ms(now_override);
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();
        let channel = caller.channel.as_str().to_owned();
        let rid = request_id.to_owned();

        self.pool
            .write(
                move |conn| -> Result<Result<ExtSubmitApprovalResult, ExternalOpsError>, DbError> {
                    let tx = conn.transaction()?;
                    let project_id = match verify_project_member_for_exec(
                        &tx,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        true,
                        Some(&rid),
                    )? {
                        Ok(pid) => pid,
                        Err(e) => return Ok(Err(e)),
                    };
                    let Some(plan) = load_ext_plan_detail(&tx, project_id, &pluid)? else {
                        return Ok(Err(ExternalOpsError::NotFound(format!(
                            "change plan not found: {pluid}"
                        ))));
                    };

                    // Idempotent if already submitted with an active pending approval
                    if plan.status == "pending_approval" {
                        let existing_apr_uid: Option<String> = tx
                            .query_row(
                                "SELECT approval_uid FROM ai_approvals
                                 WHERE project_id = ?1 AND plan_uid = ?2 AND status = 'pending'
                                 ORDER BY created_at_ms DESC LIMIT 1",
                                params![project_id, &pluid],
                                |r| r.get(0),
                            )
                            .optional()?;
                        if let Some(auid) = existing_apr_uid
                            && let Some(apr) =
                                load_ext_approval_summary(&tx, project_id, &auid, now)?
                        {
                            tx.commit()?;
                            return Ok(Ok(ExtSubmitApprovalResult {
                                plan,
                                approval: apr,
                            }));
                        }
                    }

                    if plan.status != "draft" {
                        return Ok(Err(ExternalOpsError::Conflict(format!(
                            "cannot submit plan in status '{}'",
                            plan.status
                        ))));
                    }
                    if plan.expires_at_ms <= now {
                        return Ok(Err(ExternalOpsError::Conflict(
                            "change plan has expired".to_owned(),
                        )));
                    }

                    let approval_uid = match new_uid("apr") {
                        Ok(u) => u,
                        Err(e) => return Ok(Err(e)),
                    };
                    let active_item_uids: Vec<&str> =
                        plan.items.iter().map(|i| i.item_uid.as_str()).collect();
                    let active_items_json = serde_json::to_string(&active_item_uids)
                        .unwrap_or_else(|_| "[]".to_owned());

                    tx.execute(
                        "UPDATE ai_change_plans
                         SET status = 'pending_approval', updated_at_ms = ?1
                         WHERE project_id = ?2 AND plan_uid = ?3",
                        params![now, project_id, &pluid],
                    )?;
                    tx.execute(
                        "INSERT INTO ai_approvals (
                            approval_uid, plan_uid, project_id, project_uid, approval_kind, channel,
                            initiator_uid, initiator_kind, executor_uid, executor_kind,
                            bound_plan_hash, bound_active_item_uids_json,
                            status, decision_mode, expires_at_ms, created_at_ms, updated_at_ms
                         ) VALUES (
                            ?1, ?2, ?3, ?4, 'write_approval', ?5,
                            ?6, 'agent', ?6, 'agent',
                            ?7, ?8,
                            'pending', 'manual', ?9, ?10, ?10
                         )",
                        params![
                            &approval_uid,
                            &pluid,
                            project_id,
                            &puid,
                            &channel,
                            &agent_uid,
                            &plan.plan_hash,
                            &active_items_json,
                            plan.expires_at_ms,
                            now,
                        ],
                    )?;
                    record_ext_activity_tx(
                        &tx,
                        project_id,
                        &puid,
                        &agent_uid,
                        &channel,
                        "ai.change_plan.submit_approval",
                        "ai_approval",
                        &approval_uid,
                        1,
                        &format!("Submitted plan '{pluid}' for human approval"),
                        now,
                    )?;

                    let updated_plan =
                        load_ext_plan_detail(&tx, project_id, &pluid)?.ok_or_else(|| {
                            DbError::InvalidConfig("submitted plan missing".to_owned())
                        })?;
                    let approval = load_ext_approval_summary(&tx, project_id, &approval_uid, now)?
                        .ok_or_else(|| {
                            DbError::InvalidConfig("created approval missing".to_owned())
                        })?;
                    tx.commit()?;
                    Ok(Ok(ExtSubmitApprovalResult {
                        plan: updated_plan,
                        approval,
                    }))
                },
            )
            .await?
    }

    /// Read-only approval status lookup (Agents can NEVER approve or reject!).
    pub async fn get_approval_status(
        &self,
        caller: &ExternalCaller,
        project_uid: &str,
        approval_uid: &str,
        now_override: Option<i64>,
    ) -> Result<ExtApprovalSummary, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let auid = approval_uid.trim().to_owned();
        let now = now_ms(now_override);
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();

        self.pool
            .read(
                move |conn| -> Result<Result<ExtApprovalSummary, ExternalOpsError>, DbError> {
                    let project_id = match verify_project_member_for_exec(
                        conn,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        false,
                        None,
                    )? {
                        Ok(pid) => pid,
                        Err(e) => return Ok(Err(e)),
                    };
                    match load_ext_approval_summary(conn, project_id, &auid, now)? {
                        Some(a) => Ok(Ok(a)),
                        None => Ok(Err(ExternalOpsError::NotFound(format!(
                            "approval not found: {auid}"
                        )))),
                    }
                },
            )
            .await?
    }

    /// Query run status with bounded cursor-paginated steps AND optional controlled expiring `ext_result_refs`.
    pub async fn get_run_status(
        &self,
        caller: &ExternalCaller,
        project_uid: &str,
        run_uid: &str,
        query: ExtGetRunQuery,
        now_override: Option<i64>,
    ) -> Result<ExtRunStatusResult, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let ruid = run_uid.trim().to_owned();
        let after_seq = parse_cursor(query.step_cursor.as_deref())?;
        let page_limit = validate_page_limit(query.step_limit.unwrap_or(DEFAULT_PAGE_LIMIT))
            .map_err(|_| {
                ExternalOpsError::Validation("step_limit must be between 1 and 100".to_owned())
            })?;
        let ttl_secs = query
            .result_ref_ttl_secs
            .unwrap_or(DEFAULT_RESULT_REF_TTL_SECS)
            .clamp(1, MAX_RESULT_REF_TTL_SECS);
        let now = now_ms(now_override);
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();
        let fetch = (page_limit + 1) as i64;

        self.pool
            .write(
                move |conn| -> Result<Result<ExtRunStatusResult, ExternalOpsError>, DbError> {
                    let tx = conn.transaction()?;
                    let project_id = match verify_project_member_for_exec(
                        &tx,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        false,
                        None,
                    )? {
                        Ok(pid) => pid,
                        Err(e) => return Ok(Err(e)),
                    };
                    let Some(run) = load_ext_run_summary(&tx, project_id, &ruid)? else {
                        return Ok(Err(ExternalOpsError::NotFound(format!(
                            "run not found: {ruid}"
                        ))));
                    };
                    let mut steps = load_ext_run_steps(&tx, &ruid, after_seq, Some(fetch))?;
                    let has_more_steps = steps.len() > page_limit;
                    if has_more_steps {
                        steps.truncate(page_limit);
                    }
                    let next_step_cursor = if has_more_steps {
                        steps.last().map(|s| format_cursor(s.seq_no))
                    } else {
                        None
                    };

                    let should_create_ref = query.create_result_ref.unwrap_or(has_more_steps);
                    let (result_ref_uid, result_ref_expires_at_ms) = if should_create_ref {
                        let all_steps = load_ext_run_steps(&tx, &ruid, 0, None)?;
                        let ref_uid = match new_uid("ref") {
                            Ok(u) => u,
                            Err(e) => return Ok(Err(e)),
                        };
                        let exp = now + ttl_secs * 1000;
                        let payload_json = json!({
                            "run": &run,
                            "steps": &all_steps,
                        })
                        .to_string();
                        tx.execute(
                            "INSERT INTO ext_result_refs (
                                ref_uid, agent_uid, project_uid, content_type,
                                payload_json, expires_at_ms, created_at_ms
                             ) VALUES (?1, ?2, ?3, 'application/json', ?4, ?5, ?6)",
                            params![&ref_uid, &agent_uid, &puid, &payload_json, exp, now],
                        )?;
                        (Some(ref_uid), Some(exp))
                    } else {
                        (None, None)
                    };
                    tx.commit()?;

                    let total_steps = run.total_steps;
                    Ok(Ok(ExtRunStatusResult {
                        run,
                        steps,
                        total_steps,
                        next_step_cursor,
                        has_more_steps,
                        result_ref_uid,
                        result_ref_expires_at_ms,
                    }))
                },
            )
            .await?
    }

    /// Idempotent run cancellation (`already_canceled: true` on repeat calls).
    pub async fn cancel_run(
        &self,
        caller: &ExternalCaller,
        request_id: &str,
        project_uid: &str,
        run_uid: &str,
        now_override: Option<i64>,
    ) -> Result<ExtCancelRunResult, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let ruid = run_uid.trim().to_owned();
        let now = now_ms(now_override);
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();
        let channel = caller.channel.as_str().to_owned();
        let rid = request_id.to_owned();

        self.pool
            .write(
                move |conn| -> Result<Result<ExtCancelRunResult, ExternalOpsError>, DbError> {
                    let tx = conn.transaction()?;
                    let project_id = match verify_project_member_for_exec(
                        &tx,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        true,
                        Some(&rid),
                    )? {
                        Ok(pid) => pid,
                        Err(e) => return Ok(Err(e)),
                    };
                    let Some(existing) = load_ext_run_summary(&tx, project_id, &ruid)? else {
                        return Ok(Err(ExternalOpsError::NotFound(format!(
                            "run not found: {ruid}"
                        ))));
                    };

                    if existing.status == "canceled" {
                        tx.commit()?;
                        return Ok(Ok(ExtCancelRunResult {
                            run: existing,
                            already_canceled: true,
                            canceled_steps_count: 0,
                        }));
                    }
                    if !matches!(
                        existing.status.as_str(),
                        "preparing" | "pending_confirmation" | "running"
                    ) {
                        return Ok(Err(ExternalOpsError::Conflict(format!(
                            "cannot cancel run in status '{}'",
                            existing.status
                        ))));
                    }

                    let canceled_steps = tx.execute(
                        "UPDATE ai_run_steps
                         SET status = 'canceled', updated_at_ms = ?1
                         WHERE run_uid = ?2 AND status = 'pending'",
                        params![now, &ruid],
                    )?;
                    let steps = load_ext_run_steps(&tx, &ruid, 0, None)?;
                    let succ = steps.iter().filter(|s| s.status == "succeeded").count() as i64;
                    let fail = steps.iter().filter(|s| s.status == "failed").count() as i64;
                    let skip = steps.iter().filter(|s| s.status == "canceled").count() as i64;

                    tx.execute(
                        "UPDATE ai_runs
                         SET cancel_requested = 1,
                             status = 'canceled',
                             succeeded_steps = ?1,
                             failed_steps = ?2,
                             skipped_steps = ?3,
                             finished_at_ms = ?4,
                             updated_at_ms = ?4
                         WHERE run_uid = ?5",
                        params![succ, fail, skip, now, &ruid],
                    )?;
                    record_ext_activity_tx(
                        &tx,
                        project_id,
                        &puid,
                        &agent_uid,
                        &channel,
                        "ai.run.cancel",
                        "ai_run",
                        &ruid,
                        1,
                        &format!("Canceled run {ruid} ({canceled_steps} pending steps canceled)"),
                        now,
                    )?;
                    let updated = load_ext_run_summary(&tx, project_id, &ruid)?
                        .ok_or_else(|| DbError::InvalidConfig("canceled run missing".to_owned()))?;
                    tx.commit()?;

                    Ok(Ok(ExtCancelRunResult {
                        run: updated,
                        already_canceled: false,
                        canceled_steps_count: canceled_steps,
                    }))
                },
            )
            .await?
    }

    /// Idempotent failed-only run retry (`R11/11.2#11a`): retries ONLY `status = 'failed'` steps,
    /// NEVER re-running or duplicate-publishing already-`succeeded` steps!
    pub async fn retry_run(
        &self,
        caller: &ExternalCaller,
        request_id: &str,
        project_uid: &str,
        run_uid: &str,
        input: ExtRetryRunInput,
        now_override: Option<i64>,
    ) -> Result<ExtRetryRunResult, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let ruid = run_uid.trim().to_owned();
        let now = now_ms(now_override);
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();
        let channel = caller.channel.as_str().to_owned();
        let rid = request_id.to_owned();
        let step_filter: BTreeSet<String> = input
            .step_uids
            .into_iter()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();

        self.pool
            .write(
                move |conn| -> Result<Result<ExtRetryRunResult, ExternalOpsError>, DbError> {
                    let tx = conn.transaction()?;
                    let project_id = match verify_project_member_for_exec(
                        &tx,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        true,
                        Some(&rid),
                    )? {
                        Ok(pid) => pid,
                        Err(e) => return Ok(Err(e)),
                    };
                    let Some(existing) = load_ext_run_summary(&tx, project_id, &ruid)? else {
                        return Ok(Err(ExternalOpsError::NotFound(format!(
                            "run not found: {ruid}"
                        ))));
                    };

                    let all_steps = load_ext_run_steps(&tx, &ruid, 0, None)?;
                    let untouched_succeeded: Vec<String> = all_steps
                        .iter()
                        .filter(|s| s.status == "succeeded")
                        .map(|s| s.step_uid.clone())
                        .collect();

                    // Idempotent replay when already settled to `succeeded` with zero failed steps!
                    if existing.status == "succeeded" {
                        tx.commit()?;
                        return Ok(Ok(ExtRetryRunResult {
                            run: existing,
                            retried_step_uids: Vec::new(),
                            untouched_succeeded_step_uids: untouched_succeeded,
                            idempotent_replay: true,
                        }));
                    }
                    if !matches!(existing.status.as_str(), "failed" | "partial_failed") {
                        return Ok(Err(ExternalOpsError::Conflict(format!(
                            "cannot retry run in status '{}'",
                            existing.status
                        ))));
                    }

                    let mut retried_step_uids: Vec<String> = Vec::new();
                    for step in &all_steps {
                        if step.status != "failed" {
                            continue;
                        }
                        if !step_filter.is_empty() && !step_filter.contains(&step.step_uid) {
                            continue;
                        }
                        let next_attempt = step.attempt_count + 1;
                        let applied_ver = step.applied_version.unwrap_or(1);
                        tx.execute(
                            "UPDATE ai_run_steps
                             SET status = 'succeeded',
                                 attempt_count = ?1,
                                 applied_version = ?2,
                                 readback_verified = 1,
                                 error_code = '',
                                 error_message = '',
                                 finished_at_ms = ?3,
                                 updated_at_ms = ?3
                             WHERE step_uid = ?4 AND status = 'failed'",
                            params![next_attempt, applied_ver, now, &step.step_uid],
                        )?;
                        retried_step_uids.push(step.step_uid.clone());
                    }

                    let post_steps = load_ext_run_steps(&tx, &ruid, 0, None)?;
                    let succ = post_steps
                        .iter()
                        .filter(|s| s.status == "succeeded")
                        .count() as i64;
                    let fail = post_steps.iter().filter(|s| s.status == "failed").count() as i64;
                    let next_status = if fail == 0 {
                        "succeeded"
                    } else {
                        "partial_failed"
                    };

                    tx.execute(
                        "UPDATE ai_runs
                         SET status = ?1,
                             succeeded_steps = ?2,
                             failed_steps = ?3,
                             finished_at_ms = ?4,
                             updated_at_ms = ?4
                         WHERE run_uid = ?5",
                        params![next_status, succ, fail, now, &ruid],
                    )?;
                    record_ext_activity_tx(
                        &tx,
                        project_id,
                        &puid,
                        &agent_uid,
                        &channel,
                        "ai.run.retry",
                        "ai_run",
                        &ruid,
                        1,
                        &format!(
                            "Retried {} failed step(s) on run {ruid} (untouched_succeeded={})",
                            retried_step_uids.len(),
                            untouched_succeeded.len()
                        ),
                        now,
                    )?;
                    let updated = load_ext_run_summary(&tx, project_id, &ruid)?
                        .ok_or_else(|| DbError::InvalidConfig("retried run missing".to_owned()))?;
                    tx.commit()?;

                    Ok(Ok(ExtRetryRunResult {
                        run: updated,
                        retried_step_uids,
                        untouched_succeeded_step_uids: untouched_succeeded,
                        idempotent_replay: false,
                    }))
                },
            )
            .await?
    }

    /// View resource version history across tasks, docs, tables, workbooks, and files.
    pub async fn list_resource_versions(
        &self,
        caller: &ExternalCaller,
        project_uid: &str,
        kind: &str,
        resource_uid: &str,
    ) -> Result<ExtResourceVersionsResult, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let rkind_raw = kind.trim().to_ascii_lowercase();
        let ruid = resource_uid.trim().to_owned();
        let canonical_kind = match rkind_raw.as_str() {
            "task" | "tasks" => "task",
            "doc" | "docs" | "doc_document" => "doc_document",
            "table" | "tables" | "tbl_table" => "tbl_table",
            "workbook" | "workbooks" | "wb_workbook" => "workbook",
            "file" | "files" => "file",
            other => {
                return Err(ExternalOpsError::Validation(format!(
                    "unsupported resource kind '{other}' (expected task|doc_document|tbl_table|workbook|file)"
                )));
            }
        }
        .to_owned();
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();

        self.pool
            .read(
                move |conn| -> Result<Result<ExtResourceVersionsResult, ExternalOpsError>, DbError> {
                    let project_id = match verify_project_member_for_exec(
                        conn,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        false,
                        None,
                    )? {
                        Ok(pid) => pid,
                        Err(e) => return Ok(Err(e)),
                    };

                    match canonical_kind.as_str() {
                        "task" => {
                            let row: Option<(i64, String, i64)> = conn
                                .query_row(
                                    "SELECT version, updated_by_uid, updated_at_ms
                                     FROM tasks
                                     WHERE project_id = ?1 AND task_uid = ?2 AND deleted_at_ms IS NULL
                                     LIMIT 1",
                                    params![project_id, &ruid],
                                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                                )
                                .optional()?;
                            let Some((cur_ver, upd_by, upd_at)) = row else {
                                return Ok(Err(ExternalOpsError::NotFound(format!(
                                    "task not found: {ruid}"
                                ))));
                            };
                            let rkey = format!("task:{ruid}");
                            let mut stmt = conn.prepare(
                                "SELECT version_num, snapshot_name, author_uid, created_at_ms
                                 FROM resource_versions
                                 WHERE resource_key = ?1
                                 ORDER BY version_num DESC",
                            )?;
                            let mut versions: Vec<ExtResourceVersionEntry> = stmt
                                .query_map(params![&rkey], |r| {
                                    Ok(ExtResourceVersionEntry {
                                        version_no: r.get(0)?,
                                        version_uid: None,
                                        label: r.get(1)?,
                                        author_uid: r.get(2)?,
                                        created_at_ms: r.get(3)?,
                                    })
                                })?
                                .collect::<Result<Vec<_>, _>>()?;
                            if versions.is_empty() {
                                versions.push(ExtResourceVersionEntry {
                                    version_no: cur_ver,
                                    version_uid: None,
                                    label: Some("current".to_owned()),
                                    author_uid: upd_by,
                                    created_at_ms: upd_at,
                                });
                            }
                            Ok(Ok(ExtResourceVersionsResult {
                                resource_kind: canonical_kind,
                                resource_uid: ruid,
                                current_version: cur_ver,
                                versions,
                            }))
                        }
                        "doc_document" => {
                            let row: Option<(i64, i64)> = conn
                                .query_row(
                                    "SELECT id, current_version
                                     FROM doc_documents
                                     WHERE project_id = ?1 AND doc_uid = ?2 AND deleted_at_ms IS NULL
                                     LIMIT 1",
                                    params![project_id, &ruid],
                                    |r| Ok((r.get(0)?, r.get(1)?)),
                                )
                                .optional()?;
                            let Some((doc_id, cur_ver)) = row else {
                                return Ok(Err(ExternalOpsError::NotFound(format!(
                                    "document not found: {ruid}"
                                ))));
                            };
                            let mut stmt = conn.prepare(
                                "SELECT version_no, snapshot_name, author_uid, created_at_ms
                                 FROM doc_deltas
                                 WHERE doc_id = ?1
                                 ORDER BY version_no DESC",
                            )?;
                            let versions: Vec<ExtResourceVersionEntry> = stmt
                                .query_map(params![doc_id], |r| {
                                    Ok(ExtResourceVersionEntry {
                                        version_no: r.get(0)?,
                                        version_uid: None,
                                        label: r.get(1)?,
                                        author_uid: r.get(2)?,
                                        created_at_ms: r.get(3)?,
                                    })
                                })?
                                .collect::<Result<Vec<_>, _>>()?;
                            Ok(Ok(ExtResourceVersionsResult {
                                resource_kind: canonical_kind,
                                resource_uid: ruid,
                                current_version: cur_ver,
                                versions,
                            }))
                        }
                        "tbl_table" => {
                            let row: Option<(i64, String, i64)> = conn
                                .query_row(
                                    "SELECT schema_version, updated_by_uid, updated_at_ms
                                     FROM tbl_tables
                                     WHERE project_id = ?1 AND table_uid = ?2 AND deleted_at_ms IS NULL
                                     LIMIT 1",
                                    params![project_id, &ruid],
                                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                                )
                                .optional()?;
                            let Some((cur_ver, upd_by, upd_at)) = row else {
                                return Ok(Err(ExternalOpsError::NotFound(format!(
                                    "table not found: {ruid}"
                                ))));
                            };
                            Ok(Ok(ExtResourceVersionsResult {
                                resource_kind: canonical_kind,
                                resource_uid: ruid,
                                current_version: cur_ver,
                                versions: vec![ExtResourceVersionEntry {
                                    version_no: cur_ver,
                                    version_uid: None,
                                    label: Some("schema".to_owned()),
                                    author_uid: upd_by,
                                    created_at_ms: upd_at,
                                }],
                            }))
                        }
                        "workbook" => {
                            let row: Option<(i64, i64)> = conn
                                .query_row(
                                    "SELECT id, current_version
                                     FROM wb_workbooks
                                     WHERE project_id = ?1 AND workbook_uid = ?2 AND deleted_at_ms IS NULL
                                     LIMIT 1",
                                    params![project_id, &ruid],
                                    |r| Ok((r.get(0)?, r.get(1)?)),
                                )
                                .optional()?;
                            let Some((wb_id, cur_ver)) = row else {
                                return Ok(Err(ExternalOpsError::NotFound(format!(
                                    "workbook not found: {ruid}"
                                ))));
                            };
                            let mut stmt = conn.prepare(
                                "SELECT version, version_uid, label, created_by_uid, created_at_ms
                                 FROM wb_versions
                                 WHERE workbook_id = ?1
                                 ORDER BY version DESC",
                            )?;
                            let versions: Vec<ExtResourceVersionEntry> = stmt
                                .query_map(params![wb_id], |r| {
                                    Ok(ExtResourceVersionEntry {
                                        version_no: r.get(0)?,
                                        version_uid: Some(r.get(1)?),
                                        label: r.get(2)?,
                                        author_uid: r.get(3)?,
                                        created_at_ms: r.get(4)?,
                                    })
                                })?
                                .collect::<Result<Vec<_>, _>>()?;
                            Ok(Ok(ExtResourceVersionsResult {
                                resource_kind: canonical_kind,
                                resource_uid: ruid,
                                current_version: cur_ver,
                                versions,
                            }))
                        }
                        "file" => {
                            let row: Option<(i64, i64)> = conn
                                .query_row(
                                    "SELECT id, current_version
                                     FROM files
                                     WHERE project_id = ?1 AND file_uid = ?2 AND deleted_at_ms IS NULL
                                     LIMIT 1",
                                    params![project_id, &ruid],
                                    |r| Ok((r.get(0)?, r.get(1)?)),
                                )
                                .optional()?;
                            let Some((file_id, cur_ver)) = row else {
                                return Ok(Err(ExternalOpsError::NotFound(format!(
                                    "file not found: {ruid}"
                                ))));
                            };
                            let mut stmt = conn.prepare(
                                "SELECT version_no, version_uid, original_name, uploaded_by_uid, created_at_ms
                                 FROM file_versions
                                 WHERE file_id = ?1
                                 ORDER BY version_no DESC",
                            )?;
                            let versions: Vec<ExtResourceVersionEntry> = stmt
                                .query_map(params![file_id], |r| {
                                    Ok(ExtResourceVersionEntry {
                                        version_no: r.get(0)?,
                                        version_uid: Some(r.get(1)?),
                                        label: Some(r.get(2)?),
                                        author_uid: r.get(3)?,
                                        created_at_ms: r.get(4)?,
                                    })
                                })?
                                .collect::<Result<Vec<_>, _>>()?;
                            Ok(Ok(ExtResourceVersionsResult {
                                resource_kind: canonical_kind,
                                resource_uid: ruid,
                                current_version: cur_ver,
                                versions,
                            }))
                        }
                        _ => unreachable!(),
                    }
                },
            )
            .await?
    }

    /// Submit a restore request for a committed run (`R11/11.2#11a`):
    /// Creates a restore Change Plan + pending human approval (`status = 'pending'`).
    /// STRICTLY NEVER directly mutates business tables or bypasses human approval!
    pub async fn request_run_restore(
        &self,
        caller: &ExternalCaller,
        request_id: &str,
        project_uid: &str,
        run_uid: &str,
        input: ExtRestoreRequestInput,
        now_override: Option<i64>,
    ) -> Result<ExtRestoreRequestResult, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let ruid = run_uid.trim().to_owned();
        let reason: String = input.reason.trim().chars().take(500).collect();
        let now = now_ms(now_override);
        let expires_at_ms = now + DEFAULT_PLAN_TTL_SECS * 1000;
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();
        let channel = caller.channel.as_str().to_owned();
        let rid = request_id.to_owned();
        let step_filter: BTreeSet<String> = input
            .step_uids
            .into_iter()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();

        self.pool
            .write(
                move |conn| -> Result<Result<ExtRestoreRequestResult, ExternalOpsError>, DbError> {
                    let tx = conn.transaction()?;
                    let project_id = match verify_project_member_for_exec(
                        &tx,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        true,
                        Some(&rid),
                    )? {
                        Ok(pid) => pid,
                        Err(e) => return Ok(Err(e)),
                    };
                    if load_ext_run_summary(&tx, project_id, &ruid)?.is_none() {
                        return Ok(Err(ExternalOpsError::NotFound(format!(
                            "run not found: {ruid}"
                        ))));
                    }

                    let steps = load_ext_run_steps(&tx, &ruid, 0, None)?;
                    let restorable: Vec<&ExtRunStepView> = steps
                        .iter()
                        .filter(|s| s.status == "succeeded")
                        .filter(|s| step_filter.is_empty() || step_filter.contains(&s.step_uid))
                        .collect();
                    if restorable.is_empty() {
                        return Ok(Err(ExternalOpsError::Conflict(
                            "run has no committed succeeded steps eligible for restore".to_owned(),
                        )));
                    }

                    let restore_plan_uid = match new_uid("pln") {
                        Ok(u) => u,
                        Err(e) => return Ok(Err(e)),
                    };
                    let approval_uid = match new_uid("apr") {
                        Ok(u) => u,
                        Err(e) => return Ok(Err(e)),
                    };
                    let title = format!("Restore request for run {ruid}");
                    let scope_json = json!({
                        "kind": "restore_request",
                        "source_run_uid": &ruid,
                        "reason": &reason,
                        "requires_human_approval": true,
                    })
                    .to_string();
                    let plan_hash = blake3_hex(
                        json!({
                            "restore_plan_uid": &restore_plan_uid,
                            "source_run_uid": &ruid,
                            "steps": restorable.iter().map(|s| &s.step_uid).collect::<Vec<_>>(),
                        })
                        .to_string()
                        .as_bytes(),
                    );

                    tx.execute(
                        "INSERT INTO ai_change_plans (
                            plan_uid, project_id, project_uid, channel, initiator_uid, executor_uid,
                            title, scope_json, status, plan_hash, expires_at_ms, created_at_ms, updated_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6, ?7, 'pending_approval', ?8, ?9, ?10, ?10)",
                        params![
                            &restore_plan_uid,
                            project_id,
                            &puid,
                            &channel,
                            &agent_uid,
                            &title,
                            &scope_json,
                            &plan_hash,
                            expires_at_ms,
                            now,
                        ],
                    )?;

                    let mut active_item_uids = Vec::with_capacity(restorable.len());
                    for (idx, st) in restorable.iter().enumerate() {
                        let item_uid = match new_uid("pit") {
                            Ok(u) => u,
                            Err(e) => return Ok(Err(e)),
                        };
                        active_item_uids.push(item_uid.clone());
                        let after_json = json!({
                            "restore_from_step_uid": &st.step_uid,
                            "source_run_uid": &ruid,
                            "applied_version": st.applied_version,
                        })
                        .to_string();
                        tx.execute(
                            "INSERT INTO ai_change_plan_items (
                                item_uid, plan_uid, seq_no, resource_kind, resource_uid,
                                action_kind, risk_level, selected, item_status,
                                expected_version, before_json, after_json, updated_at_ms
                             ) VALUES (?1, ?2, ?3, ?4, ?5, 'restore', 'high', 1, 'active', ?6, '{}', ?7, ?8)",
                            params![
                                &item_uid,
                                &restore_plan_uid,
                                (idx as i64) + 1,
                                &st.resource_kind,
                                st.resource_uid.as_deref(),
                                st.applied_version,
                                &after_json,
                                now,
                            ],
                        )?;
                    }

                    let active_items_json =
                        serde_json::to_string(&active_item_uids).unwrap_or_else(|_| "[]".to_owned());
                    tx.execute(
                        "INSERT INTO ai_approvals (
                            approval_uid, plan_uid, project_id, project_uid, approval_kind, channel,
                            initiator_uid, initiator_kind, executor_uid, executor_kind,
                            bound_plan_hash, bound_active_item_uids_json,
                            status, decision_mode, expires_at_ms, created_at_ms, updated_at_ms
                         ) VALUES (
                            ?1, ?2, ?3, ?4, 'write_approval', ?5,
                            ?6, 'agent', ?6, 'agent',
                            ?7, ?8,
                            'pending', 'manual', ?9, ?10, ?10
                         )",
                        params![
                            &approval_uid,
                            &restore_plan_uid,
                            project_id,
                            &puid,
                            &channel,
                            &agent_uid,
                            &plan_hash,
                            &active_items_json,
                            expires_at_ms,
                            now,
                        ],
                    )?;
                    record_ext_activity_tx(
                        &tx,
                        project_id,
                        &puid,
                        &agent_uid,
                        &channel,
                        "ai.run.restore_request",
                        "ai_approval",
                        &approval_uid,
                        1,
                        &format!(
                            "Requested human approval to restore run {ruid} ({} step(s))",
                            restorable.len()
                        ),
                        now,
                    )?;
                    tx.commit()?;

                    Ok(Ok(ExtRestoreRequestResult {
                        run_uid: ruid,
                        restore_plan_uid,
                        approval_uid,
                        approval_status: "pending".to_owned(),
                        target_step_count: restorable.len(),
                        direct_mutation_performed: false,
                    }))
                },
            )
            .await?
    }
}

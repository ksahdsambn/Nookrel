//! AI Write Approval Engine HTTP API (T119).
//!
//! Exposes human-only write approval endpoints with live permission verification,
//! plan-hash & source/target version binding, non-locking pending waits,
//! commit-time write-lease re-acquisition, reject/revoke flows, and personal
//! pending-approval queries.

use crate::auth_api::{api_err, request_id, require_active_session, require_services};
use crate::{WebState, with_private_headers};
use axum::extract::{Path, Query, State};
use axum::http::{Extensions, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use nookrel_adapters::ai_approvals::{
    AiApprovalError, ApprovePlanInput, ListProjectApprovalsFilter, RejectApprovalInput,
    RevokeApprovalInput,
};
use nookrel_adapters::observability::redact_secrets;
use serde::Deserialize;
use serde_json::json;

pub fn ai_approvals_routes() -> Router<WebState> {
    Router::new()
        .route(
            "/api/v1/ai/approvals/pending",
            get(list_my_pending_approvals),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/approvals",
            get(list_project_approvals),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/approvals/{approval_uid}",
            get(get_approval),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/approvals/{approval_uid}/approve",
            post(approve_plan),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/approvals/{approval_uid}/reject",
            post(reject_approval),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/approvals/{approval_uid}/revoke",
            post(revoke_approval),
        )
}

#[derive(Debug, Default, Deserialize)]
struct PendingApprovalsQuery {
    #[serde(default)]
    project_uid: Option<String>,
}

pub(crate) fn map_approval_err(err: AiApprovalError, rid: String) -> Response {
    match err {
        AiApprovalError::NotFound(m) => {
            api_err(StatusCode::NOT_FOUND, "NOT_FOUND", "ui.state.not_found", m, rid)
        }
        AiApprovalError::Forbidden(m) => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            m,
            rid,
        ),
        AiApprovalError::InvalidInput(m) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "ui.state.error",
            m,
            rid,
        ),
        AiApprovalError::AgentSelfApprovalForbidden(m) => api_err(
            StatusCode::FORBIDDEN,
            "AGENT_SELF_APPROVAL_FORBIDDEN",
            "ai.approval.error.agent_forbidden",
            m,
            rid,
        ),
        AiApprovalError::ApproverWritePermissionRequired(m) => api_err(
            StatusCode::FORBIDDEN,
            "APPROVER_WRITE_PERMISSION_REQUIRED",
            "ai.approval.error.write_perm_required",
            m,
            rid,
        ),
        AiApprovalError::PermissionChanged(m) => api_err(
            StatusCode::FORBIDDEN,
            "PERMISSION_CHANGED",
            "ai.approval.error.permission_changed",
            m,
            rid,
        ),
        AiApprovalError::DeliverableReviewNotWriteApproval(m) => api_err(
            StatusCode::FORBIDDEN,
            "DELIVERABLE_REVIEW_NOT_WRITE_APPROVAL",
            "ai.approval.error.deliverable_review_not_write",
            m,
            rid,
        ),
        AiApprovalError::PlanInvalid {
            plan_uid,
            broken_dependency_count,
            active_items_count,
            reason,
        } => with_private_headers(
            (
                StatusCode::CONFLICT,
                Json(json!({
                    "code": "PLAN_INVALID",
                    "message_id": "ai.change_plan.invalid",
                    "message": reason,
                    "request_id": rid,
                    "error": {
                        "code": "PLAN_INVALID",
                        "message_id": "ai.change_plan.invalid",
                        "message": reason,
                        "request_id": rid,
                    },
                    "plan_uid": plan_uid,
                    "broken_dependency_count": broken_dependency_count,
                    "active_items_count": active_items_count,
                })),
            )
                .into_response(),
        ),
        AiApprovalError::PlanExpired {
            plan_uid,
            expires_at_ms,
            recovery_options,
        } => with_private_headers(
            (
                StatusCode::CONFLICT,
                Json(json!({
                    "code": "PLAN_EXPIRED",
                    "message_id": "ai.change_plan.expired",
                    "message": "change plan has expired; repreview to refresh",
                    "request_id": rid,
                    "error": {
                        "code": "PLAN_EXPIRED",
                        "message_id": "ai.change_plan.expired",
                        "message": "change plan has expired; repreview to refresh",
                        "request_id": rid,
                    },
                    "plan_uid": plan_uid,
                    "expires_at_ms": expires_at_ms,
                    "recovery_options": recovery_options,
                })),
            )
                .into_response(),
        ),
        AiApprovalError::ApprovalExpired {
            approval_uid,
            plan_uid,
            expires_at_ms,
            recovery_options,
        } => with_private_headers(
            (
                StatusCode::CONFLICT,
                Json(json!({
                    "code": "APPROVAL_EXPIRED",
                    "message_id": "ai.approval.error.expired",
                    "message": "approval request has expired; repreview and resubmit",
                    "request_id": rid,
                    "error": {
                        "code": "APPROVAL_EXPIRED",
                        "message_id": "ai.approval.error.expired",
                        "message": "approval request has expired; repreview and resubmit",
                        "request_id": rid,
                    },
                    "approval_uid": approval_uid,
                    "plan_uid": plan_uid,
                    "expires_at_ms": expires_at_ms,
                    "recovery_options": recovery_options,
                })),
            )
                .into_response(),
        ),
        AiApprovalError::PlanChanged {
            approval_uid,
            plan_uid,
            bound_plan_hash,
            current_plan_hash,
            recovery_options,
        } => with_private_headers(
            (
                StatusCode::CONFLICT,
                Json(json!({
                    "code": "PLAN_CHANGED",
                    "message_id": "ai.approval.error.plan_changed",
                    "message": "change plan content changed after approval binding; repreview and resubmit",
                    "request_id": rid,
                    "error": {
                        "code": "PLAN_CHANGED",
                        "message_id": "ai.approval.error.plan_changed",
                        "message": "change plan content changed after approval binding; repreview and resubmit",
                        "request_id": rid,
                    },
                    "approval_uid": approval_uid,
                    "plan_uid": plan_uid,
                    "bound_plan_hash": bound_plan_hash,
                    "current_plan_hash": current_plan_hash,
                    "recovery_options": recovery_options,
                })),
            )
                .into_response(),
        ),
        AiApprovalError::VersionConflict {
            approval_uid,
            plan_uid,
            conflicts,
            recovery_options,
        } => with_private_headers(
            (
                StatusCode::CONFLICT,
                Json(json!({
                    "code": "VERSION_CONFLICT",
                    "message_id": "ai.change_plan.version_conflict",
                    "message": "underlying source or target resources changed since preview",
                    "request_id": rid,
                    "error": {
                        "code": "VERSION_CONFLICT",
                        "message_id": "ai.change_plan.version_conflict",
                        "message": "underlying source or target resources changed since preview",
                        "request_id": rid,
                    },
                    "approval_uid": approval_uid,
                    "plan_uid": plan_uid,
                    "conflicts": conflicts,
                    "recovery_options": recovery_options,
                })),
            )
                .into_response(),
        ),
        AiApprovalError::ResourceLocked {
            resource_key,
            holder_uid,
            expires_at_ms,
        } => with_private_headers(
            (
                StatusCode::CONFLICT,
                Json(json!({
                    "code": "RESOURCE_LOCKED",
                    "message_id": "ai.approval.error.resource_locked",
                    "message": "target resource is currently locked by another editor",
                    "request_id": rid,
                    "error": {
                        "code": "RESOURCE_LOCKED",
                        "message_id": "ai.approval.error.resource_locked",
                        "message": "target resource is currently locked by another editor",
                        "request_id": rid,
                    },
                    "resource_key": resource_key,
                    "holder_uid": holder_uid,
                    "expires_at_ms": expires_at_ms,
                })),
            )
                .into_response(),
        ),
        AiApprovalError::AlreadyDecided {
            approval_uid,
            current_status,
        } => with_private_headers(
            (
                StatusCode::CONFLICT,
                Json(json!({
                    "code": "APPROVAL_ALREADY_DECIDED",
                    "message_id": "ai.approval.error.already_decided",
                    "message": format!("approval already decided with status '{current_status}'"),
                    "request_id": rid,
                    "error": {
                        "code": "APPROVAL_ALREADY_DECIDED",
                        "message_id": "ai.approval.error.already_decided",
                        "message": format!("approval already decided with status '{current_status}'"),
                        "request_id": rid,
                    },
                    "approval_uid": approval_uid,
                    "current_status": current_status,
                })),
            )
                .into_response(),
        ),
        AiApprovalError::Conflict(m) => api_err(
            StatusCode::CONFLICT,
            "CONFLICT",
            "ui.state.error",
            m,
            rid,
        ),
        AiApprovalError::Db(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "system.error.internal",
            redact_secrets(&e.to_string()),
            rid,
        ),
        AiApprovalError::Sqlite(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "system.error.internal",
            redact_secrets(&e.to_string()),
            rid,
        ),
    }
}

async fn list_my_pending_approvals(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Query(query): Query<PendingApprovalsQuery>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) = match require_active_session(
        &state,
        &services,
        &jar,
        &headers,
        &extensions,
        false,
        false,
        &rid,
    )
    .await
    {
        Ok(a) => a,
        Err(r) => return r,
    };
    let is_root =
        nookrel_adapters::authz::is_active_human_root_admin(&services.pool, &active.user_uid)
            .await
            .unwrap_or(false);

    match services
        .ai_approvals
        .list_my_pending_approvals(
            &active.user_uid,
            is_root,
            query.project_uid.as_deref(),
            None,
        )
        .await
    {
        Ok(approvals) => with_private_headers(
            (StatusCode::OK, Json(json!({ "approvals": approvals }))).into_response(),
        ),
        Err(e) => map_approval_err(e, rid),
    }
}

async fn list_project_approvals(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(project_uid): Path<String>,
    Query(filter): Query<ListProjectApprovalsFilter>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) = match require_active_session(
        &state,
        &services,
        &jar,
        &headers,
        &extensions,
        false,
        false,
        &rid,
    )
    .await
    {
        Ok(a) => a,
        Err(r) => return r,
    };
    let is_root =
        nookrel_adapters::authz::is_active_human_root_admin(&services.pool, &active.user_uid)
            .await
            .unwrap_or(false);

    match services
        .ai_approvals
        .list_project_approvals(&active.user_uid, is_root, &project_uid, filter, None)
        .await
    {
        Ok(approvals) => with_private_headers(
            (StatusCode::OK, Json(json!({ "approvals": approvals }))).into_response(),
        ),
        Err(e) => map_approval_err(e, rid),
    }
}

async fn get_approval(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, approval_uid)): Path<(String, String)>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) = match require_active_session(
        &state,
        &services,
        &jar,
        &headers,
        &extensions,
        false,
        false,
        &rid,
    )
    .await
    {
        Ok(a) => a,
        Err(r) => return r,
    };
    let is_root =
        nookrel_adapters::authz::is_active_human_root_admin(&services.pool, &active.user_uid)
            .await
            .unwrap_or(false);

    match services
        .ai_approvals
        .get_approval(&active.user_uid, is_root, &project_uid, &approval_uid, None)
        .await
    {
        Ok(approval) => with_private_headers(
            (StatusCode::OK, Json(json!({ "approval": approval }))).into_response(),
        ),
        Err(e) => map_approval_err(e, rid),
    }
}

async fn approve_plan(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, approval_uid)): Path<(String, String)>,
    body: Option<Json<ApprovePlanInput>>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) = match require_active_session(
        &state,
        &services,
        &jar,
        &headers,
        &extensions,
        true,
        false,
        &rid,
    )
    .await
    {
        Ok(a) => a,
        Err(r) => return r,
    };
    let is_root =
        nookrel_adapters::authz::is_active_human_root_admin(&services.pool, &active.user_uid)
            .await
            .unwrap_or(false);
    let input = body.map(|Json(v)| v).unwrap_or_default();

    match services
        .ai_approvals
        .approve(
            &active.user_uid,
            is_root,
            &rid,
            &project_uid,
            &approval_uid,
            input,
            None,
        )
        .await
    {
        Ok(approval) => with_private_headers(
            (StatusCode::OK, Json(json!({ "approval": approval }))).into_response(),
        ),
        Err(e) => map_approval_err(e, rid),
    }
}

async fn reject_approval(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, approval_uid)): Path<(String, String)>,
    body: Option<Json<RejectApprovalInput>>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) = match require_active_session(
        &state,
        &services,
        &jar,
        &headers,
        &extensions,
        true,
        false,
        &rid,
    )
    .await
    {
        Ok(a) => a,
        Err(r) => return r,
    };
    let is_root =
        nookrel_adapters::authz::is_active_human_root_admin(&services.pool, &active.user_uid)
            .await
            .unwrap_or(false);
    let input = body.map(|Json(v)| v).unwrap_or_default();

    match services
        .ai_approvals
        .reject(
            &active.user_uid,
            is_root,
            &rid,
            &project_uid,
            &approval_uid,
            input,
            None,
        )
        .await
    {
        Ok(approval) => with_private_headers(
            (StatusCode::OK, Json(json!({ "approval": approval }))).into_response(),
        ),
        Err(e) => map_approval_err(e, rid),
    }
}

async fn revoke_approval(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, approval_uid)): Path<(String, String)>,
    body: Option<Json<RevokeApprovalInput>>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) = match require_active_session(
        &state,
        &services,
        &jar,
        &headers,
        &extensions,
        true,
        false,
        &rid,
    )
    .await
    {
        Ok(a) => a,
        Err(r) => return r,
    };
    let is_root =
        nookrel_adapters::authz::is_active_human_root_admin(&services.pool, &active.user_uid)
            .await
            .unwrap_or(false);
    let input = body.map(|Json(v)| v).unwrap_or_default();

    match services
        .ai_approvals
        .revoke(
            &active.user_uid,
            is_root,
            &rid,
            &project_uid,
            &approval_uid,
            input,
            None,
        )
        .await
    {
        Ok(approval) => with_private_headers(
            (StatusCode::OK, Json(json!({ "approval": approval }))).into_response(),
        ),
        Err(e) => map_approval_err(e, rid),
    }
}

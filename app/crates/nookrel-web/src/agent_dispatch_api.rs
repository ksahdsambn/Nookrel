//! Agent Task Dispatch, Preflight, Remind & Lease Reclaim HTTP API (T140, PRD §11.3).

use crate::auth_api::{api_err, now_ms, request_id, require_active_session, require_services};
use crate::{WebState, with_private_headers};
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{Extensions, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use nookrel_adapters::agent_dispatch::{
    AgentDispatchError, CreateDispatchInput, DispatchPreflightInput,
};
use nookrel_adapters::observability::redact_secrets;
use serde::Deserialize;
use serde_json::json;

pub fn agent_dispatch_routes() -> Router<WebState> {
    Router::new()
        .route(
            "/api/v1/projects/{project_uid}/agent-dispatches/preflight",
            post(preflight_dispatch),
        )
        .route(
            "/api/v1/projects/{project_uid}/agent-dispatches/reclaim-expired",
            post(reclaim_expired),
        )
        .route(
            "/api/v1/projects/{project_uid}/agent-dispatches",
            get(list_dispatches).post(create_dispatch),
        )
        .route(
            "/api/v1/projects/{project_uid}/agent-dispatches/{task_uid}",
            get(get_dispatch),
        )
        .route(
            "/api/v1/projects/{project_uid}/agent-dispatches/{task_uid}/remind",
            post(remind_dispatch),
        )
        .route(
            "/api/v1/projects/{project_uid}/agent-dispatches/{task_uid}/cancel",
            post(cancel_dispatch),
        )
        .route(
            "/api/v1/projects/{project_uid}/agent-dispatches/{task_uid}/reassign",
            post(reassign_dispatch),
        )
        .route(
            "/api/v1/projects/{project_uid}/agent-dispatches/{task_uid}/approval-outcome",
            post(resolve_approval_outcome),
        )
        .route(
            "/api/v1/projects/{project_uid}/agent-dispatches/{task_uid}/deliveries",
            get(list_deliveries),
        )
        .route(
            "/api/v1/projects/{project_uid}/agent-dispatches/{task_uid}/deliveries/{delivery_uid}/approve",
            post(approve_delivery),
        )
        .route(
            "/api/v1/projects/{project_uid}/agent-dispatches/{task_uid}/deliveries/{delivery_uid}/return",
            post(return_delivery),
        )
}

fn map_dispatch_err(err: AgentDispatchError, rid: String) -> Response {
    match err {
        AgentDispatchError::MissingPermissions { missing_categories } => with_private_headers(
            (
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(json!({
                    "code": "AGENT_MISSING_PERMISSIONS",
                    "message_id": "tasks.dispatch.error.missing_permissions",
                    "message": format!(
                        "agent is missing required permission categories: {}",
                        missing_categories.join(", ")
                    ),
                    "request_id": rid,
                    "details": {
                        "missing_categories": missing_categories,
                    }
                })),
            )
                .into_response(),
        ),
        AgentDispatchError::DuplicateTask { duplicate_tasks } => with_private_headers(
            (
                StatusCode::CONFLICT,
                Json(json!({
                    "code": "DUPLICATE_AGENT_TASK",
                    "message_id": "tasks.dispatch.error.duplicate_task",
                    "message": "duplicate active agent task exists; confirm_duplicate=true required to proceed",
                    "request_id": rid,
                    "details": {
                        "duplicate_tasks": duplicate_tasks,
                    }
                })),
            )
                .into_response(),
        ),
        AgentDispatchError::CodedConflict { code, message } => api_err(
            StatusCode::CONFLICT,
            code,
            "tasks.dispatch.error.conflict",
            message,
            rid,
        ),
        AgentDispatchError::CodedForbidden { code, message } => api_err(
            StatusCode::FORBIDDEN,
            code,
            "auth.error.forbidden",
            message,
            rid,
        ),
        AgentDispatchError::Forbidden(msg) => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            msg,
            rid,
        ),
        AgentDispatchError::NotFound(msg) => api_err(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "ui.state.not_found",
            msg,
            rid,
        ),
        AgentDispatchError::InvalidInput(msg) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "ui.state.error",
            msg,
            rid,
        ),
        AgentDispatchError::Db(msg) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL_ERROR",
            "system.error.internal",
            redact_secrets(&msg),
            rid,
        ),
    }
}

async fn preflight_dispatch(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<DispatchPreflightInput>,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(a) => a,
            Err(r) => return r,
        };
    match svc
        .agent_dispatch
        .preflight_dispatch(&active.user_uid, &project_uid, body, now_ms())
        .await
    {
        Ok(report) => with_private_headers((StatusCode::OK, Json(report)).into_response()),
        Err(e) => map_dispatch_err(e, rid),
    }
}

async fn create_dispatch(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<CreateDispatchInput>,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(a) => a,
            Err(r) => return r,
        };
    match svc
        .agent_dispatch
        .create_dispatch(&active.user_uid, &project_uid, body, &rid, now_ms())
        .await
    {
        Ok(detail) => {
            let _ = svc
                .webhooks
                .dispatch_event_now(
                    "agent_dispatch.created",
                    Some(&project_uid),
                    "task",
                    &detail.task_uid,
                    Some(&detail.agent_uid),
                    "agent_dispatch.created",
                    now_ms(),
                )
                .await;
            with_private_headers((StatusCode::CREATED, Json(detail)).into_response())
        }
        Err(e) => map_dispatch_err(e, rid),
    }
}

async fn list_dispatches(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) = match require_active_session(
        &state,
        &svc,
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
    match svc
        .agent_dispatch
        .list_dispatches(&active.user_uid, &project_uid, now_ms())
        .await
    {
        Ok(dispatches) => with_private_headers(
            (StatusCode::OK, Json(json!({ "dispatches": dispatches }))).into_response(),
        ),
        Err(e) => map_dispatch_err(e, rid),
    }
}

async fn get_dispatch(
    State(state): State<WebState>,
    Path((project_uid, task_uid)): Path<(String, String)>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) = match require_active_session(
        &state,
        &svc,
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
    match svc
        .agent_dispatch
        .get_dispatch(&active.user_uid, &project_uid, &task_uid, now_ms())
        .await
    {
        Ok(detail) => with_private_headers((StatusCode::OK, Json(detail)).into_response()),
        Err(e) => map_dispatch_err(e, rid),
    }
}

async fn remind_dispatch(
    State(state): State<WebState>,
    Path((project_uid, task_uid)): Path<(String, String)>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(a) => a,
            Err(r) => return r,
        };
    match svc
        .agent_dispatch
        .remind_dispatch(&active.user_uid, &project_uid, &task_uid, &rid, now_ms())
        .await
    {
        Ok(detail) => {
            let _ = svc
                .webhooks
                .dispatch_event_now(
                    "agent_dispatch.reminded",
                    Some(&project_uid),
                    "task",
                    &detail.task_uid,
                    Some(&detail.agent_uid),
                    "agent_dispatch.reminded",
                    now_ms(),
                )
                .await;
            with_private_headers((StatusCode::OK, Json(detail)).into_response())
        }
        Err(e) => map_dispatch_err(e, rid),
    }
}

async fn reclaim_expired(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(a) => a,
            Err(r) => return r,
        };
    match svc
        .agent_dispatch
        .reclaim_expired_leases_for_actor(&active.user_uid, &project_uid, now_ms())
        .await
    {
        Ok(reclaimed_count) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({ "reclaimed_count": reclaimed_count })),
            )
                .into_response(),
        ),
        Err(e) => map_dispatch_err(e, rid),
    }
}

#[derive(Debug, Default, Deserialize)]
struct CancelDispatchBody {
    #[serde(default)]
    reason: String,
}

#[derive(Debug, Deserialize)]
struct ReassignDispatchBody {
    new_assignee_uid: String,
    new_assignee_kind: String,
    #[serde(default)]
    reason: String,
}

#[derive(Debug, Deserialize)]
struct ApprovalOutcomeBody {
    approval_uid: String,
    approved: bool,
    #[serde(default)]
    reason: String,
}

#[derive(Debug, Default, Deserialize)]
struct DeliveryDecisionBody {
    #[serde(default)]
    feedback: String,
}

async fn cancel_dispatch(
    State(state): State<WebState>,
    Path((project_uid, task_uid)): Path<(String, String)>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    body_bytes: Bytes,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(a) => a,
            Err(r) => return r,
        };
    let body: CancelDispatchBody =
        if body_bytes.is_empty() || body_bytes.iter().all(u8::is_ascii_whitespace) {
            CancelDispatchBody::default()
        } else {
            match serde_json::from_slice(&body_bytes) {
                Ok(v) => v,
                Err(e) => {
                    return api_err(
                        StatusCode::BAD_REQUEST,
                        "INVALID_INPUT",
                        "ui.state.error",
                        format!("invalid JSON body: {e}"),
                        rid,
                    );
                }
            }
        };
    match svc
        .agent_dispatch
        .cancel_dispatch(
            &active.user_uid,
            &project_uid,
            &task_uid,
            &body.reason,
            &rid,
            now_ms(),
        )
        .await
    {
        Ok(detail) => with_private_headers((StatusCode::OK, Json(detail)).into_response()),
        Err(e) => map_dispatch_err(e, rid),
    }
}

async fn reassign_dispatch(
    State(state): State<WebState>,
    Path((project_uid, task_uid)): Path<(String, String)>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<ReassignDispatchBody>,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(a) => a,
            Err(r) => return r,
        };
    match svc
        .agent_dispatch
        .reassign_dispatch(
            &active.user_uid,
            &project_uid,
            &task_uid,
            &body.new_assignee_uid,
            &body.new_assignee_kind,
            &body.reason,
            &rid,
            now_ms(),
        )
        .await
    {
        Ok(detail) => with_private_headers((StatusCode::OK, Json(detail)).into_response()),
        Err(e) => map_dispatch_err(e, rid),
    }
}

async fn resolve_approval_outcome(
    State(state): State<WebState>,
    Path((project_uid, task_uid)): Path<(String, String)>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<ApprovalOutcomeBody>,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(a) => a,
            Err(r) => return r,
        };
    match svc
        .agent_dispatch
        .resolve_approval_pause(
            &active.user_uid,
            &project_uid,
            &task_uid,
            &body.approval_uid,
            body.approved,
            &body.reason,
            &rid,
            now_ms(),
        )
        .await
    {
        Ok(detail) => with_private_headers((StatusCode::OK, Json(detail)).into_response()),
        Err(e) => map_dispatch_err(e, rid),
    }
}

async fn list_deliveries(
    State(state): State<WebState>,
    Path((project_uid, task_uid)): Path<(String, String)>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) = match require_active_session(
        &state,
        &svc,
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
    match svc
        .agent_dispatch
        .list_deliveries_for_actor(&active.user_uid, &project_uid, &task_uid)
        .await
    {
        Ok(deliveries) => with_private_headers(
            (StatusCode::OK, Json(json!({ "deliveries": deliveries }))).into_response(),
        ),
        Err(e) => map_dispatch_err(e, rid),
    }
}

async fn approve_delivery(
    State(state): State<WebState>,
    Path((project_uid, task_uid, delivery_uid)): Path<(String, String, String)>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    body_bytes: Bytes,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(a) => a,
            Err(r) => return r,
        };
    let body: DeliveryDecisionBody =
        if body_bytes.is_empty() || body_bytes.iter().all(u8::is_ascii_whitespace) {
            DeliveryDecisionBody::default()
        } else {
            match serde_json::from_slice(&body_bytes) {
                Ok(v) => v,
                Err(e) => {
                    return api_err(
                        StatusCode::BAD_REQUEST,
                        "INVALID_INPUT",
                        "ui.state.error",
                        format!("invalid JSON body: {e}"),
                        rid,
                    );
                }
            }
        };
    match svc
        .agent_dispatch
        .decide_delivery(
            &active.user_uid,
            &project_uid,
            &task_uid,
            &delivery_uid,
            true,
            &body.feedback,
            &rid,
            now_ms(),
        )
        .await
    {
        Ok(res) => with_private_headers((StatusCode::OK, Json(res)).into_response()),
        Err(e) => map_dispatch_err(e, rid),
    }
}

async fn return_delivery(
    State(state): State<WebState>,
    Path((project_uid, task_uid, delivery_uid)): Path<(String, String, String)>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    body_bytes: Bytes,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(a) => a,
            Err(r) => return r,
        };
    let body: DeliveryDecisionBody =
        if body_bytes.is_empty() || body_bytes.iter().all(u8::is_ascii_whitespace) {
            DeliveryDecisionBody::default()
        } else {
            match serde_json::from_slice(&body_bytes) {
                Ok(v) => v,
                Err(e) => {
                    return api_err(
                        StatusCode::BAD_REQUEST,
                        "INVALID_INPUT",
                        "ui.state.error",
                        format!("invalid JSON body: {e}"),
                        rid,
                    );
                }
            }
        };
    match svc
        .agent_dispatch
        .decide_delivery(
            &active.user_uid,
            &project_uid,
            &task_uid,
            &delivery_uid,
            false,
            &body.feedback,
            &rid,
            now_ms(),
        )
        .await
    {
        Ok(res) => with_private_headers((StatusCode::OK, Json(res)).into_response()),
        Err(e) => map_dispatch_err(e, rid),
    }
}

//! AI Execution Runtime, Cancellation, Failed-Only Retry & Batch Restore HTTP API (T121).
//!
//! Exposes execution runs across all 8 PRD §10.4 states with idempotency,
//! conditional writes + post-write readback verification, mid-run cancellation,
//! failed-only retry, and manual-edit-preserving batch recovery.

use crate::auth_api::{api_err, request_id, require_active_session, require_services};
use crate::{WebState, with_private_headers};
use axum::extract::{Path, Query, State};
use axum::http::{Extensions, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use nookrel_adapters::ai_execution::{
    AiExecutionError, CreateRunInput, ListRunsFilter, RetryRunInput,
};
use nookrel_adapters::observability::redact_secrets;
use serde_json::json;

pub fn ai_execution_routes() -> Router<WebState> {
    Router::new()
        .route(
            "/api/v1/projects/{project_uid}/ai/runs",
            get(list_runs).post(create_and_execute_run),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/runs/{run_uid}",
            get(get_run),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/runs/{run_uid}/cancel",
            post(cancel_run),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/runs/{run_uid}/retry",
            post(retry_failed_steps),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/runs/{run_uid}/restore",
            post(restore_run_batch),
        )
}

pub(crate) fn map_execution_err(err: AiExecutionError, rid: String) -> Response {
    match err {
        AiExecutionError::NotFound(m) => api_err(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "ui.state.not_found",
            m,
            rid,
        ),
        AiExecutionError::Forbidden(m) => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            m,
            rid,
        ),
        AiExecutionError::ApprovalRequired(m) => api_err(
            StatusCode::FORBIDDEN,
            "AGENT_APPROVAL_REQUIRED",
            "auth.error.forbidden",
            m,
            rid,
        ),
        AiExecutionError::InvalidInput(m) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "ui.state.error",
            m,
            rid,
        ),
        AiExecutionError::Approval(e) => crate::ai_approvals_api::map_approval_err(e, rid),
        AiExecutionError::Policy(e) => crate::ai_policy_api::map_policy_err(e, rid),
        AiExecutionError::Conflict(m) => {
            api_err(StatusCode::CONFLICT, "CONFLICT", "ui.state.error", m, rid)
        }
        AiExecutionError::Db(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "system.error.internal",
            redact_secrets(&e.to_string()),
            rid,
        ),
        AiExecutionError::Sqlite(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "system.error.internal",
            redact_secrets(&e.to_string()),
            rid,
        ),
    }
}

async fn list_runs(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(project_uid): Path<String>,
    Query(filter): Query<ListRunsFilter>,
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
        .ai_execution
        .list_runs(&active.user_uid, is_root, &project_uid, filter)
        .await
    {
        Ok(runs) => {
            with_private_headers((StatusCode::OK, Json(json!({ "runs": runs }))).into_response())
        }
        Err(e) => map_execution_err(e, rid),
    }
}

async fn create_and_execute_run(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(project_uid): Path<String>,
    Json(mut body): Json<CreateRunInput>,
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

    if body
        .idempotency_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_none()
        && let Some(hdr) = headers
            .get("idempotency-key")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        body.idempotency_key = Some(hdr.to_owned());
    }

    if !state.allow_test_fault_injection {
        body.pause_after_step_seq = None;
        body.inject_readback_mismatch_seq = None;
    }

    match services
        .ai_execution
        .create_and_execute_run(&active.user_uid, is_root, &rid, &project_uid, body, None)
        .await
    {
        Ok(run) => {
            with_private_headers((StatusCode::CREATED, Json(json!({ "run": run }))).into_response())
        }
        Err(e) => map_execution_err(e, rid),
    }
}

async fn get_run(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, run_uid)): Path<(String, String)>,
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
        .ai_execution
        .get_run(&active.user_uid, is_root, &project_uid, &run_uid)
        .await
    {
        Ok(run) => {
            with_private_headers((StatusCode::OK, Json(json!({ "run": run }))).into_response())
        }
        Err(e) => map_execution_err(e, rid),
    }
}

async fn cancel_run(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, run_uid)): Path<(String, String)>,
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

    match services
        .ai_execution
        .cancel_run(
            &active.user_uid,
            is_root,
            &rid,
            &project_uid,
            &run_uid,
            None,
        )
        .await
    {
        Ok(run) => {
            with_private_headers((StatusCode::OK, Json(json!({ "run": run }))).into_response())
        }
        Err(e) => map_execution_err(e, rid),
    }
}

async fn retry_failed_steps(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, run_uid)): Path<(String, String)>,
    body: Option<Json<RetryRunInput>>,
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
        .ai_execution
        .retry_failed_steps(
            &active.user_uid,
            is_root,
            &rid,
            &project_uid,
            &run_uid,
            input,
            None,
        )
        .await
    {
        Ok(run) => {
            with_private_headers((StatusCode::OK, Json(json!({ "run": run }))).into_response())
        }
        Err(e) => map_execution_err(e, rid),
    }
}

async fn restore_run_batch(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, run_uid)): Path<(String, String)>,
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

    match services
        .ai_execution
        .restore_run_batch(
            &active.user_uid,
            is_root,
            &rid,
            &project_uid,
            &run_uid,
            None,
        )
        .await
    {
        Ok(run) => {
            with_private_headers((StatusCode::OK, Json(json!({ "run": run }))).into_response())
        }
        Err(e) => map_execution_err(e, rid),
    }
}

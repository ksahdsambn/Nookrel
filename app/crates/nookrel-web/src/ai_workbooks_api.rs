//! Built-in AI Workbook Operations HTTP API (T127, PRD §8.2):
//! Preview (range edit, append rows, formulas, styles, create sheet),
//! Plan Inspection, Re-preview after Conflict, Commit with Background Recalc
//! and Readback Verification, and Headless XLSX/PDF Export.

use crate::auth_api::{api_err, request_id, require_active_session, require_services};
use crate::{WebState, with_private_headers};
use axum::extract::{Path, State};
use axum::http::{Extensions, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use nookrel_adapters::ai_workbooks::{
    AiWorkbookError, CommitWorkbookOpsInput, ExportWorkbookAiInput, PreviewWorkbookOpsInput,
};
use nookrel_adapters::edit_lock::EditLockError;
use nookrel_adapters::observability::redact_secrets;
use nookrel_adapters::workbooks::WorkbookError;
use serde_json::json;

pub fn ai_workbooks_routes() -> Router<WebState> {
    Router::new()
        .route(
            "/api/v1/projects/{project_uid}/ai/workbooks/{wb_uid}/ops/preview",
            post(preview_workbook_ops),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/workbooks/{wb_uid}/ops/{op_plan_uid}",
            get(get_workbook_op_plan),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/workbooks/{wb_uid}/ops/{op_plan_uid}/repreview",
            post(repreview_workbook_ops),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/workbooks/{wb_uid}/ops/{op_plan_uid}/commit",
            post(commit_workbook_ops),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/workbooks/{wb_uid}/export",
            post(export_workbook_ai),
        )
}

fn extract_idempotency_key(headers: &HeaderMap) -> Option<String> {
    headers
        .get("idempotency-key")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn version_conflict_response(
    bound_version: i64,
    current_version: i64,
    recovery_options: Vec<String>,
    rid: String,
) -> Response {
    let message =
        format!("workbook version conflict: bound v{bound_version}, live v{current_version}");
    with_private_headers(
        (
            StatusCode::CONFLICT,
            Json(json!({
                "code": "VERSION_CONFLICT",
                "message_id": "ui.state.error",
                "message": message,
                "request_id": rid,
                "bound_version": bound_version,
                "current_version": current_version,
                "recovery_options": recovery_options,
                "error": {
                    "code": "VERSION_CONFLICT",
                    "message_id": "ui.state.error",
                    "message": message,
                    "request_id": rid,
                    "bound_version": bound_version,
                    "current_version": current_version,
                    "recovery_options": recovery_options,
                },
            })),
        )
            .into_response(),
    )
}

pub(crate) fn map_ai_workbook_err(err: AiWorkbookError, rid: String) -> Response {
    match err {
        AiWorkbookError::Forbidden(m) => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            m,
            rid,
        ),
        AiWorkbookError::NotFound(m) => api_err(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "ui.state.not_found",
            m,
            rid,
        ),
        AiWorkbookError::InvalidInput(m) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "ui.state.error",
            m,
            rid,
        ),
        AiWorkbookError::VersionConflict {
            bound_version,
            current_version,
            recovery_options,
        } => version_conflict_response(bound_version, current_version, recovery_options, rid),
        AiWorkbookError::Locked(m) => {
            api_err(StatusCode::LOCKED, "LOCKED", "ui.state.error", m, rid)
        }
        AiWorkbookError::Conflict(m) => {
            api_err(StatusCode::CONFLICT, "CONFLICT", "ui.state.error", m, rid)
        }
        AiWorkbookError::ChangePlan(e) => crate::ai_change_plans_api::map_plan_err(e, rid),
        AiWorkbookError::Workbook(e) => match e {
            WorkbookError::NotFound(m) => api_err(
                StatusCode::NOT_FOUND,
                "NOT_FOUND",
                "ui.state.not_found",
                m,
                rid,
            ),
            WorkbookError::Validation(m) => api_err(
                StatusCode::BAD_REQUEST,
                "INVALID_INPUT",
                "ui.state.error",
                m,
                rid,
            ),
            WorkbookError::VersionConflict { expected, current } => {
                version_conflict_response(expected, current, vec!["repreview".to_owned()], rid)
            }
            WorkbookError::LeaseRequired => api_err(
                StatusCode::LOCKED,
                "LOCKED",
                "ui.state.error",
                "edit lease required or held by another editor".to_owned(),
                rid,
            ),
            WorkbookError::LastVisibleSheet => api_err(
                StatusCode::BAD_REQUEST,
                "INVALID_INPUT",
                "ui.state.error",
                "cannot hide or delete the last visible sheet".to_owned(),
                rid,
            ),
            WorkbookError::ProtectedRange(m) => api_err(
                StatusCode::FORBIDDEN,
                "FORBIDDEN",
                "auth.error.forbidden",
                m,
                rid,
            ),
            WorkbookError::Db(_) | WorkbookError::Sqlite(_) => api_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "DB_ERROR",
                "system.error.internal",
                redact_secrets(&e.to_string()),
                rid,
            ),
        },
        AiWorkbookError::EditLock(e) => match e {
            EditLockError::AlreadyLocked { .. } | EditLockError::LeaseInvalidOrExpired => api_err(
                StatusCode::LOCKED,
                "LOCKED",
                "ui.state.error",
                redact_secrets(&e.to_string()),
                rid,
            ),
            EditLockError::TakeoverReasonRequired => api_err(
                StatusCode::BAD_REQUEST,
                "INVALID_INPUT",
                "ui.state.error",
                e.to_string(),
                rid,
            ),
            EditLockError::VersionConflict { expected, current } => {
                version_conflict_response(expected, current, vec!["repreview".to_owned()], rid)
            }
            EditLockError::ResourceNotFound(m) => api_err(
                StatusCode::NOT_FOUND,
                "NOT_FOUND",
                "ui.state.not_found",
                m,
                rid,
            ),
            EditLockError::Db(_) => api_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "DB_ERROR",
                "system.error.internal",
                redact_secrets(&e.to_string()),
                rid,
            ),
        },
        AiWorkbookError::Db(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "system.error.internal",
            redact_secrets(&e.to_string()),
            rid,
        ),
        AiWorkbookError::Sqlite(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "system.error.internal",
            redact_secrets(&e.to_string()),
            rid,
        ),
    }
}

async fn preview_workbook_ops(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, wb_uid)): Path<(String, String)>,
    Json(mut body): Json<PreviewWorkbookOpsInput>,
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
    if body.idempotency_key.is_none() {
        body.idempotency_key = extract_idempotency_key(&headers);
    }

    match services
        .ai_workbooks
        .preview_workbook_ops(&active.user_uid, is_root, &rid, &project_uid, &wb_uid, body)
        .await
    {
        Ok(res) => with_private_headers((StatusCode::CREATED, Json(res)).into_response()),
        Err(e) => map_ai_workbook_err(e, rid),
    }
}

async fn get_workbook_op_plan(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, wb_uid, op_plan_uid)): Path<(String, String, String)>,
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
        .ai_workbooks
        .get_op_plan(
            &active.user_uid,
            is_root,
            &project_uid,
            &wb_uid,
            &op_plan_uid,
        )
        .await
    {
        Ok(op_plan) => with_private_headers(
            (StatusCode::OK, Json(json!({ "op_plan": op_plan }))).into_response(),
        ),
        Err(e) => map_ai_workbook_err(e, rid),
    }
}

async fn repreview_workbook_ops(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, wb_uid, op_plan_uid)): Path<(String, String, String)>,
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
        .ai_workbooks
        .repreview_workbook_ops(
            &active.user_uid,
            is_root,
            &rid,
            &project_uid,
            &wb_uid,
            &op_plan_uid,
        )
        .await
    {
        Ok(op_plan) => with_private_headers(
            (StatusCode::OK, Json(json!({ "op_plan": op_plan }))).into_response(),
        ),
        Err(e) => map_ai_workbook_err(e, rid),
    }
}

async fn commit_workbook_ops(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, wb_uid, op_plan_uid)): Path<(String, String, String)>,
    body: Option<Json<CommitWorkbookOpsInput>>,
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
        .ai_workbooks
        .commit_workbook_ops(
            &active.user_uid,
            is_root,
            &rid,
            &project_uid,
            &wb_uid,
            &op_plan_uid,
            input,
        )
        .await
    {
        Ok(res) => with_private_headers((StatusCode::OK, Json(res)).into_response()),
        Err(e) => map_ai_workbook_err(e, rid),
    }
}

async fn export_workbook_ai(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, wb_uid)): Path<(String, String)>,
    body: Option<Json<ExportWorkbookAiInput>>,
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
        .ai_workbooks
        .export_and_verify_workbook(&active.user_uid, is_root, &project_uid, &wb_uid, input)
        .await
    {
        Ok(res) => with_private_headers((StatusCode::OK, Json(res)).into_response()),
        Err(e) => map_ai_workbook_err(e, rid),
    }
}

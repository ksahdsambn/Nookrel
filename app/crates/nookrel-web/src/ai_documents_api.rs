//! AI Document Selection Editing, Full-Doc & Linked-Table Report Generation,
//! Data Check, Source Freshness Warning, Explicit Report Refresh & Private
//! Session-to-Doc Publish Preview HTTP API (T123).

use crate::auth_api::{api_err, request_id, require_active_session, require_services};
use crate::{WebState, with_private_headers};
use axum::extract::{Path, State};
use axum::http::{Extensions, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use nookrel_adapters::ai_documents::{
    AiDocumentError, DataCheckInput, PreviewDocGenerateInput, PreviewSelectionEditInput,
    PreviewSessionToDocInput, RefreshReportInput,
};
use nookrel_adapters::observability::redact_secrets;
use serde_json::json;

pub fn ai_documents_routes() -> Router<WebState> {
    Router::new()
        .route(
            "/api/v1/projects/{project_uid}/ai/docs/{doc_uid}/selection-edit/preview",
            post(preview_selection_edit),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/docs/generate/preview",
            post(preview_full_doc_generation),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/docs/{doc_uid}/data-check",
            post(run_data_check),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/docs/{doc_uid}/source-freshness",
            get(check_report_freshness),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/docs/{doc_uid}/freshness",
            get(check_report_freshness),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/docs/{doc_uid}/refresh-report/preview",
            post(preview_refresh_report),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/docs/{doc_uid}/refresh/preview",
            post(preview_refresh_report),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/sessions/{session_uid}/to-doc/preview",
            post(preview_session_to_doc),
        )
}

pub(crate) fn map_doc_ai_err(err: AiDocumentError, rid: String) -> Response {
    match err {
        AiDocumentError::Forbidden(m) => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            m,
            rid,
        ),
        AiDocumentError::NotFound(m) => api_err(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "ui.state.not_found",
            m,
            rid,
        ),
        AiDocumentError::InvalidInput(m) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "ui.state.error",
            m,
            rid,
        ),
        AiDocumentError::Conflict(m) => {
            api_err(StatusCode::CONFLICT, "CONFLICT", "ui.state.error", m, rid)
        }
        AiDocumentError::ChangePlan(e) => crate::ai_change_plans_api::map_plan_err(e, rid),
        AiDocumentError::Db(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "system.error.internal",
            redact_secrets(&e.to_string()),
            rid,
        ),
        AiDocumentError::Sqlite(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "system.error.internal",
            redact_secrets(&e.to_string()),
            rid,
        ),
    }
}

async fn preview_selection_edit(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, doc_uid)): Path<(String, String)>,
    Json(body): Json<PreviewSelectionEditInput>,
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
        .ai_documents
        .preview_selection_edit(
            &active.user_uid,
            is_root,
            &rid,
            &project_uid,
            &doc_uid,
            body,
        )
        .await
    {
        Ok(res) => with_private_headers((StatusCode::CREATED, Json(res)).into_response()),
        Err(e) => map_doc_ai_err(e, rid),
    }
}

async fn preview_full_doc_generation(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(project_uid): Path<String>,
    Json(body): Json<PreviewDocGenerateInput>,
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
        .ai_documents
        .preview_full_doc_generation(&active.user_uid, is_root, &rid, &project_uid, body)
        .await
    {
        Ok(res) => with_private_headers((StatusCode::CREATED, Json(res)).into_response()),
        Err(e) => map_doc_ai_err(e, rid),
    }
}

async fn run_data_check(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, doc_uid)): Path<(String, String)>,
    body: Option<Json<DataCheckInput>>,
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
        .ai_documents
        .run_data_check(&active.user_uid, is_root, &project_uid, &doc_uid, input)
        .await
    {
        Ok(report) => {
            with_private_headers((StatusCode::OK, Json(json!({ "check": report }))).into_response())
        }
        Err(e) => map_doc_ai_err(e, rid),
    }
}

async fn check_report_freshness(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, doc_uid)): Path<(String, String)>,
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
        .ai_documents
        .check_report_freshness(&active.user_uid, is_root, &project_uid, &doc_uid)
        .await
    {
        Ok(report) => with_private_headers(
            (StatusCode::OK, Json(json!({ "freshness": report }))).into_response(),
        ),
        Err(e) => map_doc_ai_err(e, rid),
    }
}

async fn preview_refresh_report(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, doc_uid)): Path<(String, String)>,
    body: Option<Json<RefreshReportInput>>,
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
        .ai_documents
        .preview_refresh_report(
            &active.user_uid,
            is_root,
            &rid,
            &project_uid,
            &doc_uid,
            input,
        )
        .await
    {
        Ok(res) => with_private_headers((StatusCode::CREATED, Json(res)).into_response()),
        Err(e) => map_doc_ai_err(e, rid),
    }
}

async fn preview_session_to_doc(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, session_uid)): Path<(String, String)>,
    body: Option<Json<PreviewSessionToDocInput>>,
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
        .ai_documents
        .preview_session_to_doc(
            &active.user_uid,
            is_root,
            &rid,
            &project_uid,
            &session_uid,
            input,
        )
        .await
    {
        Ok(res) => with_private_headers((StatusCode::CREATED, Json(res)).into_response()),
        Err(e) => map_doc_ai_err(e, rid),
    }
}

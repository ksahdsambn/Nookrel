//! File-to-AI Analysis, Vision vs Non-Vision Comparison, Scanned PDF Explicit OCR Auth,
//! Unread Pages & Provenance, Archive Non-Fabrication, and Original-to-Derived Authz
//! Suspension Linkage HTTP API (T116).

use crate::auth_api::{api_err, request_id, require_active_session, require_services};
use crate::{WebState, with_private_headers};
use axum::extract::{Path, State};
use axum::http::{Extensions, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use nookrel_adapters::ai_context::AiContextError;
use nookrel_adapters::ai_file_analysis::{
    AiFileAnalysisError, AnalyzeFileInput, ReevaluateDerivationsInput,
};
use nookrel_adapters::ai_models::AiModelError;
use nookrel_adapters::observability::redact_secrets;
use serde_json::json;

pub fn ai_file_analysis_routes() -> Router<WebState> {
    Router::new()
        .route(
            "/api/v1/projects/{project_uid}/files/{file_uid}/ai-analyze",
            post(analyze_file),
        )
        .route(
            "/api/v1/projects/{project_uid}/files/{file_uid}/ai-analyses",
            get(list_file_analyses),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai-analyses/{analysis_uid}",
            get(get_analysis),
        )
        .route(
            "/api/v1/projects/{project_uid}/files/{file_uid}/reevaluate-derivations",
            post(reevaluate_derivations),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai-analyses/{analysis_uid}/verify-release",
            post(verify_release_analysis),
        )
}

fn map_analysis_err(err: AiFileAnalysisError, rid: String) -> Response {
    match err {
        AiFileAnalysisError::NotFound(m) => api_err(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "ui.state.not_found",
            m,
            rid,
        ),
        AiFileAnalysisError::Forbidden(m) => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            m,
            rid,
        ),
        AiFileAnalysisError::DerivationSuspended(m) => api_err(
            StatusCode::FORBIDDEN,
            "DERIVATION_SUSPENDED",
            "auth.error.forbidden",
            m,
            rid,
        ),
        AiFileAnalysisError::InvalidInput(m) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "ui.state.error",
            m,
            rid,
        ),
        AiFileAnalysisError::VisionCapabilityRequired(m) => api_err(
            StatusCode::BAD_REQUEST,
            "VISION_CAPABILITY_REQUIRED",
            "ui.state.error",
            m,
            rid,
        ),
        AiFileAnalysisError::OutboundDenied(m) => api_err(
            StatusCode::FORBIDDEN,
            "OUTBOUND_DENIED",
            "ai.error.outbound_denied",
            redact_secrets(&m),
            rid,
        ),
        AiFileAnalysisError::Model(e) => match e {
            AiModelError::NotFound(m) => api_err(
                StatusCode::NOT_FOUND,
                "NOT_FOUND",
                "ui.state.not_found",
                m,
                rid,
            ),
            AiModelError::Forbidden(m) => api_err(
                StatusCode::FORBIDDEN,
                "FORBIDDEN",
                "auth.error.forbidden",
                m,
                rid,
            ),
            AiModelError::OutboundDenied(m) => api_err(
                StatusCode::FORBIDDEN,
                "OUTBOUND_DENIED",
                "ai.error.outbound_denied",
                redact_secrets(&m),
                rid,
            ),
            AiModelError::InvalidInput(m) => api_err(
                StatusCode::BAD_REQUEST,
                "INVALID_INPUT",
                "ui.state.error",
                m,
                rid,
            ),
            other => api_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "AI_MODEL_ERROR",
                "system.error.internal",
                redact_secrets(&other.to_string()),
                rid,
            ),
        },
        AiFileAnalysisError::Context(e) => match e {
            AiContextError::NotFound(m) => api_err(
                StatusCode::NOT_FOUND,
                "NOT_FOUND",
                "ui.state.not_found",
                m,
                rid,
            ),
            AiContextError::Forbidden(m) => api_err(
                StatusCode::FORBIDDEN,
                "FORBIDDEN",
                "auth.error.forbidden",
                m,
                rid,
            ),
            AiContextError::OutboundPolicyDenied(m) => api_err(
                StatusCode::FORBIDDEN,
                "OUTBOUND_POLICY_DENIED",
                "ai.error.outbound_denied",
                redact_secrets(&m),
                rid,
            ),
            AiContextError::InvalidInput(m) => api_err(
                StatusCode::BAD_REQUEST,
                "INVALID_INPUT",
                "ui.state.error",
                m,
                rid,
            ),
            other => api_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "AI_CONTEXT_ERROR",
                "system.error.internal",
                redact_secrets(&other.to_string()),
                rid,
            ),
        },
        AiFileAnalysisError::Io(m) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "FILE_IO_ERROR",
            "system.error.internal",
            redact_secrets(&m),
            rid,
        ),
        AiFileAnalysisError::Db(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "system.error.internal",
            redact_secrets(&e.to_string()),
            rid,
        ),
        AiFileAnalysisError::Sqlite(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "system.error.internal",
            redact_secrets(&e.to_string()),
            rid,
        ),
    }
}

async fn analyze_file(
    State(state): State<WebState>,
    Path((project_uid, file_uid)): Path<(String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<AnalyzeFileInput>,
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
        .ai_file_analysis
        .analyze_file(
            &active.user_uid,
            is_root,
            &rid,
            &project_uid,
            &file_uid,
            body,
        )
        .await
    {
        Ok(analysis) => with_private_headers(
            (StatusCode::CREATED, Json(json!({ "analysis": analysis }))).into_response(),
        ),
        Err(e) => map_analysis_err(e, rid),
    }
}

async fn list_file_analyses(
    State(state): State<WebState>,
    Path((project_uid, file_uid)): Path<(String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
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
        .ai_file_analysis
        .list_file_analyses(&active.user_uid, is_root, &project_uid, &file_uid)
        .await
    {
        Ok(analyses) => with_private_headers(
            (StatusCode::OK, Json(json!({ "analyses": analyses }))).into_response(),
        ),
        Err(e) => map_analysis_err(e, rid),
    }
}

async fn get_analysis(
    State(state): State<WebState>,
    Path((project_uid, analysis_uid)): Path<(String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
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
        .ai_file_analysis
        .get_analysis(&active.user_uid, is_root, &project_uid, &analysis_uid)
        .await
    {
        Ok(analysis) => with_private_headers(
            (StatusCode::OK, Json(json!({ "analysis": analysis }))).into_response(),
        ),
        Err(e) => map_analysis_err(e, rid),
    }
}

async fn reevaluate_derivations(
    State(state): State<WebState>,
    Path((project_uid, file_uid)): Path<(String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<ReevaluateDerivationsInput>,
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
        .ai_file_analysis
        .reevaluate_derivations(
            &active.user_uid,
            is_root,
            &rid,
            &project_uid,
            &file_uid,
            body,
        )
        .await
    {
        Ok(result) => with_private_headers((StatusCode::OK, Json(result)).into_response()),
        Err(e) => map_analysis_err(e, rid),
    }
}

async fn verify_release_analysis(
    State(state): State<WebState>,
    Path((project_uid, analysis_uid)): Path<(String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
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
        .ai_file_analysis
        .verify_release_analysis(&active.user_uid, is_root, &rid, &project_uid, &analysis_uid)
        .await
    {
        Ok(analysis) => with_private_headers(
            (StatusCode::OK, Json(json!({ "analysis": analysis }))).into_response(),
        ),
        Err(e) => map_analysis_err(e, rid),
    }
}

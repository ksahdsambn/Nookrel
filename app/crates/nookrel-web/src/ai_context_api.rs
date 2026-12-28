//! Project AI Context, 10-Attribute Policy & Cross-Project Scope HTTP API (T113).

use crate::auth_api::{api_err, request_id, require_active_session, require_services};
use crate::{WebState, with_private_headers};
use axum::extract::{Path, State};
use axum::http::{Extensions, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use nookrel_adapters::ai_context::{
    AiContextError, ResolveAiContextInput, UpsertProjectAiConfigInput,
};
use nookrel_adapters::observability::redact_secrets;
use serde_json::json;

pub fn ai_context_routes() -> Router<WebState> {
    Router::new()
        .route(
            "/api/v1/projects/{project_uid}/ai-config",
            get(get_project_ai_config).put(put_project_ai_config),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai-context/resolve",
            post(resolve_project_ai_context),
        )
}

fn map_ai_context_err(err: AiContextError, rid: String) -> Response {
    match err {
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
        AiContextError::CrossProjectForbidden(m) => api_err(
            StatusCode::FORBIDDEN,
            "CROSS_PROJECT_FORBIDDEN",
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
        AiContextError::Db(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "system.error.internal",
            redact_secrets(&e.to_string()),
            rid,
        ),
        AiContextError::Sqlite(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "system.error.internal",
            redact_secrets(&e.to_string()),
            rid,
        ),
    }
}

async fn get_project_ai_config(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(project_uid): Path<String>,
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
        .ai_context
        .get_project_config(&active.user_uid, is_root, &project_uid)
        .await
    {
        Ok(config) => with_private_headers(
            (StatusCode::OK, Json(json!({ "config": config }))).into_response(),
        ),
        Err(e) => map_ai_context_err(e, rid),
    }
}

async fn put_project_ai_config(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(project_uid): Path<String>,
    Json(body): Json<UpsertProjectAiConfigInput>,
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
        .ai_context
        .upsert_project_config(&active.user_uid, is_root, &rid, &project_uid, body)
        .await
    {
        Ok(config) => with_private_headers(
            (StatusCode::OK, Json(json!({ "config": config }))).into_response(),
        ),
        Err(e) => map_ai_context_err(e, rid),
    }
}

async fn resolve_project_ai_context(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(project_uid): Path<String>,
    Json(body): Json<ResolveAiContextInput>,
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
        .ai_context
        .resolve_context(&active.user_uid, is_root, &rid, &project_uid, body)
        .await
    {
        Ok(context) => with_private_headers(
            (StatusCode::OK, Json(json!({ "context": context }))).into_response(),
        ),
        Err(e) => map_ai_context_err(e, rid),
    }
}

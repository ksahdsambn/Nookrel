//! Authorized External Embeddings, Dimension-Isolated Vector Storage,
//! Bounded-Memory Hybrid Search & Immediate Revocation HTTP API (T115).

use crate::auth_api::{AppServices, api_err, request_id, require_active_session, require_services};
use crate::{WebState, with_private_headers};
use axum::extract::State;
use axum::http::{Extensions, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use nookrel_adapters::ai_context::AiContextError;
use nookrel_adapters::ai_embeddings::{
    AiEmbeddingError, HybridSearchInput, IndexEmbeddingInput, RebuildEmbeddingsInput,
    UpdateEmbeddingConfigInput,
};
use nookrel_adapters::ai_models::AiModelError;
use nookrel_adapters::observability::redact_secrets;
use std::sync::Arc;

pub fn ai_embeddings_routes() -> Router<WebState> {
    Router::new()
        .route(
            "/api/v1/ai/embeddings/config",
            get(get_config).put(update_config),
        )
        .route("/api/v1/ai/embeddings/index", post(index_resource))
        .route("/api/v1/ai/embeddings/rebuild", post(rebuild_index))
        .route("/api/v1/ai/embeddings/search", post(hybrid_search))
}

fn map_embedding_err(err: AiEmbeddingError, rid: String) -> Response {
    match err {
        AiEmbeddingError::NotFound(m) => api_err(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "ui.state.not_found",
            m,
            rid,
        ),
        AiEmbeddingError::Forbidden(m) => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            m,
            rid,
        ),
        AiEmbeddingError::OutboundDenied(m) => api_err(
            StatusCode::FORBIDDEN,
            "OUTBOUND_DENIED",
            "ai.error.outbound_denied",
            redact_secrets(&m),
            rid,
        ),
        AiEmbeddingError::InvalidInput(m) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "ui.state.error",
            m,
            rid,
        ),
        AiEmbeddingError::DimensionMismatch { expected, actual } => api_err(
            StatusCode::CONFLICT,
            "EMBEDDING_DIMENSION_MISMATCH",
            "ui.state.error",
            format!("embedding dimension mismatch: expected {expected}, got {actual}"),
            rid,
        ),
        AiEmbeddingError::Provider(m) => api_err(
            StatusCode::BAD_GATEWAY,
            "EMBEDDING_PROVIDER_ERROR",
            "ui.state.error",
            redact_secrets(&m),
            rid,
        ),
        AiEmbeddingError::Model(e) => match e {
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
        AiEmbeddingError::Context(e) => match e {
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
            other => api_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "AI_CONTEXT_ERROR",
                "system.error.internal",
                redact_secrets(&other.to_string()),
                rid,
            ),
        },
        AiEmbeddingError::Search(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "SEARCH_ERROR",
            "system.error.internal",
            redact_secrets(&e.to_string()),
            rid,
        ),
        AiEmbeddingError::Db(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "system.error.internal",
            redact_secrets(&e.to_string()),
            rid,
        ),
        AiEmbeddingError::Sqlite(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "system.error.internal",
            redact_secrets(&e.to_string()),
            rid,
        ),
    }
}

async fn require_authenticated(
    state: &WebState,
    jar: &CookieJar,
    headers: &HeaderMap,
    extensions: &Extensions,
    require_csrf: bool,
    rid: &str,
) -> Result<(Arc<AppServices>, String, bool), Response> {
    let services = require_services(state, rid)?;
    let (active, _, _) = require_active_session(
        state,
        &services,
        jar,
        headers,
        extensions,
        require_csrf,
        false,
        rid,
    )
    .await?;
    let is_root_admin =
        nookrel_adapters::authz::is_active_human_root_admin(&services.pool, &active.user_uid)
            .await
            .unwrap_or(false);
    Ok((services, active.user_uid, is_root_admin))
}

async fn get_config(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
) -> Response {
    let rid = request_id(&headers);
    let (services, _actor_uid, _is_root) =
        match require_authenticated(&state, &jar, &headers, &extensions, false, &rid).await {
            Ok(v) => v,
            Err(r) => return r,
        };
    match services.ai_embeddings.get_config().await {
        Ok(cfg) => with_private_headers((StatusCode::OK, Json(cfg)).into_response()),
        Err(e) => map_embedding_err(e, rid),
    }
}

async fn update_config(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<UpdateEmbeddingConfigInput>,
) -> Response {
    let rid = request_id(&headers);
    let (services, actor_uid, is_root_admin) =
        match require_authenticated(&state, &jar, &headers, &extensions, true, &rid).await {
            Ok(v) => v,
            Err(r) => return r,
        };
    if !is_root_admin {
        return api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            "root admin privileges required".to_owned(),
            rid,
        );
    }
    match services
        .ai_embeddings
        .update_config(&actor_uid, &rid, body)
        .await
    {
        Ok(cfg) => with_private_headers((StatusCode::OK, Json(cfg)).into_response()),
        Err(e) => map_embedding_err(e, rid),
    }
}

async fn index_resource(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<IndexEmbeddingInput>,
) -> Response {
    let rid = request_id(&headers);
    let (services, actor_uid, is_root_admin) =
        match require_authenticated(&state, &jar, &headers, &extensions, true, &rid).await {
            Ok(v) => v,
            Err(r) => return r,
        };
    match services
        .ai_embeddings
        .index_resource(&actor_uid, is_root_admin, &rid, body)
        .await
    {
        Ok(res) => with_private_headers((StatusCode::OK, Json(res)).into_response()),
        Err(e) => map_embedding_err(e, rid),
    }
}

async fn rebuild_index(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<RebuildEmbeddingsInput>,
) -> Response {
    let rid = request_id(&headers);
    let (services, actor_uid, is_root_admin) =
        match require_authenticated(&state, &jar, &headers, &extensions, true, &rid).await {
            Ok(v) => v,
            Err(r) => return r,
        };
    if !is_root_admin {
        return api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            "root admin privileges required".to_owned(),
            rid,
        );
    }
    match services.ai_embeddings.rebuild(&actor_uid, &rid, body).await {
        Ok(res) => with_private_headers((StatusCode::OK, Json(res)).into_response()),
        Err(e) => map_embedding_err(e, rid),
    }
}

async fn hybrid_search(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<HybridSearchInput>,
) -> Response {
    let rid = request_id(&headers);
    let (services, actor_uid, is_root_admin) =
        match require_authenticated(&state, &jar, &headers, &extensions, true, &rid).await {
            Ok(v) => v,
            Err(r) => return r,
        };
    match services
        .ai_embeddings
        .hybrid_search(&actor_uid, is_root_admin, &rid, body)
        .await
    {
        Ok(res) => with_private_headers((StatusCode::OK, Json(res)).into_response()),
        Err(e) => map_embedding_err(e, rid),
    }
}

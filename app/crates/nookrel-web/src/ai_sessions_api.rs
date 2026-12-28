//! Private AI Sessions, Pre-Call Disclosure, Controlled Outbound Filtering,
//! Revocation Guard & Personal Workbench Feed HTTP API (T114).

use crate::auth_api::{api_err, request_id, require_active_session, require_services};
use crate::{WebState, with_private_headers};
use axum::extract::{Path, Query, State};
use axum::http::{Extensions, HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use nookrel_adapters::ai_context::AiContextError;
use nookrel_adapters::ai_models::AiModelError;
use nookrel_adapters::ai_runtime::AiRuntimeError;
use nookrel_adapters::ai_sessions::{
    AiSessionError, ContinueSessionInput, CreateAiSessionInput, SendMessageInput,
    UpdateAiSessionInput,
};
use nookrel_adapters::observability::redact_secrets;
use serde::Deserialize;
use serde_json::json;

pub fn ai_sessions_routes() -> Router<WebState> {
    Router::new()
        .route(
            "/api/v1/ai/sessions",
            get(list_sessions).post(create_session),
        )
        .route(
            "/api/v1/ai/sessions/{session_uid}",
            get(get_session)
                .patch(update_session)
                .delete(delete_session),
        )
        .route(
            "/api/v1/ai/sessions/{session_uid}/disclosure",
            post(compute_disclosure),
        )
        .route(
            "/api/v1/ai/sessions/{session_uid}/messages",
            post(send_message),
        )
        .route("/api/v1/ai/sessions/{session_uid}/stop", post(stop_session))
        .route(
            "/api/v1/ai/sessions/{session_uid}/continue",
            post(continue_session),
        )
        .route(
            "/api/v1/ai/sessions/{session_uid}/references/{ref_uid}/source",
            get(get_reference_source),
        )
}

#[derive(Debug, Deserialize, Default)]
struct ListSessionsQuery {
    #[serde(default)]
    project_uid: Option<String>,
}

fn request_locale_header(headers: &HeaderMap) -> Option<&str> {
    headers
        .get("x-nookrel-locale")
        .or_else(|| headers.get(header::ACCEPT_LANGUAGE))
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn map_session_err(err: AiSessionError, rid: String) -> Response {
    match err {
        AiSessionError::NotFound(m) => {
            api_err(StatusCode::NOT_FOUND, "NOT_FOUND", "ui.state.not_found", m, rid)
        }
        AiSessionError::Forbidden(m) => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            m,
            rid,
        ),
        AiSessionError::CrossProjectForbidden(m) => api_err(
            StatusCode::FORBIDDEN,
            "CROSS_PROJECT_FORBIDDEN",
            "auth.error.forbidden",
            m,
            rid,
        ),
        AiSessionError::OutboundPolicyDenied(m) => api_err(
            StatusCode::FORBIDDEN,
            "OUTBOUND_POLICY_DENIED",
            "ai.error.outbound_denied",
            redact_secrets(&m),
            rid,
        ),
        AiSessionError::InvalidInput(m) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "ui.state.error",
            m,
            rid,
        ),
        AiSessionError::Model(e) => match e {
            AiModelError::NotFound(m) => {
                api_err(StatusCode::NOT_FOUND, "NOT_FOUND", "ui.state.not_found", m, rid)
            }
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
        AiSessionError::Context(e) => match e {
            AiContextError::NotFound(m) => {
                api_err(StatusCode::NOT_FOUND, "NOT_FOUND", "ui.state.not_found", m, rid)
            }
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
        AiSessionError::Runtime(e) => match e {
            AiRuntimeError::NotFound(m) => {
                api_err(StatusCode::NOT_FOUND, "NOT_FOUND", "ui.state.not_found", m, rid)
            }
            AiRuntimeError::Forbidden(m) => api_err(
                StatusCode::FORBIDDEN,
                "FORBIDDEN",
                "auth.error.forbidden",
                m,
                rid,
            ),
            AiRuntimeError::OutboundDenied(m) => api_err(
                StatusCode::FORBIDDEN,
                "OUTBOUND_DENIED",
                "ai.error.outbound_denied",
                redact_secrets(&m),
                rid,
            ),
            AiRuntimeError::InvalidInput(m) => api_err(
                StatusCode::BAD_REQUEST,
                "INVALID_INPUT",
                "ui.state.error",
                m,
                rid,
            ),
            AiRuntimeError::CapabilityUnsupported(m) => api_err(
                StatusCode::UNPROCESSABLE_ENTITY,
                "CAPABILITY_UNSUPPORTED",
                "ui.state.error",
                m,
                rid,
            ),
            AiRuntimeError::ContextLimitExceeded {
                estimated_tokens,
                context_window_tokens,
                draft_text,
                run_uid,
            } => with_private_headers(
                (
                    StatusCode::UNPROCESSABLE_ENTITY,
                    Json(json!({
                        "error": {
                            "code": "CONTEXT_LIMIT_EXCEEDED",
                            "message_id": "ui.state.error",
                            "message": format!("estimated tokens ({estimated_tokens}) exceed context window ({context_window_tokens})"),
                            "request_id": rid,
                        },
                        "draft_text": draft_text,
                        "run_uid": run_uid,
                    })),
                )
                    .into_response(),
            ),
            AiRuntimeError::QuotaExceeded {
                model_uid,
                run_uid,
                draft_text,
                reason,
            } => with_private_headers(
                (
                    StatusCode::TOO_MANY_REQUESTS,
                    Json(json!({
                        "error": {
                            "code": "QUOTA_EXCEEDED",
                            "message_id": "ui.state.error",
                            "message": reason,
                            "request_id": rid,
                        },
                        "model_uid": model_uid,
                        "draft_text": draft_text,
                        "run_uid": run_uid,
                    })),
                )
                    .into_response(),
            ),
            AiRuntimeError::ConcurrencyLimit {
                active,
                max,
                run_uid,
                draft_text,
            } => with_private_headers(
                (
                    StatusCode::TOO_MANY_REQUESTS,
                    Json(json!({
                        "error": {
                            "code": "CONCURRENCY_LIMIT",
                            "message_id": "ui.state.error",
                            "message": format!("concurrency limit reached ({active}/{max})"),
                            "request_id": rid,
                        },
                        "draft_text": draft_text,
                        "run_uid": run_uid,
                    })),
                )
                    .into_response(),
            ),
            other => api_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "AI_RUNTIME_ERROR",
                "system.error.internal",
                redact_secrets(&other.to_string()),
                rid,
            ),
        },
        AiSessionError::Db(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "system.error.internal",
            redact_secrets(&e.to_string()),
            rid,
        ),
        AiSessionError::Sqlite(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "system.error.internal",
            redact_secrets(&e.to_string()),
            rid,
        ),
    }
}

async fn list_sessions(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Query(query): Query<ListSessionsQuery>,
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

    match services
        .ai_sessions
        .list_sessions(&active.user_uid, query.project_uid.as_deref())
        .await
    {
        Ok(sessions) => with_private_headers(
            (StatusCode::OK, Json(json!({ "sessions": sessions }))).into_response(),
        ),
        Err(e) => map_session_err(e, rid),
    }
}

async fn create_session(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<CreateAiSessionInput>,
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
        .ai_sessions
        .create_session(&active.user_uid, is_root, &rid, body)
        .await
    {
        Ok(session) => with_private_headers(
            (StatusCode::CREATED, Json(json!({ "session": session }))).into_response(),
        ),
        Err(e) => map_session_err(e, rid),
    }
}

async fn get_session(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(session_uid): Path<String>,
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

    match services
        .ai_sessions
        .get_session(&active.user_uid, &rid, &session_uid)
        .await
    {
        Ok(session) => with_private_headers(
            (StatusCode::OK, Json(json!({ "session": session }))).into_response(),
        ),
        Err(e) => map_session_err(e, rid),
    }
}

async fn update_session(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(session_uid): Path<String>,
    Json(body): Json<UpdateAiSessionInput>,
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
        .ai_sessions
        .update_session(&active.user_uid, is_root, &rid, &session_uid, body)
        .await
    {
        Ok(session) => with_private_headers(
            (StatusCode::OK, Json(json!({ "session": session }))).into_response(),
        ),
        Err(e) => map_session_err(e, rid),
    }
}

async fn delete_session(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(session_uid): Path<String>,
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

    match services
        .ai_sessions
        .delete_session(&active.user_uid, &rid, &session_uid)
        .await
    {
        Ok(()) => {
            with_private_headers((StatusCode::OK, Json(json!({ "deleted": true }))).into_response())
        }
        Err(e) => map_session_err(e, rid),
    }
}

async fn compute_disclosure(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(session_uid): Path<String>,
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
        .ai_sessions
        .compute_disclosure(&active.user_uid, is_root, &rid, &session_uid)
        .await
    {
        Ok(disclosure) => with_private_headers(
            (StatusCode::OK, Json(json!({ "disclosure": disclosure }))).into_response(),
        ),
        Err(e) => map_session_err(e, rid),
    }
}

async fn send_message(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(session_uid): Path<String>,
    Json(body): Json<SendMessageInput>,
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
    let req_loc = request_locale_header(&headers);
    let actor_loc = if active.locale.trim().is_empty() {
        None
    } else {
        Some(active.locale.as_str())
    };

    match services
        .ai_sessions
        .send_message(
            &active.user_uid,
            is_root,
            &rid,
            req_loc,
            actor_loc,
            &session_uid,
            body,
        )
        .await
    {
        Ok(res) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({
                    "user_message": res.user_message,
                    "assistant_message": res.assistant_message,
                    "run": res.run,
                    "disclosure": res.disclosure,
                    "partial_or_missing_notes": res.partial_or_missing_notes,
                })),
            )
                .into_response(),
        ),
        Err(e) => map_session_err(e, rid),
    }
}

async fn stop_session(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(session_uid): Path<String>,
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
        .ai_sessions
        .stop_session(&active.user_uid, is_root, &rid, &session_uid)
        .await
    {
        Ok(stopped) => with_private_headers(
            (StatusCode::OK, Json(json!({ "stopped": stopped }))).into_response(),
        ),
        Err(e) => map_session_err(e, rid),
    }
}

async fn continue_session(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(session_uid): Path<String>,
    body: Option<Json<ContinueSessionInput>>,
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
    let req_loc = request_locale_header(&headers);
    let actor_loc = if active.locale.trim().is_empty() {
        None
    } else {
        Some(active.locale.as_str())
    };
    let input = body.map(|Json(v)| v).unwrap_or_default();

    match services
        .ai_sessions
        .continue_session(
            &active.user_uid,
            is_root,
            &rid,
            req_loc,
            actor_loc,
            &session_uid,
            input,
        )
        .await
    {
        Ok(res) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({
                    "assistant_message": res.assistant_message,
                    "run": res.run,
                })),
            )
                .into_response(),
        ),
        Err(e) => map_session_err(e, rid),
    }
}

async fn get_reference_source(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((session_uid, ref_uid)): Path<(String, String)>,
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
        .ai_sessions
        .get_reference_source(&active.user_uid, is_root, &rid, &session_uid, &ref_uid)
        .await
    {
        Ok(source) => with_private_headers(
            (StatusCode::OK, Json(json!({ "source": source }))).into_response(),
        ),
        Err(e) => map_session_err(e, rid),
    }
}

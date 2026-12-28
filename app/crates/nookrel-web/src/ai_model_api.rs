//! Controlled Outbound Policy, AI Model Management, Credential Rotation & Purpose Routing HTTP API (T110).

use crate::auth_api::{AppServices, api_err, request_id, require_active_session, require_services};
use crate::{WebState, with_private_headers};
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{Extensions, HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post};
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use nookrel_adapters::ai_models::{
    AiModelError, CreateAiModelInput, CreateOutboundTargetInput, UpdateAiModelInput,
    UpsertRoutingInput,
};
use nookrel_adapters::ai_runtime::{
    AiRuntimeError, PreparedStreamRun, StreamEvent, StreamRunInput,
};
use nookrel_adapters::observability::redact_secrets;
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;

pub fn ai_model_routes() -> Router<WebState> {
    Router::new()
        .route(
            "/api/v1/ai/outbound-targets",
            get(list_outbound_targets).post(create_outbound_target),
        )
        .route(
            "/api/v1/ai/outbound-targets/{target_uid}",
            delete(revoke_outbound_target),
        )
        .route("/api/v1/ai/models", get(list_models).post(create_model))
        .route(
            "/api/v1/ai/models/{model_uid}",
            patch(update_model).delete(delete_model),
        )
        .route(
            "/api/v1/ai/models/{model_uid}/rotate-key",
            post(rotate_model_key),
        )
        .route(
            "/api/v1/ai/models/{model_uid}/validate-outbound",
            post(validate_outbound),
        )
        .route(
            "/api/v1/ai/models/{model_uid}/test-connection",
            post(test_model_connection),
        )
        .route("/api/v1/ai/models/{model_uid}/probe", post(probe_model))
        .route("/api/v1/ai/routing", get(list_routing).put(upsert_routing))
        .route("/api/v1/ai/routing/resolve", get(resolve_routing))
        .route("/api/v1/ai/runs/stream", post(stream_run))
        .route("/api/v1/ai/runs/{run_uid}/stop", post(stop_run))
        .route("/api/v1/ai/runs/{run_uid}/retry", post(retry_run))
        .route("/api/v1/ai/runs/{run_uid}", get(get_run))
        .route("/api/v1/ai/usage", get(get_usage))
}

#[derive(Debug, Deserialize)]
struct RotateKeyReq {
    api_key: String,
}

#[derive(Debug, Deserialize, Default)]
struct ValidateOutboundReq {
    #[serde(default)]
    url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ResolveRoutingQuery {
    #[serde(default = "default_purpose")]
    purpose: String,
    #[serde(default)]
    project_uid: Option<String>,
}

fn default_purpose() -> String {
    "chat".to_owned()
}

fn map_ai_err(err: AiModelError, rid: String) -> Response {
    match err {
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
        AiModelError::Conflict(m) => {
            api_err(StatusCode::CONFLICT, "CONFLICT", "ui.state.error", m, rid)
        }
        AiModelError::Credential(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "CREDENTIAL_ERROR",
            "system.error.internal",
            redact_secrets(&e.to_string()),
            rid,
        ),
        AiModelError::Db(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "system.error.internal",
            redact_secrets(&e.to_string()),
            rid,
        ),
        AiModelError::Sqlite(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "system.error.internal",
            redact_secrets(&e.to_string()),
            rid,
        ),
    }
}

async fn require_root_admin(
    state: &WebState,
    jar: &CookieJar,
    headers: &HeaderMap,
    extensions: &Extensions,
    require_csrf: bool,
    rid: &str,
) -> Result<(Arc<AppServices>, String), Response> {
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
    let is_admin =
        nookrel_adapters::authz::is_active_human_root_admin(&services.pool, &active.user_uid)
            .await
            .unwrap_or(false);
    if !is_admin {
        return Err(api_err(
            StatusCode::FORBIDDEN,
            "ADMIN_REQUIRED",
            "auth.error.forbidden",
            "root admin permission required",
            rid.to_owned(),
        ));
    }
    Ok((services, active.user_uid))
}

async fn list_outbound_targets(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
) -> Response {
    let rid = request_id(&headers);
    let (services, _actor) =
        match require_root_admin(&state, &jar, &headers, &extensions, false, &rid).await {
            Ok(v) => v,
            Err(r) => return r,
        };
    match services.ai_models.list_outbound_targets().await {
        Ok(targets) => with_private_headers(
            (StatusCode::OK, Json(json!({ "targets": targets }))).into_response(),
        ),
        Err(e) => map_ai_err(e, rid),
    }
}

async fn create_outbound_target(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<CreateOutboundTargetInput>,
) -> Response {
    let rid = request_id(&headers);
    let (services, actor_uid) =
        match require_root_admin(&state, &jar, &headers, &extensions, true, &rid).await {
            Ok(v) => v,
            Err(r) => return r,
        };
    match services
        .ai_models
        .create_outbound_target(&actor_uid, &rid, body)
        .await
    {
        Ok(target) => with_private_headers(
            (StatusCode::CREATED, Json(json!({ "target": target }))).into_response(),
        ),
        Err(e) => map_ai_err(e, rid),
    }
}

async fn revoke_outbound_target(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(target_uid): Path<String>,
) -> Response {
    let rid = request_id(&headers);
    let (services, actor_uid) =
        match require_root_admin(&state, &jar, &headers, &extensions, true, &rid).await {
            Ok(v) => v,
            Err(r) => return r,
        };
    match services
        .ai_models
        .revoke_outbound_target(&actor_uid, &rid, &target_uid)
        .await
    {
        Ok(target) => with_private_headers(
            (StatusCode::OK, Json(json!({ "target": target }))).into_response(),
        ),
        Err(e) => map_ai_err(e, rid),
    }
}

async fn list_models(
    State(state): State<WebState>,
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
    let is_admin =
        nookrel_adapters::authz::is_active_human_root_admin(&services.pool, &active.user_uid)
            .await
            .unwrap_or(false);
    match services
        .ai_models
        .list_models(&active.user_uid, is_admin)
        .await
    {
        Ok(models) => with_private_headers(
            (StatusCode::OK, Json(json!({ "models": models }))).into_response(),
        ),
        Err(e) => map_ai_err(e, rid),
    }
}

async fn create_model(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<CreateAiModelInput>,
) -> Response {
    let rid = request_id(&headers);
    let (services, actor_uid) =
        match require_root_admin(&state, &jar, &headers, &extensions, true, &rid).await {
            Ok(v) => v,
            Err(r) => return r,
        };
    match services
        .ai_models
        .create_model(&actor_uid, &rid, body)
        .await
    {
        Ok(model) => with_private_headers(
            (StatusCode::CREATED, Json(json!({ "model": model }))).into_response(),
        ),
        Err(e) => map_ai_err(e, rid),
    }
}

async fn update_model(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(model_uid): Path<String>,
    Json(body): Json<UpdateAiModelInput>,
) -> Response {
    let rid = request_id(&headers);
    let (services, actor_uid) =
        match require_root_admin(&state, &jar, &headers, &extensions, true, &rid).await {
            Ok(v) => v,
            Err(r) => return r,
        };
    match services
        .ai_models
        .update_model(&actor_uid, &rid, &model_uid, body)
        .await
    {
        Ok(model) => {
            with_private_headers((StatusCode::OK, Json(json!({ "model": model }))).into_response())
        }
        Err(e) => map_ai_err(e, rid),
    }
}

async fn delete_model(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(model_uid): Path<String>,
) -> Response {
    let rid = request_id(&headers);
    let (services, actor_uid) =
        match require_root_admin(&state, &jar, &headers, &extensions, true, &rid).await {
            Ok(v) => v,
            Err(r) => return r,
        };
    match services
        .ai_models
        .delete_model(&actor_uid, &rid, &model_uid)
        .await
    {
        Ok(()) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({ "ok": true, "model_uid": model_uid })),
            )
                .into_response(),
        ),
        Err(e) => map_ai_err(e, rid),
    }
}

async fn rotate_model_key(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(model_uid): Path<String>,
    Json(body): Json<RotateKeyReq>,
) -> Response {
    let rid = request_id(&headers);
    let (services, actor_uid) =
        match require_root_admin(&state, &jar, &headers, &extensions, true, &rid).await {
            Ok(v) => v,
            Err(r) => return r,
        };
    match services
        .ai_models
        .rotate_model_key(&actor_uid, &rid, &model_uid, &body.api_key)
        .await
    {
        Ok(model) => {
            with_private_headers((StatusCode::OK, Json(json!({ "model": model }))).into_response())
        }
        Err(e) => map_ai_err(e, rid),
    }
}

async fn validate_outbound(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(model_uid): Path<String>,
    body: Option<Json<ValidateOutboundReq>>,
) -> Response {
    let rid = request_id(&headers);
    let (services, actor_uid) =
        match require_root_admin(&state, &jar, &headers, &extensions, true, &rid).await {
            Ok(v) => v,
            Err(r) => return r,
        };
    let override_url = body.and_then(|Json(req)| req.url);
    match services
        .ai_models
        .validate_outbound(&actor_uid, &rid, &model_uid, override_url.as_deref())
        .await
    {
        Ok(res) => with_private_headers((StatusCode::OK, Json(res)).into_response()),
        Err(e) => map_ai_err(e, rid),
    }
}

async fn test_model_connection(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(model_uid): Path<String>,
) -> Response {
    let rid = request_id(&headers);
    let (services, actor_uid) =
        match require_root_admin(&state, &jar, &headers, &extensions, true, &rid).await {
            Ok(v) => v,
            Err(r) => return r,
        };
    match services
        .ai_models
        .test_connection(&actor_uid, &rid, &model_uid)
        .await
    {
        Ok(result) => with_private_headers(
            (StatusCode::OK, Json(json!({ "result": result }))).into_response(),
        ),
        Err(e) => map_ai_err(e, rid),
    }
}

async fn probe_model(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(model_uid): Path<String>,
) -> Response {
    let rid = request_id(&headers);
    let (services, actor_uid) =
        match require_root_admin(&state, &jar, &headers, &extensions, true, &rid).await {
            Ok(v) => v,
            Err(r) => return r,
        };
    match services
        .ai_models
        .probe_model(&actor_uid, &rid, &model_uid)
        .await
    {
        Ok((model, capabilities)) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({
                    "model": model,
                    "capabilities": capabilities
                })),
            )
                .into_response(),
        ),
        Err(e) => map_ai_err(e, rid),
    }
}

async fn list_routing(
    State(state): State<WebState>,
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
        .ai_models
        .list_routing_for_actor(&active.user_uid, is_root)
        .await
    {
        Ok(routes) => with_private_headers(
            (StatusCode::OK, Json(json!({ "routes": routes }))).into_response(),
        ),
        Err(e) => map_ai_err(e, rid),
    }
}

async fn upsert_routing(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<UpsertRoutingInput>,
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

    if body.scope_type.trim() == "project" {
        let proj = body.project_uid.trim();
        if !is_root {
            let is_proj_admin = services
                .ai_models
                .is_project_admin(&active.user_uid, proj)
                .await
                .unwrap_or(false);
            if !is_proj_admin {
                return api_err(
                    StatusCode::FORBIDDEN,
                    "ADMIN_REQUIRED",
                    "auth.error.forbidden",
                    "root admin or project admin permission required",
                    rid,
                );
            }
        }
    } else if !is_root {
        return api_err(
            StatusCode::FORBIDDEN,
            "ADMIN_REQUIRED",
            "auth.error.forbidden",
            "root admin permission required for global routing",
            rid,
        );
    }

    match services
        .ai_models
        .upsert_routing(&active.user_uid, &rid, body)
        .await
    {
        Ok(route) => {
            with_private_headers((StatusCode::OK, Json(json!({ "route": route }))).into_response())
        }
        Err(e) => map_ai_err(e, rid),
    }
}

async fn resolve_routing(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Query(query): Query<ResolveRoutingQuery>,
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
        .ai_models
        .resolve_routing(
            &active.user_uid,
            is_root,
            &query.purpose,
            query.project_uid.as_deref(),
        )
        .await
    {
        Ok(resolved) => with_private_headers(
            (StatusCode::OK, Json(json!({ "resolved": resolved }))).into_response(),
        ),
        Err(e) => map_ai_err(e, rid),
    }
}

fn map_runtime_err(err: AiRuntimeError, rid: String) -> Response {
    match err {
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
        AiRuntimeError::Conflict(m) => api_err(
            StatusCode::CONFLICT,
            "CONFLICT",
            "ui.state.error",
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
        AiRuntimeError::ModelDisabled {
            run_uid,
            draft_text,
            message,
        } => with_private_headers(
            (
                StatusCode::FORBIDDEN,
                Json(json!({
                    "code": "MODEL_DISABLED",
                    "message_id": "ai.error.model_disabled",
                    "message": message,
                    "request_id": rid,
                    "run_uid": run_uid,
                    "draft_text": draft_text,
                })),
            )
                .into_response(),
        ),
        AiRuntimeError::OutboundRejected {
            run_uid,
            draft_text,
            message,
        } => with_private_headers(
            (
                StatusCode::FORBIDDEN,
                Json(json!({
                    "code": "OUTBOUND_DENIED",
                    "message_id": "ai.error.outbound_denied",
                    "message": redact_secrets(&message),
                    "request_id": rid,
                    "run_uid": run_uid,
                    "draft_text": draft_text,
                })),
            )
                .into_response(),
        ),
        AiRuntimeError::InvalidInput(m) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "ui.state.error",
            m,
            rid,
        ),
        AiRuntimeError::CapabilityUnsupported(m) => api_err(
            StatusCode::BAD_REQUEST,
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
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "code": "CONTEXT_LIMIT_EXCEEDED",
                    "message_id": "ui.state.error",
                    "message": format!("estimated tokens ({estimated_tokens}) exceeds context window ({context_window_tokens})"),
                    "request_id": rid,
                    "run_uid": run_uid,
                    "draft_text": draft_text,
                    "estimated_tokens": estimated_tokens,
                    "context_window_tokens": context_window_tokens,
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
                    "code": "QUOTA_EXCEEDED",
                    "message_id": "ui.state.error",
                    "message": reason,
                    "request_id": rid,
                    "model_uid": model_uid,
                    "run_uid": run_uid,
                    "draft_text": draft_text,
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
                    "code": "CONCURRENCY_LIMIT",
                    "message_id": "ui.state.error",
                    "message": format!("concurrency limit reached ({active}/{max})"),
                    "request_id": rid,
                    "active_ai_streams": active,
                    "max_ai_streams": max,
                    "run_uid": run_uid,
                    "draft_text": draft_text,
                })),
            )
                .into_response(),
        ),
        AiRuntimeError::Model(e) => map_ai_err(e, rid),
        AiRuntimeError::Db(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "system.error.internal",
            redact_secrets(&e.to_string()),
            rid,
        ),
        AiRuntimeError::Sqlite(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "system.error.internal",
            redact_secrets(&e.to_string()),
            rid,
        ),
    }
}

fn format_sse_event(ev: &StreamEvent) -> String {
    match ev {
        StreamEvent::Started {
            run_uid,
            model_uid,
            output_locale,
        } => format!(
            "event: run_started\ndata: {}\n\n",
            json!({
                "run_uid": run_uid,
                "model_uid": model_uid,
                "output_locale": output_locale,
            })
        ),
        StreamEvent::Delta { text } => {
            format!("event: delta\ndata: {}\n\n", json!({ "text": text }))
        }
        StreamEvent::Finished { run, output } => format!(
            "event: done\ndata: {}\n\n",
            json!({
                "run": run,
                "output": output,
            })
        ),
    }
}

fn request_locale_header(headers: &HeaderMap) -> Option<&str> {
    headers
        .get("x-nookrel-locale")
        .or_else(|| headers.get(header::ACCEPT_LANGUAGE))
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

async fn stream_run(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<StreamRunInput>,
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
    let wants_sse = headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.to_ascii_lowercase().contains("text/event-stream"));
    let req_loc = request_locale_header(&headers);
    let actor_loc = if active.locale.trim().is_empty() {
        None
    } else {
        Some(active.locale.as_str())
    };

    let prepared = match services
        .ai_runtime
        .prepare_stream_run(&active.user_uid, is_root, &rid, req_loc, actor_loc, body)
        .await
    {
        Ok(p) => p,
        Err(e) => return map_runtime_err(e, rid),
    };

    if wants_sse {
        match prepared {
            PreparedStreamRun::IdempotentReplay(res) => {
                let mut payload = String::new();
                payload.push_str(&format_sse_event(&StreamEvent::Started {
                    run_uid: res.run.run_uid.clone(),
                    model_uid: res.run.model_uid.clone(),
                    output_locale: res.run.output_locale.clone(),
                }));
                for chunk in &res.chunks {
                    payload.push_str(&format_sse_event(&StreamEvent::Delta {
                        text: chunk.clone(),
                    }));
                }
                payload.push_str(&format_sse_event(&StreamEvent::Finished {
                    run: res.run,
                    output: res.output,
                }));
                let resp = Response::builder()
                    .status(StatusCode::OK)
                    .header(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")
                    .body(Body::from(payload))
                    .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
                with_private_headers(resp)
            }
            PreparedStreamRun::Ready(ready) => {
                let runtime = services.ai_runtime.clone();
                let runtime_cancel = services.ai_runtime.clone();
                let run_uid_for_cancel = ready.run_uid.clone();
                let actor_uid_for_cancel = active.user_uid.clone();
                let (ev_tx, mut ev_rx) = tokio::sync::mpsc::unbounded_channel::<StreamEvent>();
                let (out_tx, out_rx) = tokio::sync::mpsc::unbounded_channel::<
                    Result<String, std::convert::Infallible>,
                >();
                tokio::spawn(async move {
                    let _ = runtime.execute_stream_run(*ready, Some(ev_tx)).await;
                });
                tokio::spawn(async move {
                    loop {
                        tokio::select! {
                            biased;
                            ev_opt = ev_rx.recv() => {
                                let Some(ev) = ev_opt else {
                                    break;
                                };
                                if out_tx.send(Ok(format_sse_event(&ev))).is_err() {
                                    let _ = runtime_cancel
                                        .stop_run(&actor_uid_for_cancel, is_root, &run_uid_for_cancel)
                                        .await;
                                    break;
                                }
                            }
                            _ = out_tx.closed() => {
                                let _ = runtime_cancel
                                    .stop_run(&actor_uid_for_cancel, is_root, &run_uid_for_cancel)
                                    .await;
                                break;
                            }
                        }
                    }
                });
                let stream = tokio_stream::wrappers::UnboundedReceiverStream::new(out_rx);
                let resp = Response::builder()
                    .status(StatusCode::OK)
                    .header(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")
                    .body(Body::from_stream(stream))
                    .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
                with_private_headers(resp)
            }
        }
    } else {
        let result = match prepared {
            PreparedStreamRun::IdempotentReplay(res) => Ok(res),
            PreparedStreamRun::Ready(ready) => {
                services.ai_runtime.execute_stream_run(*ready, None).await
            }
        };
        match result {
            Ok(res) => with_private_headers(
                (
                    StatusCode::OK,
                    Json(json!({
                        "run": res.run,
                        "output": res.output,
                        "chunks": res.chunks,
                        "idempotent_replay": res.idempotent_replay,
                    })),
                )
                    .into_response(),
            ),
            Err(e) => map_runtime_err(e, rid),
        }
    }
}

async fn stop_run(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(run_uid): Path<String>,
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
        .ai_runtime
        .stop_run(&active.user_uid, is_root, &run_uid)
        .await
    {
        Ok(run) => {
            with_private_headers((StatusCode::OK, Json(json!({ "run": run }))).into_response())
        }
        Err(e) => map_runtime_err(e, rid),
    }
}

async fn retry_run(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(run_uid): Path<String>,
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
        .ai_runtime
        .retry_run(&active.user_uid, is_root, &rid, &run_uid)
        .await
    {
        Ok(res) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({
                    "run": res.run,
                    "output": res.output,
                    "chunks": res.chunks,
                })),
            )
                .into_response(),
        ),
        Err(e) => map_runtime_err(e, rid),
    }
}

async fn get_run(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(run_uid): Path<String>,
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
        .ai_runtime
        .get_run(&active.user_uid, is_root, &run_uid)
        .await
    {
        Ok(run) => {
            with_private_headers((StatusCode::OK, Json(json!({ "run": run }))).into_response())
        }
        Err(e) => map_runtime_err(e, rid),
    }
}

async fn get_usage(
    State(state): State<WebState>,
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
        .ai_runtime
        .get_usage(&active.user_uid, is_root)
        .await
    {
        Ok(report) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({
                    "usage": report,
                    "max_ai_streams": report.max_ai_streams,
                    "active_ai_streams": report.active_ai_streams,
                })),
            )
                .into_response(),
        ),
        Err(e) => map_runtime_err(e, rid),
    }
}

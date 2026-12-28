//! Unified AI Tool Catalog, Strict Type Constraints, 5-Category Authorization &
//! Prompt-Injection Defense HTTP API (T117).

use crate::auth_api::{api_err, request_id, require_active_session, require_services};
use crate::{WebState, with_private_headers};
use axum::extract::{Path, Query, State};
use axum::http::{Extensions, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use nookrel_adapters::ai_context::AiContextError;
use nookrel_adapters::ai_tools::{
    AiToolError, InvokeToolInput, ListToolCallsQueryInput, ToolChannel,
};
use nookrel_adapters::observability::redact_secrets;
use serde::Deserialize;
use serde_json::json;

pub fn ai_tools_routes() -> Router<WebState> {
    Router::new()
        .route(
            "/api/v1/projects/{project_uid}/ai/tools",
            get(list_project_ai_tools),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/tools/invoke",
            post(invoke_project_ai_tool),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/tool-calls",
            get(list_project_ai_tool_calls),
        )
}

#[derive(Debug, Default, Deserialize)]
struct CatalogQuery {
    #[serde(default)]
    channel: Option<String>,
}

fn map_tool_err(err: AiToolError, rid: String) -> Response {
    match err {
        AiToolError::NotFound(m) => api_err(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "ui.state.not_found",
            m,
            rid,
        ),
        AiToolError::InvalidArgs(detail) => with_private_headers(
            (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "code": "INVALID_TOOL_ARGS",
                    "message_id": "ui.state.error",
                    "message": redact_secrets(&detail.denial_reason),
                    "request_id": rid,
                    "denial_code": detail.denial_code,
                    "denial_reason": redact_secrets(&detail.denial_reason),
                    "call_uid": detail.call_uid,
                    "audit_request_id": detail.audit_request_id,
                    "tool_name": detail.tool_name,
                    "tool_category": detail.tool_category,
                    "channel": detail.channel,
                    "injection_detected": detail.injection_detected,
                    "injection_signals": detail.injection_signals,
                })),
            )
                .into_response(),
        ),
        AiToolError::Denied(detail) => with_private_headers(
            (
                StatusCode::FORBIDDEN,
                Json(json!({
                    "code": detail.denial_code,
                    "message_id": "auth.error.forbidden",
                    "message": redact_secrets(&detail.denial_reason),
                    "request_id": rid,
                    "denial_code": detail.denial_code,
                    "denial_reason": redact_secrets(&detail.denial_reason),
                    "call_uid": detail.call_uid,
                    "audit_request_id": detail.audit_request_id,
                    "tool_name": detail.tool_name,
                    "tool_category": detail.tool_category,
                    "channel": detail.channel,
                    "injection_detected": detail.injection_detected,
                    "injection_signals": detail.injection_signals,
                    "requires_change_plan": detail.requires_change_plan,
                    "requires_human_confirmation": detail.requires_human_confirmation,
                })),
            )
                .into_response(),
        ),
        AiToolError::Context(e) => match e {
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
                "OUTBOUND_DENIED",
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
        AiToolError::Db(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "system.error.internal",
            redact_secrets(&e.to_string()),
            rid,
        ),
        AiToolError::Sqlite(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "system.error.internal",
            redact_secrets(&e.to_string()),
            rid,
        ),
    }
}

async fn list_project_ai_tools(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
    Query(query): Query<CatalogQuery>,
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

    let channel = match query.channel.as_deref() {
        Some(raw) if !raw.trim().is_empty() => match ToolChannel::parse(raw) {
            Some(ch) => ch,
            None => {
                return api_err(
                    StatusCode::BAD_REQUEST,
                    "INVALID_INPUT",
                    "ui.state.error",
                    format!("unsupported tool channel: {raw}"),
                    rid,
                );
            }
        },
        _ => ToolChannel::BuiltinAi,
    };

    match services
        .ai_tools
        .list_catalog(&active.user_uid, is_root, &project_uid, channel)
        .await
    {
        Ok(catalog) => with_private_headers((StatusCode::OK, Json(catalog)).into_response()),
        Err(e) => map_tool_err(e, rid),
    }
}

async fn invoke_project_ai_tool(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<InvokeToolInput>,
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
        .ai_tools
        .invoke_tool(&active.user_uid, is_root, &rid, &project_uid, body)
        .await
    {
        Ok(res) => {
            let status = if res.decision == "requires_plan" {
                StatusCode::ACCEPTED
            } else {
                StatusCode::OK
            };
            with_private_headers((status, Json(res)).into_response())
        }
        Err(e) => map_tool_err(e, rid),
    }
}

async fn list_project_ai_tool_calls(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
    Query(query): Query<ListToolCallsQueryInput>,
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
        .ai_tools
        .list_tool_calls(&active.user_uid, is_root, &project_uid, query)
        .await
    {
        Ok(tool_calls) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({
                    "count": tool_calls.len(),
                    "tool_calls": tool_calls,
                })),
            )
                .into_response(),
        ),
        Err(e) => map_tool_err(e, rid),
    }
}

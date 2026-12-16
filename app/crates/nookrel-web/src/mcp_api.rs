//! Remote MCP Streamable HTTP Endpoint (`/mcp`) mounted on the SAME single-port Axum router
//! (T135, `rmcp = "=3.13.0"`, `app/docs/architecture/mcp.json`).
//!
//! Guarantees:
//! - Mounted directly at `/mcp` (`POST`, `GET`, `DELETE`) on the existing Axum router with zero
//!   second listening port (`second_listen_port: false`).
//! - Dedicated `TokenChannel::Mcp` Bearer authentication: missing, malformed, unknown, revoked, or
//!   expired tokens return `401` with RFC 9728
//!   `WWW-Authenticate: Bearer resource_metadata="<origin>/.well-known/oauth-protected-resource"`.
//!   Web session cookies, REST tokens, and model API keys return `403 CHANNEL_MISMATCH` with an
//!   append-only denied audit record.
//! - Protocol negotiation per `app/docs/architecture/mcp.json`: legacy `initialize` caps at
//!   `"2025-11-25"` and never advertises `"2026-07-28"`; `MCP-Protocol-Version: 2026-07-28` is
//!   honored via HTTP headers and per-request `_meta`.
//! - Live SSE streaming (`text/event-stream`, `event: message`) emits `notifications/progress`
//!   during `tools/call` when `_meta.progressToken` is supplied and supports concurrent
//!   `notifications/cancelled` cooperative cancellation.

use crate::auth_api::{AppServices, request_id, require_services};
use crate::rest_ext_api::{
    attach_standard_ext_headers, extract_bearer_token, extract_request_lang,
    has_web_session_cookie, set_header_str,
};
use crate::{PeerAddr, WebState, resolve_forwarded_proto};
use axum::body::Bytes;
use axum::extract::{ConnectInfo, State};
use axum::http::{Extensions, HeaderMap, StatusCode, header};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use nookrel_adapters::external_ops::{
    ExternalCaller, ExternalOpsError, ExternalOpsService, RateLimitStatus,
};
use nookrel_adapters::mcp_server::{
    McpHttpDispatch, McpProgressEvent, build_www_authenticate_header, validate_mcp_protocol_header,
};
use nookrel_adapters::observability::record_denied_audit;
use nookrel_contracts::Locale;
use nookrel_contracts::api::resolve_locale;
use serde_json::{Value, json};
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio_stream::wrappers::{ReceiverStream, UnboundedReceiverStream};

/// Mount `/mcp` (`POST`, `GET`, `DELETE`) on the single-port Axum router.
pub fn mcp_routes() -> Router<WebState> {
    let _ = core::any::type_name::<
        rmcp::transport::streamable_http_server::StreamableHttpServerConfig,
    >();
    Router::new().route("/mcp", post(mcp_post).get(mcp_get).delete(mcp_delete))
}

struct McpAgentAuth {
    caller: ExternalCaller,
    rate_limit: RateLimitStatus,
    request_id: String,
}

pub(crate) fn resolve_request_origin(
    state: &WebState,
    services: &AppServices,
    extensions: &Extensions,
    headers: &HeaderMap,
) -> String {
    if let Some(ref configured) = services.external_origin {
        let trimmed = configured.trim().trim_end_matches('/');
        if !trimmed.is_empty() {
            return trimmed.to_owned();
        }
    }
    let peer = extensions
        .get::<ConnectInfo<PeerAddr>>()
        .map(|ConnectInfo(PeerAddr(addr))| addr.ip())
        .or_else(|| {
            extensions
                .get::<ConnectInfo<SocketAddr>>()
                .map(|ConnectInfo(addr)| addr.ip())
        });
    let proto = resolve_forwarded_proto(headers, peer, &state.trusted_proxies);
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("localhost");
    format!("{proto}://{host}")
}

fn mcp_error_response(
    err: ExternalOpsError,
    locale: Locale,
    rid: &str,
    rate_limit: Option<RateLimitStatus>,
    www_authenticate: Option<&str>,
) -> Response {
    let effective_rl = match &err {
        ExternalOpsError::RateLimited {
            limit,
            reset_epoch_s,
            retry_after_secs,
        } => Some(RateLimitStatus {
            limit: *limit,
            remaining: 0,
            reset_epoch_s: *reset_epoch_s,
            retry_after_secs: *retry_after_secs,
        }),
        _ => rate_limit,
    };
    let (status_u16, payload) = err.to_api_payload(locale, rid);
    let status = StatusCode::from_u16(status_u16).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let mut resp = (status, Json(payload)).into_response();
    if status == StatusCode::UNAUTHORIZED
        && let Some(challenge) = www_authenticate
    {
        set_header_str(&mut resp, "www-authenticate", challenge);
    }
    attach_standard_ext_headers(resp, rid, locale, effective_rl)
}

async fn require_mcp_agent(
    state: &WebState,
    extensions: &Extensions,
    headers: &HeaderMap,
) -> Result<(Arc<AppServices>, McpAgentAuth), Response> {
    let rid = request_id(headers);
    let req_lang = extract_request_lang(headers);
    let fallback_locale = ExternalOpsService::resolve_ext_locale(req_lang.as_deref(), None);

    let services = match require_services(state, &rid) {
        Ok(s) => s,
        Err(_) => {
            return Err(mcp_error_response(
                ExternalOpsError::Internal("services unavailable".to_owned()),
                fallback_locale,
                &rid,
                None,
                None,
            ));
        }
    };

    let origin = resolve_request_origin(state, &services, extensions, headers);
    let www_auth = build_www_authenticate_header(&origin);

    let raw_token = match extract_bearer_token(headers) {
        Ok(Some(tok)) => tok,
        Ok(None) => {
            if has_web_session_cookie(headers) {
                let rid_audit = rid.clone();
                let _ = services
                    .pool
                    .write(move |conn| {
                        let _ = record_denied_audit(
                            conn,
                            &rid_audit,
                            "mcp_anonymous",
                            "mcp.auth_channel_mismatch",
                            "expected=mcp actual=web_session_cookie",
                        );
                        Ok(())
                    })
                    .await;
                return Err(mcp_error_response(
                    ExternalOpsError::ChannelMismatch {
                        expected: "mcp".to_owned(),
                        actual: "web_session".to_owned(),
                    },
                    fallback_locale,
                    &rid,
                    None,
                    None,
                ));
            }
            return Err(mcp_error_response(
                ExternalOpsError::Unauthorized("missing Authorization Bearer header".to_owned()),
                fallback_locale,
                &rid,
                None,
                Some(&www_auth),
            ));
        }
        Err(()) => {
            return Err(mcp_error_response(
                ExternalOpsError::Unauthorized(
                    "malformed Authorization header; expected Bearer token".to_owned(),
                ),
                fallback_locale,
                &rid,
                None,
                Some(&www_auth),
            ));
        }
    };

    let expected_audience = format!("{origin}/mcp");
    let caller = match services
        .mcp_server
        .authenticate_mcp_token(&raw_token, &expected_audience, req_lang.as_deref(), &rid, None)
        .await
    {
        Ok(c) => c,
        Err(e) => {
            return Err(mcp_error_response(
                e,
                fallback_locale,
                &rid,
                None,
                Some(&www_auth),
            ));
        }
    };

    let rate_limit = match services.external_ops.check_rate_limit(&caller, None) {
        Ok(rl) => rl,
        Err(e) => {
            return Err(mcp_error_response(
                e,
                caller.effective_locale,
                &rid,
                None,
                None,
            ));
        }
    };

    Ok((
        services,
        McpAgentAuth {
            caller,
            rate_limit,
            request_id: rid,
        },
    ))
}

fn header_trimmed(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn accepts_event_stream(headers: &HeaderMap) -> bool {
    headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|a| a.to_ascii_lowercase().contains("text/event-stream"))
}

fn attach_mcp_headers(
    mut resp: Response,
    rid: &str,
    locale: Locale,
    rate_limit: RateLimitStatus,
    protocol_version: &str,
    session_id: Option<&str>,
) -> Response {
    set_header_str(&mut resp, "mcp-protocol-version", protocol_version);
    if let Some(sid) = session_id {
        set_header_str(&mut resp, "mcp-session-id", sid);
    }
    attach_standard_ext_headers(resp, rid, locale, Some(rate_limit))
}

fn effective_response_locale(caller: &ExternalCaller, body: &Value) -> Locale {
    if let Some(meta_lang) = body
        .get("params")
        .and_then(|p| p.get("_meta"))
        .and_then(|m| m.get("locale"))
        .and_then(Value::as_str)
    {
        resolve_locale(Some(meta_lang), Some(caller.agent_locale))
    } else {
        caller.effective_locale
    }
}

/// `POST /mcp` — Streamable HTTP JSON-RPC 2.0 + live SSE progress streaming.
async fn mcp_post(
    State(state): State<WebState>,
    extensions: Extensions,
    headers: HeaderMap,
    raw_body: Bytes,
) -> Response {
    let (services, auth) = match require_mcp_agent(&state, &extensions, &headers).await {
        Ok(ok) => ok,
        Err(resp) => return resp,
    };

    let protocol_header = header_trimmed(&headers, "mcp-protocol-version");
    let validated_proto = match validate_mcp_protocol_header(protocol_header.as_deref()) {
        Ok(v) => v,
        Err(e) => {
            return mcp_error_response(
                e,
                auth.caller.effective_locale,
                &auth.request_id,
                Some(auth.rate_limit),
                None,
            );
        }
    };

    let body: Value = match serde_json::from_slice(&raw_body) {
        Ok(v) => v,
        Err(e) => {
            return mcp_error_response(
                ExternalOpsError::Validation(format!("invalid JSON-RPC body: {e}")),
                auth.caller.effective_locale,
                &auth.request_id,
                Some(auth.rate_limit),
                None,
            );
        }
    };

    let session_id = header_trimmed(&headers, "mcp-session-id");
    let method = body.get("method").and_then(Value::as_str).unwrap_or("");
    let resp_locale = effective_response_locale(&auth.caller, &body);

    // If a client supplies an `Mcp-Session-Id` on a non-initialize call, verify it is still active.
    if method != "initialize"
        && let Some(ref sid) = session_id
        && !services
            .mcp_server
            .validate_session(sid, &auth.caller.agent_uid)
    {
        return mcp_error_response(
            ExternalOpsError::NotFound("MCP session not found or closed".to_owned()),
            resp_locale,
            &auth.request_id,
            Some(auth.rate_limit),
            None,
        );
    }

    let progress_token = body
        .get("params")
        .and_then(|p| p.get("_meta"))
        .and_then(|m| m.get("progressToken"))
        .cloned();
    let wants_sse = accepts_event_stream(&headers);

    if wants_sse && method == "tools/call" && progress_token.is_some() {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<Result<Event, Infallible>>();
        let mcp_svc = services.mcp_server.clone();
        let caller = auth.caller.clone();
        let rid_task = auth.request_id.clone();
        let sid_task = session_id.clone();
        let proto_task = protocol_header.clone();
        let ptok = progress_token.unwrap_or(Value::Null);
        let tx_progress = tx.clone();
        let rpc_id_cancel = body.get("id").cloned().unwrap_or(Value::Null);
        let sess_key_cancel = sid_task
            .clone()
            .unwrap_or_else(|| caller.agent_uid.clone());
        let mcp_svc_cancel = mcp_svc.clone();

        tokio::spawn(async move {
            let dispatch = mcp_svc
                .handle_jsonrpc_message(
                    &caller,
                    &rid_task,
                    sid_task.as_deref(),
                    proto_task.as_deref(),
                    body,
                    move |ev: McpProgressEvent| {
                        if tx_progress.is_closed() {
                            mcp_svc_cancel.cancel_inflight(&sess_key_cancel, &rpc_id_cancel);
                            return;
                        }
                        let notif = json!({
                            "jsonrpc": "2.0",
                            "method": "notifications/progress",
                            "params": {
                                "progressToken": ptok,
                                "progress": ev.progress,
                                "total": ev.total,
                                "message": ev.message,
                            }
                        });
                        if let Ok(data) = serde_json::to_string(&notif)
                            && tx_progress
                                .send(Ok(Event::default().event("message").data(data)))
                                .is_err()
                        {
                            mcp_svc_cancel.cancel_inflight(&sess_key_cancel, &rpc_id_cancel);
                        }
                    },
                    None,
                )
                .await;

            match dispatch {
                McpHttpDispatch::Json { payload, .. } => {
                    if let Ok(data) = serde_json::to_string(&payload) {
                        let _ = tx.send(Ok(Event::default().event("message").data(data)));
                    }
                }
                McpHttpDispatch::BadRequest(err_payload) => {
                    if let Ok(data) = serde_json::to_string(&err_payload) {
                        let _ = tx.send(Ok(Event::default().event("message").data(data)));
                    }
                }
                McpHttpDispatch::Accepted { .. } => {}
            }
        });

        let mut resp = Sse::new(UnboundedReceiverStream::new(rx))
            .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
            .into_response();
        set_header_str(&mut resp, "x-accel-buffering", "no");
        return attach_mcp_headers(
            resp,
            &auth.request_id,
            resp_locale,
            auth.rate_limit,
            validated_proto,
            session_id.as_deref(),
        );
    }

    let dispatch = services
        .mcp_server
        .handle_jsonrpc_message(
            &auth.caller,
            &auth.request_id,
            session_id.as_deref(),
            protocol_header.as_deref(),
            body,
            |_| {},
            None,
        )
        .await;

    match dispatch {
        McpHttpDispatch::Json {
            payload,
            new_session_id,
            protocol_version,
        } => {
            let effective_sid = new_session_id.as_deref().or(session_id.as_deref());
            let resp = (StatusCode::OK, Json(payload)).into_response();
            attach_mcp_headers(
                resp,
                &auth.request_id,
                resp_locale,
                auth.rate_limit,
                &protocol_version,
                effective_sid,
            )
        }
        McpHttpDispatch::Accepted { protocol_version } => {
            let resp = StatusCode::ACCEPTED.into_response();
            attach_mcp_headers(
                resp,
                &auth.request_id,
                resp_locale,
                auth.rate_limit,
                &protocol_version,
                session_id.as_deref(),
            )
        }
        McpHttpDispatch::BadRequest(err_payload) => {
            let resp = (StatusCode::BAD_REQUEST, Json(err_payload)).into_response();
            attach_standard_ext_headers(
                resp,
                &auth.request_id,
                resp_locale,
                Some(auth.rate_limit),
            )
        }
    }
}

/// `GET /mcp` — Streamable HTTP optional SSE keepalive stream for active sessions.
async fn mcp_get(
    State(state): State<WebState>,
    extensions: Extensions,
    headers: HeaderMap,
) -> Response {
    let (services, auth) = match require_mcp_agent(&state, &extensions, &headers).await {
        Ok(ok) => ok,
        Err(resp) => return resp,
    };

    let protocol_header = header_trimmed(&headers, "mcp-protocol-version");
    let validated_proto = match validate_mcp_protocol_header(protocol_header.as_deref()) {
        Ok(v) => v,
        Err(e) => {
            return mcp_error_response(
                e,
                auth.caller.effective_locale,
                &auth.request_id,
                Some(auth.rate_limit),
                None,
            );
        }
    };

    let Some(sid) = header_trimmed(&headers, "mcp-session-id") else {
        let mut resp = StatusCode::METHOD_NOT_ALLOWED.into_response();
        set_header_str(&mut resp, "allow", "POST, DELETE");
        return attach_standard_ext_headers(
            resp,
            &auth.request_id,
            auth.caller.effective_locale,
            Some(auth.rate_limit),
        );
    };

    if !services
        .mcp_server
        .validate_session(&sid, &auth.caller.agent_uid)
    {
        return mcp_error_response(
            ExternalOpsError::NotFound("MCP session not found or closed".to_owned()),
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
            None,
        );
    }

    if !accepts_event_stream(&headers) {
        let mut resp = StatusCode::METHOD_NOT_ALLOWED.into_response();
        set_header_str(&mut resp, "allow", "POST, DELETE");
        return attach_standard_ext_headers(
            resp,
            &auth.request_id,
            auth.caller.effective_locale,
            Some(auth.rate_limit),
        );
    }

    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Event, Infallible>>(8);
    let mcp_svc = services.mcp_server.clone();
    let sid_task = sid.clone();
    let agent_uid = auth.caller.agent_uid.clone();

    tokio::spawn(async move {
        if tx
            .send(Ok(Event::default().comment("mcp-stream-ready")))
            .await
            .is_err()
        {
            return;
        }
        loop {
            tokio::select! {
                _ = tx.closed() => break,
                _ = tokio::time::sleep(Duration::from_millis(250)) => {
                    if !mcp_svc.validate_session(&sid_task, &agent_uid) {
                        break;
                    }
                }
            }
        }
    });

    let mut resp = Sse::new(ReceiverStream::new(rx))
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
        .into_response();
    set_header_str(&mut resp, "x-accel-buffering", "no");
    attach_mcp_headers(
        resp,
        &auth.request_id,
        auth.caller.effective_locale,
        auth.rate_limit,
        validated_proto,
        Some(&sid),
    )
}

/// `DELETE /mcp` — Explicitly close an active Streamable HTTP MCP session.
async fn mcp_delete(
    State(state): State<WebState>,
    extensions: Extensions,
    headers: HeaderMap,
) -> Response {
    let (services, auth) = match require_mcp_agent(&state, &extensions, &headers).await {
        Ok(ok) => ok,
        Err(resp) => return resp,
    };

    let Some(sid) = header_trimmed(&headers, "mcp-session-id") else {
        return mcp_error_response(
            ExternalOpsError::Validation("missing Mcp-Session-Id header".to_owned()),
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
            None,
        );
    };

    if services
        .mcp_server
        .close_session(&sid, &auth.caller.agent_uid)
    {
        let resp = StatusCode::NO_CONTENT.into_response();
        attach_standard_ext_headers(
            resp,
            &auth.request_id,
            auth.caller.effective_locale,
            Some(auth.rate_limit),
        )
    } else {
        mcp_error_response(
            ExternalOpsError::NotFound("MCP session not found".to_owned()),
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
            None,
        )
    }
}

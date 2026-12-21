//! Outbound Webhook Subscriptions, Delivery Queue / Dead-Letter / Resend,
//! and Signed Authorized Inbound Webhook Receiver HTTP API (T143, PRD 11.4).

use crate::auth_api::{
    api_err, effective_allowed_origin, now_ms, request_id, require_active_session, require_services,
};
use crate::{WebState, with_private_headers};
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{Extensions, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use nookrel_adapters::observability::redact_secrets;
use nookrel_adapters::webhooks::{
    CreateInboundSourceInput, CreateWebhookSubscriptionInput, WebhookError,
};
use serde::Deserialize;
use serde_json::json;

pub fn webhook_routes() -> Router<WebState> {
    Router::new()
        .route("/api/v1/webhooks", get(list_webhooks).post(create_webhook))
        .route("/api/v1/webhooks/deliveries", get(list_deliveries))
        .route("/api/v1/webhooks/process-retries", post(process_retries))
        .route(
            "/api/v1/webhooks/deliveries/{delivery_uid}/resend",
            post(resend_delivery),
        )
        .route(
            "/api/v1/webhooks/inbound/{source_uid}",
            post(receive_inbound_webhook),
        )
        .route("/api/v1/webhooks/{webhook_uid}", delete(delete_webhook))
        .route(
            "/api/v1/webhooks/{webhook_uid}/toggle",
            post(toggle_webhook),
        )
        .route(
            "/api/v1/webhooks/{webhook_uid}/test-dispatch",
            post(test_dispatch),
        )
        .route(
            "/api/v1/projects/{project_uid}/inbound-webhooks",
            get(list_inbound_webhooks).post(create_inbound_webhook),
        )
        .route(
            "/api/v1/projects/{project_uid}/inbound-webhooks/events",
            get(list_inbound_events_only),
        )
}

fn map_webhook_err(err: WebhookError, rid: String) -> Response {
    match err {
        WebhookError::InvalidInput(msg) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "ui.state.error",
            msg,
            rid,
        ),
        WebhookError::Forbidden(msg) => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            msg,
            rid,
        ),
        WebhookError::NotFound(msg) => api_err(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "ui.state.not_found",
            msg,
            rid,
        ),
        WebhookError::OutboundTargetBlocked(msg) => api_err(
            StatusCode::FORBIDDEN,
            "OUTBOUND_TARGET_BLOCKED",
            "settings.webhooks.error.target_blocked",
            msg,
            rid,
        ),
        WebhookError::OutboundRedirectBlocked(msg) => api_err(
            StatusCode::FORBIDDEN,
            "OUTBOUND_REDIRECT_BLOCKED",
            "settings.webhooks.error.redirect_blocked",
            msg,
            rid,
        ),
        WebhookError::TimestampExpired => api_err(
            StatusCode::UNAUTHORIZED,
            "WEBHOOK_TIMESTAMP_EXPIRED",
            "settings.webhooks.error.timestamp_expired",
            "webhook timestamp is missing or outside the 300-second replay window".to_owned(),
            rid,
        ),
        WebhookError::SignatureInvalid => api_err(
            StatusCode::UNAUTHORIZED,
            "WEBHOOK_SIGNATURE_INVALID",
            "settings.webhooks.error.signature_invalid",
            "webhook HMAC-SHA256 signature verification failed".to_owned(),
            rid,
        ),
        WebhookError::EventTypeDenied(etype) => api_err(
            StatusCode::FORBIDDEN,
            "WEBHOOK_EVENT_TYPE_DENIED",
            "auth.error.forbidden",
            format!("event_type '{etype}' is not allowed for this inbound source"),
            rid,
        ),
        WebhookError::InvalidState(msg) => api_err(
            StatusCode::CONFLICT,
            "INVALID_STATE",
            "ui.state.error",
            msg,
            rid,
        ),
        WebhookError::Credential(msg) | WebhookError::Db(msg) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL_ERROR",
            "system.error.internal",
            redact_secrets(&msg),
            rid,
        ),
    }
}

#[derive(Debug, Default, Deserialize)]
struct ToggleBody {
    #[serde(default)]
    enabled: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
struct DeliveriesQuery {
    #[serde(default)]
    webhook_uid: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Debug, Default, Deserialize)]
struct InboundListQuery {
    #[serde(default)]
    source_uid: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

async fn list_webhooks(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) = match require_active_session(
        &state,
        &svc,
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
    match svc.webhooks.list_subscriptions(&active.user_uid).await {
        Ok(webhooks) => with_private_headers(
            (StatusCode::OK, Json(json!({ "webhooks": webhooks }))).into_response(),
        ),
        Err(e) => map_webhook_err(e, rid),
    }
}

async fn create_webhook(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<CreateWebhookSubscriptionInput>,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(a) => a,
            Err(r) => return r,
        };
    match svc
        .webhooks
        .create_subscription(&active.user_uid, body, &rid, now_ms())
        .await
    {
        Ok(res) => with_private_headers((StatusCode::CREATED, Json(res)).into_response()),
        Err(e) => map_webhook_err(e, rid),
    }
}

async fn toggle_webhook(
    State(state): State<WebState>,
    Path(webhook_uid): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    body_bytes: Bytes,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(a) => a,
            Err(r) => return r,
        };
    let body: ToggleBody =
        if body_bytes.is_empty() || body_bytes.iter().all(u8::is_ascii_whitespace) {
            ToggleBody::default()
        } else {
            match serde_json::from_slice(&body_bytes) {
                Ok(v) => v,
                Err(e) => {
                    return api_err(
                        StatusCode::BAD_REQUEST,
                        "INVALID_INPUT",
                        "ui.state.error",
                        format!("invalid JSON body: {e}"),
                        rid,
                    );
                }
            }
        };
    match svc
        .webhooks
        .toggle_subscription(&active.user_uid, &webhook_uid, body.enabled, &rid, now_ms())
        .await
    {
        Ok(rec) => with_private_headers((StatusCode::OK, Json(rec)).into_response()),
        Err(e) => map_webhook_err(e, rid),
    }
}

async fn delete_webhook(
    State(state): State<WebState>,
    Path(webhook_uid): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(a) => a,
            Err(r) => return r,
        };
    match svc
        .webhooks
        .delete_subscription(&active.user_uid, &webhook_uid, &rid, now_ms())
        .await
    {
        Ok(()) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({ "deleted": true, "webhook_uid": webhook_uid })),
            )
                .into_response(),
        ),
        Err(e) => map_webhook_err(e, rid),
    }
}

async fn test_dispatch(
    State(state): State<WebState>,
    Path(webhook_uid): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(a) => a,
            Err(r) => return r,
        };
    match svc
        .webhooks
        .test_dispatch(&active.user_uid, &webhook_uid, &rid, now_ms())
        .await
    {
        Ok(delivery) => with_private_headers((StatusCode::OK, Json(delivery)).into_response()),
        Err(e) => map_webhook_err(e, rid),
    }
}

async fn list_deliveries(
    State(state): State<WebState>,
    Query(q): Query<DeliveriesQuery>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) = match require_active_session(
        &state,
        &svc,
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
    match svc
        .webhooks
        .list_deliveries(
            &active.user_uid,
            q.webhook_uid.as_deref(),
            q.status.as_deref(),
            q.limit,
        )
        .await
    {
        Ok(deliveries) => with_private_headers(
            (StatusCode::OK, Json(json!({ "deliveries": deliveries }))).into_response(),
        ),
        Err(e) => map_webhook_err(e, rid),
    }
}

async fn resend_delivery(
    State(state): State<WebState>,
    Path(delivery_uid): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(a) => a,
            Err(r) => return r,
        };
    match svc
        .webhooks
        .manual_resend(&active.user_uid, &delivery_uid, &rid, now_ms())
        .await
    {
        Ok(delivery) => with_private_headers((StatusCode::OK, Json(delivery)).into_response()),
        Err(e) => map_webhook_err(e, rid),
    }
}

async fn process_retries(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(a) => a,
            Err(r) => return r,
        };
    // Verify root_admin via list_subscriptions check before processing retries.
    if let Err(e) = svc.webhooks.list_subscriptions(&active.user_uid).await {
        return map_webhook_err(e, rid);
    }
    match svc.webhooks.process_due_retries(now_ms()).await {
        Ok(deliveries) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({
                    "processed": deliveries.len(),
                    "deliveries": deliveries,
                })),
            )
                .into_response(),
        ),
        Err(e) => map_webhook_err(e, rid),
    }
}

async fn list_inbound_webhooks(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
    Query(q): Query<InboundListQuery>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) = match require_active_session(
        &state,
        &svc,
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
    let sources = match svc
        .webhooks
        .list_inbound_sources(&active.user_uid, &project_uid)
        .await
    {
        Ok(v) => v,
        Err(e) => return map_webhook_err(e, rid),
    };
    let events = match svc
        .webhooks
        .list_inbound_events(
            &active.user_uid,
            &project_uid,
            q.source_uid.as_deref(),
            q.limit,
        )
        .await
    {
        Ok(v) => v,
        Err(e) => return map_webhook_err(e, rid),
    };
    with_private_headers(
        (
            StatusCode::OK,
            Json(json!({ "sources": sources, "events": events })),
        )
            .into_response(),
    )
}

async fn list_inbound_events_only(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
    Query(q): Query<InboundListQuery>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) = match require_active_session(
        &state,
        &svc,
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
    match svc
        .webhooks
        .list_inbound_events(
            &active.user_uid,
            &project_uid,
            q.source_uid.as_deref(),
            q.limit,
        )
        .await
    {
        Ok(events) => with_private_headers(
            (StatusCode::OK, Json(json!({ "events": events }))).into_response(),
        ),
        Err(e) => map_webhook_err(e, rid),
    }
}

async fn create_inbound_webhook(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<CreateInboundSourceInput>,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(a) => a,
            Err(r) => return r,
        };
    let origin = effective_allowed_origin(&state, &svc, &headers, &extensions);
    match svc
        .webhooks
        .create_inbound_source(
            &active.user_uid,
            &project_uid,
            body,
            &origin,
            &rid,
            now_ms(),
        )
        .await
    {
        Ok(res) => with_private_headers((StatusCode::CREATED, Json(res)).into_response()),
        Err(e) => map_webhook_err(e, rid),
    }
}

/// Signed public inbound webhook receiver (NO session cookie / CSRF; verifies HMAC-SHA256 + replay window).
async fn receive_inbound_webhook(
    State(state): State<WebState>,
    Path(source_uid): Path<String>,
    headers: HeaderMap,
    body_bytes: Bytes,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };

    let event_id = headers
        .get("x-nookrel-event-id")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .unwrap_or("");
    let ts_raw = headers
        .get("x-nookrel-timestamp")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .unwrap_or("");
    let sig_hdr = headers
        .get("x-nookrel-signature")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .unwrap_or("");

    let Ok(timestamp_secs) = ts_raw.parse::<i64>() else {
        return map_webhook_err(WebhookError::TimestampExpired, rid);
    };

    match svc
        .webhooks
        .receive_inbound_event(
            &source_uid,
            event_id,
            timestamp_secs,
            sig_hdr,
            &body_bytes,
            &rid,
            now_ms(),
        )
        .await
    {
        Ok(res) => {
            if !res.deduplicated {
                let _ = svc
                    .automations
                    .dispatch_project_event(
                        &res.inbound_event.project_uid,
                        "webhook_inbound",
                        &res.inbound_event.external_event_id,
                        None,
                        json!({
                            "inbound_event_uid": res.inbound_event.inbound_event_uid,
                            "source_uid": res.inbound_event.source_uid,
                            "event_type": res.inbound_event.event_type,
                            "external_event_id": res.inbound_event.external_event_id,
                        }),
                        &format!("webhook_inbound:{}", res.inbound_event.source_uid),
                        0,
                        now_ms(),
                    )
                    .await;
            }
            let status = if res.deduplicated {
                StatusCode::OK
            } else {
                StatusCode::CREATED
            };
            with_private_headers((status, Json(res)).into_response())
        }
        Err(e) => map_webhook_err(e, rid),
    }
}

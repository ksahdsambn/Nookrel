//! Axum SSE shared event stream (with commit cursor resume/resync, lag disconnect,
//! revocation stop, proxy-safe headers, and RAII active-connection counter)
//! plus in-app notification endpoints (T044+).

use crate::auth_api::{api_err, request_id, require_active_session, require_services};
use crate::{WebState, with_private_headers};
use axum::extract::{Path, Query, State};
use axum::http::{Extensions, HeaderMap, HeaderValue, StatusCode, header};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use nookrel_adapters::notifications::{
    NotificationError, NotificationService, NotifyInput, ReplayOutcome,
};
use serde::Deserialize;
use std::convert::Infallible;
use std::time::Duration;
use tokio::sync::broadcast::error::RecvError;
use tokio_stream::wrappers::ReceiverStream;

fn map_notif_err(e: &NotificationError, rid: String) -> Response {
    match e {
        NotificationError::NotFound => api_err(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "ui.state.not_found",
            e.to_string(),
            rid,
        ),
        NotificationError::Forbidden => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            e.to_string(),
            rid,
        ),
        NotificationError::InvalidInput(msg) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "auth.error.invalid_input",
            msg.clone(),
            rid,
        ),
        NotificationError::Db(msg) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL_ERROR",
            "system.error.internal",
            msg.clone(),
            rid,
        ),
    }
}

struct SseConnectionGuard {
    svc: NotificationService,
}

impl SseConnectionGuard {
    fn new(svc: NotificationService) -> Self {
        svc.inc_active_sse();
        Self { svc }
    }
}

impl Drop for SseConnectionGuard {
    fn drop(&mut self) {
        self.svc.dec_active_sse();
    }
}

#[derive(Debug, Deserialize)]
struct StreamQuery {
    cursor: Option<i64>,
    #[serde(default)]
    once: Option<bool>,
}

async fn event_stream(
    State(state): State<WebState>,
    Query(q): Query<StreamQuery>,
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

    // Parse cursor from query param or standard Last-Event-ID header.
    let header_cursor = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<i64>().ok());
    let requested_cursor = q.cursor.or(header_cursor);
    let start_cursor = requested_cursor.unwrap_or(0);
    let one_shot = q.once.unwrap_or(false);

    // Subscribe BEFORE replay so zero events are missed between replay and live stream!
    let mut rx = svc.notifications.subscribe();
    let replay = if let Some(c) = requested_cursor {
        svc.notifications
            .replay_from_cursor(&active.user_uid, c)
            .await
    } else {
        Ok(ReplayOutcome::Events(Vec::new()))
    };

    let (tx, mpsc_rx) = tokio::sync::mpsc::channel::<Result<Event, Infallible>>(32);
    let notif_svc = svc.notifications.clone();
    let actor_uid = active.user_uid.clone();
    let session_uid = active.session_uid.clone();

    tokio::spawn(async move {
        let _guard = SseConnectionGuard::new(notif_svc.clone());
        let mut last_sent_seq = start_cursor;

        match replay {
            Ok(ReplayOutcome::ResyncRequired { latest_seq }) => {
                let data = serde_json::json!({
                    "reason": "cursor_expired",
                    "latest_seq": latest_seq
                })
                .to_string();
                let _ = tx
                    .send(Ok(Event::default()
                        .id(latest_seq.to_string())
                        .event("resync")
                        .data(data)))
                    .await;
                last_sent_seq = latest_seq;
            }
            Ok(ReplayOutcome::Events(events)) => {
                for ev in events {
                    if ev.seq <= last_sent_seq {
                        continue;
                    }
                    let data = serde_json::json!({
                        "seq": ev.seq,
                        "event_uid": ev.event_uid,
                        "project_uid": ev.project_uid,
                        "topic": ev.topic,
                        "payload": serde_json::from_str::<serde_json::Value>(&ev.payload_json).unwrap_or(serde_json::Value::Null),
                        "created_at_ms": ev.created_at_ms
                    })
                    .to_string();
                    if tx
                        .send(Ok(Event::default()
                            .id(ev.seq.to_string())
                            .event(ev.topic)
                            .data(data)))
                        .await
                        .is_err()
                    {
                        return;
                    }
                    last_sent_seq = ev.seq;
                }
            }
            Err(_) => {
                return;
            }
        }

        // Send initial ready marker with current cursor
        let latest = notif_svc.latest_seq().await.unwrap_or(last_sent_seq);
        if tx
            .send(Ok(Event::default()
                .id(latest.to_string())
                .event("connected")
                .data(serde_json::json!({ "cursor": latest }).to_string())))
            .await
            .is_err()
        {
            return;
        }
        if one_shot {
            return;
        }

        loop {
            tokio::select! {
                _ = tx.closed() => {
                    // Client disconnected / left page -> drop guard immediately!
                    break;
                }
                msg = rx.recv() => {
                    match msg {
                        Ok(ev) => {
                            if ev.seq <= last_sent_seq {
                                continue;
                            }
                            match notif_svc.can_user_receive_event(&actor_uid, &session_uid, &ev).await {
                                Ok((false, _)) => {
                                    // Session revoked or user disabled -> notify and terminate stream!
                                    let _ = tx.send(Ok(Event::default().event("revoked").data("{\"reason\":\"session_revoked\"}"))).await;
                                    break;
                                }
                                Ok((true, false)) => {
                                    // Unauthorized for this event/project -> skip silently (zero leak!)
                                    continue;
                                }
                                Ok((true, true)) => {
                                    let data = serde_json::json!({
                                        "seq": ev.seq,
                                        "event_uid": ev.event_uid,
                                        "project_uid": ev.project_uid,
                                        "topic": ev.topic,
                                        "payload": serde_json::from_str::<serde_json::Value>(&ev.payload_json).unwrap_or(serde_json::Value::Null),
                                        "created_at_ms": ev.created_at_ms
                                    })
                                    .to_string();
                                    if tx.send(Ok(Event::default().id(ev.seq.to_string()).event(ev.topic).data(data))).await.is_err() {
                                        break;
                                    }
                                    last_sent_seq = ev.seq;
                                }
                                Err(_) => break,
                            }
                        }
                        Err(RecvError::Lagged(skipped)) => {
                            // Slow consumer fell behind bounded buffer -> send resync & disconnect cleanly!
                            let latest = notif_svc.latest_seq().await.unwrap_or(last_sent_seq);
                            let data = serde_json::json!({
                                "reason": "slow_consumer_lagged",
                                "skipped": skipped,
                                "latest_seq": latest
                            })
                            .to_string();
                            let _ = tx.send(Ok(Event::default().id(latest.to_string()).event("resync").data(data))).await;
                            break;
                        }
                        Err(RecvError::Closed) => break,
                    }
                }
            }
        }
    });

    let stream = ReceiverStream::new(mpsc_rx);
    let mut resp = Sse::new(stream)
        .keep_alive(
            KeepAlive::new()
                .interval(Duration::from_secs(15))
                .text("keepalive"),
        )
        .into_response();
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-cache, no-transform"),
    );
    resp.headers_mut().insert(
        header::HeaderName::from_static("x-accel-buffering"),
        HeaderValue::from_static("no"),
    );
    resp
}

async fn event_metrics(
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
    let (_active, _, _) = match require_active_session(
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
    let latest_seq = svc.notifications.latest_seq().await.unwrap_or(0);
    let active_sse = svc.notifications.active_sse_count();
    with_private_headers(
        (
            StatusCode::OK,
            Json(serde_json::json!({
                "active_sse_connections": active_sse,
                "latest_seq": latest_seq
            })),
        )
            .into_response(),
    )
}

async fn list_notifications(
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
    match svc.notifications.list_inbox(&active.user_uid).await {
        Ok(inbox) => with_private_headers((StatusCode::OK, Json(inbox)).into_response()),
        Err(e) => map_notif_err(&e, rid),
    }
}

async fn mark_notification_read(
    State(state): State<WebState>,
    Path(notif_uid): Path<String>,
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
        .notifications
        .mark_read(&active.user_uid, &notif_uid)
        .await
    {
        Ok(()) => with_private_headers(
            (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response(),
        ),
        Err(e) => map_notif_err(&e, rid),
    }
}

async fn mark_all_notifications_read(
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
    match svc.notifications.mark_all_read(&active.user_uid).await {
        Ok(count) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "marked_count": count })),
            )
                .into_response(),
        ),
        Err(e) => map_notif_err(&e, rid),
    }
}

#[derive(Debug, Deserialize)]
struct UpdatePrefsBody {
    muted: bool,
    email_enabled: bool,
}

async fn update_notification_prefs(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<UpdatePrefsBody>,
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
        .notifications
        .update_prefs(active.user_id, body.muted, body.email_enabled)
        .await
    {
        Ok(prefs) => with_private_headers((StatusCode::OK, Json(prefs)).into_response()),
        Err(e) => map_notif_err(&e, rid),
    }
}

#[derive(Debug, Deserialize)]
struct TakeoverNotifyBody {
    project_uid: String,
    recipient_uid: String,
    resource_type: String,
    resource_uid: String,
    title: String,
}

async fn trigger_takeover_notification(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<TakeoverNotifyBody>,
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
        .notifications
        .notify(NotifyInput {
            recipient_uid: body.recipient_uid,
            project_uid: Some(body.project_uid),
            kind: "takeover".to_owned(),
            resource_type: body.resource_type,
            resource_uid: body.resource_uid,
            actor_uid: active.user_uid,
            title: body.title,
            detail: "edit_takeover".to_owned(),
        })
        .await
    {
        Ok(rec) => with_private_headers((StatusCode::OK, Json(rec)).into_response()),
        Err(e) => map_notif_err(&e, rid),
    }
}

#[derive(Debug, Deserialize, Default)]
struct DueRemindersBody {
    through_date: Option<String>,
}

async fn dispatch_due_reminders(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<DueRemindersBody>,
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
        .notifications
        .dispatch_due_reminders(&project_uid, &active.user_uid, body.through_date)
        .await
    {
        Ok(sent) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "sent_count": sent })),
            )
                .into_response(),
        ),
        Err(e) => map_notif_err(&e, rid),
    }
}

pub fn events_routes() -> Router<WebState> {
    Router::new()
        .route("/api/v1/events/stream", get(event_stream))
        .route("/api/v1/events/metrics", get(event_metrics))
        .route("/api/v1/notifications", get(list_notifications))
        .route(
            "/api/v1/notifications/{notif_uid}/read",
            post(mark_notification_read),
        )
        .route(
            "/api/v1/notifications/read-all",
            post(mark_all_notifications_read),
        )
        .route(
            "/api/v1/notifications/prefs",
            post(update_notification_prefs),
        )
        .route(
            "/api/v1/notifications/takeover",
            post(trigger_takeover_notification),
        )
        .route(
            "/api/v1/projects/{project_uid}/notifications/due-reminders",
            post(dispatch_due_reminders),
        )
}

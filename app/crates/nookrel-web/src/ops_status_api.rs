//! Admin Runtime Status, Tiered Alerts, Sanitized Log/Trace Ring,
//! Multi-Dimensional Security Audit Query, and Degraded-Compute Control API (T151).
//!
//! All endpoints strictly require an active human `root_admin` session (non-admin -> 403).

use crate::auth_api::{api_err, now_ms, request_id, require_active_session, require_services};
use crate::{WebState, with_private_headers};
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{Extensions, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use nookrel_adapters::observability::{
    AuditQueryFilter, LogQueryFilter, OpsStatusError, redact_secrets,
};
use nookrel_contracts::ops::{SetDegradedModeRequest, SimulateAnomalyRequest};
use serde::Deserialize;
use serde_json::json;

pub fn ops_status_routes() -> Router<WebState> {
    Router::new()
        .route("/api/v1/admin/status", get(get_runtime_status))
        .route(
            "/api/v1/admin/status/degraded-mode",
            post(set_degraded_mode),
        )
        .route(
            "/api/v1/admin/status/simulate-anomaly",
            post(simulate_anomaly),
        )
        .route("/api/v1/admin/alerts/{alert_id}/ack", post(ack_alert))
        .route("/api/v1/admin/logs", get(query_sanitized_logs))
        .route("/api/v1/admin/audit", get(query_security_audit))
}

fn map_ops_err(err: OpsStatusError, rid: String) -> Response {
    match err {
        OpsStatusError::Forbidden(msg) => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            msg,
            rid,
        ),
        OpsStatusError::InvalidInput(msg) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "ui.state.error",
            msg,
            rid,
        ),
        OpsStatusError::NotFound(msg) => api_err(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "ui.state.not_found",
            msg,
            rid,
        ),
        OpsStatusError::Db(msg) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL_ERROR",
            "system.error.internal",
            redact_secrets(&msg),
            rid,
        ),
    }
}

fn parse_optional_json<T: Default + serde::de::DeserializeOwned>(
    bytes: &Bytes,
    rid: &str,
) -> Result<T, Response> {
    if bytes.is_empty() || bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(T::default());
    }
    serde_json::from_slice(bytes).map_err(|e| {
        api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "ui.state.error",
            format!("invalid JSON body: {e}"),
            rid.to_owned(),
        )
    })
}

#[derive(Debug, Default, Deserialize)]
struct LogsQueryParams {
    #[serde(default)]
    request_id: Option<String>,
    #[serde(default)]
    level: Option<String>,
    #[serde(default)]
    component: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Debug, Default, Deserialize)]
struct AuditQueryParams {
    #[serde(default)]
    actor_uid: Option<String>,
    #[serde(default)]
    agent_id: Option<String>,
    #[serde(default)]
    project_uid: Option<String>,
    #[serde(default)]
    action: Option<String>,
    #[serde(default)]
    request_id: Option<String>,
    #[serde(default)]
    from_ms: Option<i64>,
    #[serde(default)]
    to_ms: Option<i64>,
    #[serde(default)]
    limit: Option<usize>,
    #[serde(default)]
    cursor: Option<i64>,
}

async fn get_runtime_status(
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
    match svc
        .ops_status
        .get_runtime_status(&active.user_uid, &rid, now_ms())
        .await
    {
        Ok(status) => with_private_headers((StatusCode::OK, Json(status)).into_response()),
        Err(e) => map_ops_err(e, rid),
    }
}

async fn set_degraded_mode(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    body: Bytes,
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
    if let Err(e) = svc
        .ops_status
        .ensure_root_admin(&active.user_uid, "ops.degraded_mode", &rid)
        .await
    {
        return map_ops_err(e, rid);
    }
    let req: SetDegradedModeRequest = match parse_optional_json(&body, &rid) {
        Ok(v) => v,
        Err(r) => return r,
    };
    match svc
        .ops_status
        .set_degraded_mode(&active.user_uid, req, &rid, now_ms())
        .await
    {
        Ok(res) => with_private_headers((StatusCode::OK, Json(res)).into_response()),
        Err(e) => map_ops_err(e, rid),
    }
}

async fn simulate_anomaly(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let rid = request_id(&headers);
    if !state.allow_test_fault_injection {
        return api_err(
            StatusCode::FORBIDDEN,
            "TEST_HOOK_DISABLED",
            "auth.error.forbidden",
            "anomaly simulation endpoint is disabled in production",
            rid,
        );
    }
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
    if let Err(e) = svc
        .ops_status
        .ensure_root_admin(&active.user_uid, "ops.simulate_anomaly", &rid)
        .await
    {
        return map_ops_err(e, rid);
    }
    let req: SimulateAnomalyRequest = match parse_optional_json(&body, &rid) {
        Ok(v) => v,
        Err(r) => return r,
    };
    match svc
        .ops_status
        .simulate_anomaly(&active.user_uid, req, &rid, now_ms())
        .await
    {
        Ok(res) => with_private_headers((StatusCode::OK, Json(res)).into_response()),
        Err(e) => map_ops_err(e, rid),
    }
}

async fn ack_alert(
    State(state): State<WebState>,
    Path(alert_id): Path<String>,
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
        .ops_status
        .ack_alert(&active.user_uid, &alert_id, &rid, now_ms())
        .await
    {
        Ok(id) => with_private_headers(
            (StatusCode::OK, Json(json!({ "ok": true, "alert_id": id }))).into_response(),
        ),
        Err(e) => map_ops_err(e, rid),
    }
}

async fn query_sanitized_logs(
    State(state): State<WebState>,
    Query(q): Query<LogsQueryParams>,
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
    let filter = LogQueryFilter {
        request_id: q.request_id,
        level: q.level,
        component: q.component,
        limit: q.limit.unwrap_or(50),
    };
    match svc
        .ops_status
        .query_logs(&active.user_uid, filter, &rid)
        .await
    {
        Ok(res) => with_private_headers((StatusCode::OK, Json(res)).into_response()),
        Err(e) => map_ops_err(e, rid),
    }
}

async fn query_security_audit(
    State(state): State<WebState>,
    Query(q): Query<AuditQueryParams>,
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
    let filter = AuditQueryFilter {
        actor_uid: q.actor_uid,
        agent_id: q.agent_id,
        project_uid: q.project_uid,
        action: q.action,
        request_id: q.request_id,
        from_ms: q.from_ms,
        to_ms: q.to_ms,
        limit: q.limit.unwrap_or(50),
        cursor: q.cursor,
    };
    match svc
        .ops_status
        .query_audit(&active.user_uid, filter, &rid)
        .await
    {
        Ok(res) => with_private_headers((StatusCode::OK, Json(res)).into_response()),
        Err(e) => map_ops_err(e, rid),
    }
}

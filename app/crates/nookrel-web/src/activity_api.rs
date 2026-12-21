//! HTTP routes for global & project Activity feed and root_admin-only Security Audit UI (T046+).

use crate::auth_api::{api_err, request_id, require_active_session, require_services};
use crate::{WebState, with_private_headers};
use axum::extract::{Path, Query, State};
use axum::http::{Extensions, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use nookrel_adapters::activity::{ActivityError, ActivityQuery, AuditQuery};

fn map_act_err(e: &ActivityError, rid: String) -> Response {
    match e {
        ActivityError::NotFound => api_err(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "ui.state.not_found",
            e.to_string(),
            rid,
        ),
        ActivityError::Forbidden => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            e.to_string(),
            rid,
        ),
        ActivityError::InvalidInput(msg) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "auth.error.invalid_input",
            msg.clone(),
            rid,
        ),
        ActivityError::Db(msg) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL_ERROR",
            "system.error.internal",
            msg.clone(),
            rid,
        ),
    }
}

async fn list_global_activity(
    State(state): State<WebState>,
    Query(q): Query<ActivityQuery>,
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
    match svc.activity.list_activity(&active.user_uid, q).await {
        Ok(items) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "activities": items })),
            )
                .into_response(),
        ),
        Err(e) => map_act_err(&e, rid),
    }
}

async fn list_project_activity(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
    Query(mut q): Query<ActivityQuery>,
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
    q.project_uid = Some(project_uid);
    match svc.activity.list_activity(&active.user_uid, q).await {
        Ok(items) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "activities": items })),
            )
                .into_response(),
        ),
        Err(e) => map_act_err(&e, rid),
    }
}

async fn list_security_audit(
    State(state): State<WebState>,
    Query(q): Query<AuditQuery>,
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
    let is_root_admin = svc
        .sessions
        .get_user_profile_summary(active.user_id)
        .await
        .ok()
        .flatten()
        .is_some_and(|p| p.team_role == "root_admin");
    match svc.activity.list_security_audit(is_root_admin, q).await {
        Ok(logs) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "audit_logs": logs })),
            )
                .into_response(),
        ),
        Err(e) => map_act_err(&e, rid),
    }
}

pub fn activity_routes() -> Router<WebState> {
    Router::new()
        .route("/api/v1/activity", get(list_global_activity))
        .route(
            "/api/v1/projects/{project_uid}/activity",
            get(list_project_activity),
        )
        .route("/api/v1/security/audit", get(list_security_audit))
}

//! Personal workspace ("我自己") HTTP API routes (T047).

use crate::auth_api::{api_err, now_ms, request_id, require_active_session, require_services};
use crate::{WebState, with_private_headers};
use axum::extract::{Query, State};
use axum::http::{Extensions, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use serde::Deserialize;

#[derive(Debug, Default, Deserialize)]
struct MineQuery {
    due_soon_days: Option<i64>,
}

async fn get_mine(
    State(state): State<WebState>,
    Query(q): Query<MineQuery>,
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
    let due_soon_days = q.due_soon_days.unwrap_or(7);
    match svc
        .mine
        .get_workspace(active.user_id, &active.user_uid, due_soon_days, now_ms())
        .await
    {
        Ok(ws) => with_private_headers((StatusCode::OK, Json(ws)).into_response()),
        Err(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "MINE_ERROR",
            "system.error.internal",
            e.to_string(),
            rid,
        ),
    }
}

pub fn mine_routes() -> Router<WebState> {
    Router::new().route("/api/v1/mine", get(get_mine))
}

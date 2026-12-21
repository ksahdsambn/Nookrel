//! HTTP routes for global & project Progress (PRD 5.2) and manual health/progress metadata (T045+).

use crate::auth_api::{api_err, request_id, require_active_session, require_services};
use crate::{WebState, with_private_headers};
use axum::extract::{Path, Query, State};
use axum::http::{Extensions, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use nookrel_adapters::progress::{ProgressError, ProgressQuery};
use serde::Deserialize;

fn map_progress_err(e: &ProgressError, rid: String) -> Response {
    match e {
        ProgressError::NotFound => api_err(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "ui.state.not_found",
            e.to_string(),
            rid,
        ),
        ProgressError::Forbidden => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            e.to_string(),
            rid,
        ),
        ProgressError::ArchivedReadOnly => api_err(
            StatusCode::CONFLICT,
            "ARCHIVED_READ_ONLY",
            "ui.state.readonly",
            e.to_string(),
            rid,
        ),
        ProgressError::InvalidInput(msg) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "auth.error.invalid_input",
            msg.clone(),
            rid,
        ),
        ProgressError::Db(msg) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL_ERROR",
            "system.error.internal",
            msg.clone(),
            rid,
        ),
    }
}

async fn global_progress(
    State(state): State<WebState>,
    Query(q): Query<ProgressQuery>,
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
    match svc.progress.compute_report(&active.user_uid, q).await {
        Ok(rep) => with_private_headers((StatusCode::OK, Json(rep)).into_response()),
        Err(e) => map_progress_err(&e, rid),
    }
}

async fn project_progress(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
    Query(mut q): Query<ProgressQuery>,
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
    match svc.progress.compute_report(&active.user_uid, q).await {
        Ok(rep) => with_private_headers((StatusCode::OK, Json(rep)).into_response()),
        Err(e) => map_progress_err(&e, rid),
    }
}

fn deserialize_opt_nullable_i64<'de, D>(deserializer: D) -> Result<Option<Option<i64>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Some(Option::<i64>::deserialize(deserializer)?))
}

#[derive(Debug, Deserialize)]
struct UpdateProgressMetaBody {
    health_status: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_nullable_i64")]
    manual_progress: Option<Option<i64>>,
    manual_progress_note: Option<String>,
}

async fn update_project_progress_meta(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<UpdateProgressMetaBody>,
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
        .progress
        .update_project_meta(
            &project_uid,
            &active.user_uid,
            body.health_status,
            body.manual_progress,
            body.manual_progress_note,
        )
        .await
    {
        Ok(()) => with_private_headers(
            (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response(),
        ),
        Err(e) => map_progress_err(&e, rid),
    }
}

pub fn progress_routes() -> Router<WebState> {
    Router::new()
        .route("/api/v1/progress", get(global_progress))
        .route(
            "/api/v1/projects/{project_uid}/progress",
            get(project_progress),
        )
        .route(
            "/api/v1/projects/{project_uid}/progress/meta",
            post(update_project_progress_meta),
        )
}

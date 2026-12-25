//! AI Conditional Table Query, Deterministic Engine-Computed Aggregation,
//! Frozen-Target Batch Update, Manual-Value Protection, Per-Row Error CSV Export
//! & Failed-Rows-Only Retry HTTP API (T125).

use crate::auth_api::{api_err, request_id, require_active_session, require_services};
use crate::{WebState, with_private_headers};
use axum::extract::{Path, State};
use axum::http::{Extensions, HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use nookrel_adapters::ai_table_ops::{
    AiTableOpsError, AiTableQueryInput, CommitAiBatchUpdateInput, PreviewAiBatchUpdateInput,
    RetryAiBatchInput,
};
use nookrel_adapters::observability::redact_secrets;
use nookrel_adapters::table_views::TableViewError;
use serde_json::json;

pub fn ai_table_ops_routes() -> Router<WebState> {
    Router::new()
        .route(
            "/api/v1/projects/{project_uid}/ai/tables/{table_uid}/query",
            post(ai_query_and_aggregate),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/tables/{table_uid}/batch-update/preview",
            post(preview_ai_batch_update),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/tables/{table_uid}/batch-update/{batch_uid}",
            get(get_ai_batch),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/tables/{table_uid}/batch-update/{batch_uid}/commit",
            post(commit_ai_batch_update),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/tables/{table_uid}/batch-update/{batch_uid}/retry-failed",
            post(retry_failed_ai_batch_rows),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/tables/{table_uid}/batch-update/{batch_uid}/errors.csv",
            get(export_ai_batch_errors_csv),
        )
}

fn header_idempotency_key(headers: &HeaderMap) -> Option<String> {
    headers
        .get("idempotency-key")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

pub(crate) fn map_table_ops_err(err: AiTableOpsError, rid: String) -> Response {
    match err {
        AiTableOpsError::Forbidden(m) => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            m,
            rid,
        ),
        AiTableOpsError::NotFound(m) => api_err(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "ui.state.not_found",
            m,
            rid,
        ),
        AiTableOpsError::InvalidInput(m) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "ui.state.error",
            m,
            rid,
        ),
        AiTableOpsError::Conflict(m) => {
            api_err(StatusCode::CONFLICT, "CONFLICT", "ui.state.error", m, rid)
        }
        AiTableOpsError::ChangePlan(e) => crate::ai_change_plans_api::map_plan_err(e, rid),
        AiTableOpsError::Table(e) => api_err(
            StatusCode::BAD_REQUEST,
            "TABLE_ERROR",
            "ui.state.error",
            redact_secrets(&e.to_string()),
            rid,
        ),
        AiTableOpsError::View(e) => match e {
            TableViewError::Forbidden(m) => api_err(
                StatusCode::FORBIDDEN,
                "FORBIDDEN",
                "auth.error.forbidden",
                m,
                rid,
            ),
            TableViewError::NotFound(m) => api_err(
                StatusCode::NOT_FOUND,
                "NOT_FOUND",
                "ui.state.not_found",
                m,
                rid,
            ),
            TableViewError::Conflict(m) => {
                api_err(StatusCode::CONFLICT, "CONFLICT", "ui.state.error", m, rid)
            }
            TableViewError::ArchivedReadOnly => api_err(
                StatusCode::FORBIDDEN,
                "PROJECT_ARCHIVED",
                "auth.error.forbidden",
                "project is archived and read-only",
                rid,
            ),
            other => api_err(
                StatusCode::BAD_REQUEST,
                "VIEW_ERROR",
                "ui.state.error",
                redact_secrets(&other.to_string()),
                rid,
            ),
        },
        AiTableOpsError::Db(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "system.error.internal",
            redact_secrets(&e.to_string()),
            rid,
        ),
        AiTableOpsError::Sqlite(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "system.error.internal",
            redact_secrets(&e.to_string()),
            rid,
        ),
    }
}

async fn ai_query_and_aggregate(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, table_uid)): Path<(String, String)>,
    body: Option<Json<AiTableQueryInput>>,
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
    let is_agent = active.account_kind.eq_ignore_ascii_case("agent");
    let input = body.map(|Json(v)| v).unwrap_or_default();

    match services
        .ai_table_ops
        .ai_query_and_aggregate(
            &active.user_uid,
            active.user_id,
            is_agent,
            &project_uid,
            &table_uid,
            input,
        )
        .await
    {
        Ok(res) => with_private_headers((StatusCode::OK, Json(res)).into_response()),
        Err(e) => map_table_ops_err(e, rid),
    }
}

async fn preview_ai_batch_update(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, table_uid)): Path<(String, String)>,
    Json(mut body): Json<PreviewAiBatchUpdateInput>,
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
    let is_agent = active.account_kind.eq_ignore_ascii_case("agent");

    if body
        .idempotency_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_none()
        && let Some(hdr) = header_idempotency_key(&headers)
    {
        body.idempotency_key = Some(hdr);
    }

    match services
        .ai_table_ops
        .preview_ai_batch_update(
            &active.user_uid,
            active.user_id,
            is_root,
            is_agent,
            &rid,
            &project_uid,
            &table_uid,
            body,
        )
        .await
    {
        Ok(res) => with_private_headers((StatusCode::CREATED, Json(res)).into_response()),
        Err(e) => map_table_ops_err(e, rid),
    }
}

async fn get_ai_batch(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, table_uid, batch_uid)): Path<(String, String, String)>,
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
        .ai_table_ops
        .get_ai_batch(
            &active.user_uid,
            is_root,
            &project_uid,
            &table_uid,
            &batch_uid,
        )
        .await
    {
        Ok(batch) => {
            with_private_headers((StatusCode::OK, Json(json!({ "batch": batch }))).into_response())
        }
        Err(e) => map_table_ops_err(e, rid),
    }
}

async fn commit_ai_batch_update(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, table_uid, batch_uid)): Path<(String, String, String)>,
    body: Option<Json<CommitAiBatchUpdateInput>>,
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
    let mut input = body.map(|Json(v)| v).unwrap_or(CommitAiBatchUpdateInput {
        approval_uid: None,
        confirmed: true,
        idempotency_key: None,
    });
    if input
        .idempotency_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_none()
        && let Some(hdr) = header_idempotency_key(&headers)
    {
        input.idempotency_key = Some(hdr);
    }

    match services
        .ai_table_ops
        .commit_ai_batch_update(
            &active.user_uid,
            is_root,
            &rid,
            &project_uid,
            &table_uid,
            &batch_uid,
            input,
        )
        .await
    {
        Ok(batch) => {
            with_private_headers((StatusCode::OK, Json(json!({ "batch": batch }))).into_response())
        }
        Err(e) => map_table_ops_err(e, rid),
    }
}

async fn retry_failed_ai_batch_rows(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, table_uid, batch_uid)): Path<(String, String, String)>,
    body: Option<Json<RetryAiBatchInput>>,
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
    let input = body.map(|Json(v)| v).unwrap_or_default();

    match services
        .ai_table_ops
        .retry_failed_ai_batch_rows(
            &active.user_uid,
            is_root,
            &rid,
            &project_uid,
            &table_uid,
            &batch_uid,
            input,
        )
        .await
    {
        Ok(res) => with_private_headers((StatusCode::OK, Json(res)).into_response()),
        Err(e) => map_table_ops_err(e, rid),
    }
}

async fn export_ai_batch_errors_csv(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, table_uid, batch_uid)): Path<(String, String, String)>,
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
        .ai_table_ops
        .export_ai_batch_errors_csv(
            &active.user_uid,
            is_root,
            &project_uid,
            &table_uid,
            &batch_uid,
        )
        .await
    {
        Ok(csv) => {
            let mut resp = (StatusCode::OK, csv).into_response();
            resp.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/csv; charset=utf-8"),
            );
            let safe_uid: String = batch_uid
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                .collect();
            let disp = format!("attachment; filename=\"batch-{safe_uid}-errors.csv\"");
            if let Ok(cd) = HeaderValue::from_str(&disp) {
                resp.headers_mut().insert(header::CONTENT_DISPOSITION, cd);
            }
            with_private_headers(resp)
        }
        Err(e) => map_table_ops_err(e, rid),
    }
}

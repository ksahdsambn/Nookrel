//! FTS5 Search & Index HTTP API (T103–T104):
//! - GET /api/v1/search (global & project-scoped keyword search, filters, real-time authz)
//! - GET /api/v1/search/index-status
//! - POST /api/v1/search/rebuild

use crate::auth_api::{api_err, request_id, require_active_session, require_services};
use crate::{WebState, with_private_headers};
use axum::extract::{Query, State};
use axum::http::{Extensions, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use nookrel_adapters::search_index::{SearchError, SearchQuery};
use serde::Deserialize;

pub fn search_routes() -> Router<WebState> {
    Router::new()
        .route("/api/v1/search", get(search_items))
        .route("/api/v1/search/index-status", get(get_index_status))
        .route("/api/v1/search/rebuild", post(rebuild_index))
}

#[derive(Debug, Deserialize)]
struct SearchParams {
    #[serde(default)]
    q: String,
    project_uid: Option<String>,
    /// Comma-separated list of resource types: project,task,comment,doc,table,record,workbook,file
    types: Option<String>,
    member_uid: Option<String>,
    updated_after_ms: Option<i64>,
    updated_before_ms: Option<i64>,
    limit: Option<usize>,
    offset: Option<usize>,
    #[serde(default)]
    skip_auto_sync: bool,
}

fn map_search_err(err: SearchError, rid: String) -> Response {
    match err {
        SearchError::InvalidQuery(m) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_SEARCH_QUERY",
            "search.error.invalid_query",
            m,
            rid,
        ),
        SearchError::Forbidden(m) => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            m,
            rid,
        ),
        SearchError::Db(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "ui.state.error",
            e.to_string(),
            rid,
        ),
        SearchError::Sqlite(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "ui.state.error",
            e.to_string(),
            rid,
        ),
    }
}

async fn search_items(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Query(params): Query<SearchParams>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _raw, _must_change) = match require_active_session(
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
    let is_admin = match services.search_index.is_root_admin(&active.user_uid).await {
        Ok(v) => v,
        Err(e) => return map_search_err(e, rid),
    };
    let types: Vec<String> = params
        .types
        .unwrap_or_default()
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();

    let query = SearchQuery {
        q: params.q,
        project_uid: params.project_uid,
        types,
        member_uid: params.member_uid,
        updated_after_ms: params.updated_after_ms,
        updated_before_ms: params.updated_before_ms,
        limit: params.limit.unwrap_or(30),
        offset: params.offset.unwrap_or(0),
        skip_auto_sync: params.skip_auto_sync,
    };

    match services
        .search_index
        .search(&active.user_uid, is_admin, query)
        .await
    {
        Ok(resp) => with_private_headers((StatusCode::OK, Json(resp)).into_response()),
        Err(e) => map_search_err(e, rid),
    }
}

async fn get_index_status(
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
    let (active, _raw, _must_change) = match require_active_session(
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
    let is_admin = match services.search_index.is_root_admin(&active.user_uid).await {
        Ok(v) => v,
        Err(e) => return map_search_err(e, rid),
    };
    match services
        .search_index
        .status(&active.user_uid, is_admin)
        .await
    {
        Ok(st) => with_private_headers((StatusCode::OK, Json(st)).into_response()),
        Err(e) => map_search_err(e, rid),
    }
}

async fn rebuild_index(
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
    let (active, _raw, _must_change) = match require_active_session(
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
    let is_admin = match services.search_index.is_root_admin(&active.user_uid).await {
        Ok(v) => v,
        Err(e) => return map_search_err(e, rid),
    };
    if !is_admin {
        return api_err(
            StatusCode::FORBIDDEN,
            "ADMIN_REQUIRED",
            "auth.error.forbidden",
            "Only workspace administrators can trigger full search index rebuild",
            rid,
        );
    }
    match services.search_index.rebuild_all().await {
        Ok(res) => with_private_headers((StatusCode::OK, Json(res)).into_response()),
        Err(e) => map_search_err(e, rid),
    }
}

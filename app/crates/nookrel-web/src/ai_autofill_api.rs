//! AI Auto-Fill Column (`ai_fill`) Configuration, Execution, Deduplication,
//! Manual-Override Protection, Quota Cap & Cell State Metadata HTTP API (T126).

use crate::auth_api::{api_err, request_id, require_active_session, require_services};
use crate::{WebState, with_private_headers};
use axum::extract::{Path, State};
use axum::http::{Extensions, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use nookrel_adapters::ai_autofill::{AiAutofillError, ConfigureAutofillInput, RunAutofillInput};
use nookrel_adapters::observability::redact_secrets;
use nookrel_adapters::tables::TableError;
use serde_json::json;

pub fn ai_autofill_routes() -> Router<WebState> {
    Router::new()
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/fields/{field_uid}/autofill",
            get(get_autofill_config).put(configure_autofill_field),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/fields/{field_uid}/autofill/run",
            post(run_autofill),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/fields/{field_uid}/autofill/states",
            get(list_autofill_states),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/fields/{field_uid}/autofill/status",
            get(list_autofill_states),
        )
}

pub(crate) fn map_autofill_err(err: AiAutofillError, rid: String) -> Response {
    match err {
        AiAutofillError::Forbidden(m) => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            m,
            rid,
        ),
        AiAutofillError::NotFound(m) => api_err(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "ui.state.not_found",
            m,
            rid,
        ),
        AiAutofillError::InvalidInput(m) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "ui.state.error",
            m,
            rid,
        ),
        AiAutofillError::SelfLoopForbidden(m) => api_err(
            StatusCode::BAD_REQUEST,
            "SELF_LOOP_FORBIDDEN",
            "ui.state.error",
            m,
            rid,
        ),
        AiAutofillError::QuotaExceeded {
            daily_used,
            daily_limit,
            monthly_used,
            monthly_limit,
            message,
        } => with_private_headers(
            (
                StatusCode::TOO_MANY_REQUESTS,
                Json(json!({
                    "code": "AUTOFILL_QUOTA_EXCEEDED",
                    "message_id": "ui.state.error",
                    "message": message,
                    "request_id": rid,
                    "daily_used": daily_used,
                    "daily_limit": daily_limit,
                    "monthly_used": monthly_used,
                    "monthly_limit": monthly_limit,
                    "error": {
                        "code": "AUTOFILL_QUOTA_EXCEEDED",
                        "message_id": "ui.state.error",
                        "message": message,
                        "request_id": rid,
                        "daily_used": daily_used,
                        "daily_limit": daily_limit,
                        "monthly_used": monthly_used,
                        "monthly_limit": monthly_limit,
                    },
                })),
            )
                .into_response(),
        ),
        AiAutofillError::Conflict(m) => {
            api_err(StatusCode::CONFLICT, "CONFLICT", "ui.state.error", m, rid)
        }
        AiAutofillError::Table(e) => match e {
            TableError::Forbidden(m) => api_err(
                StatusCode::FORBIDDEN,
                "FORBIDDEN",
                "auth.error.forbidden",
                m,
                rid,
            ),
            TableError::NotFound(m) => api_err(
                StatusCode::NOT_FOUND,
                "NOT_FOUND",
                "ui.state.not_found",
                m,
                rid,
            ),
            TableError::Conflict(m) => {
                api_err(StatusCode::CONFLICT, "CONFLICT", "ui.state.error", m, rid)
            }
            TableError::SchemaVersionConflict { .. }
            | TableError::RecordVersionConflict { .. }
            | TableError::Locked { .. } => api_err(
                StatusCode::CONFLICT,
                "CONFLICT",
                "ui.state.error",
                redact_secrets(&e.to_string()),
                rid,
            ),
            TableError::Db(_) | TableError::Sql(_) => api_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "DB_ERROR",
                "system.error.internal",
                redact_secrets(&e.to_string()),
                rid,
            ),
            other => api_err(
                StatusCode::BAD_REQUEST,
                "TABLE_ERROR",
                "ui.state.error",
                redact_secrets(&other.to_string()),
                rid,
            ),
        },
        AiAutofillError::Db(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "system.error.internal",
            redact_secrets(&e.to_string()),
            rid,
        ),
        AiAutofillError::Sqlite(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "system.error.internal",
            redact_secrets(&e.to_string()),
            rid,
        ),
    }
}

async fn get_autofill_config(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, table_uid, field_uid)): Path<(String, String, String)>,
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
        .ai_autofill
        .get_autofill_config(
            &active.user_uid,
            is_root,
            &project_uid,
            &table_uid,
            &field_uid,
        )
        .await
    {
        Ok(config) => with_private_headers(
            (StatusCode::OK, Json(json!({ "config": config }))).into_response(),
        ),
        Err(e) => map_autofill_err(e, rid),
    }
}

async fn configure_autofill_field(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, table_uid, field_uid)): Path<(String, String, String)>,
    Json(body): Json<ConfigureAutofillInput>,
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
        .ai_autofill
        .configure_autofill_field(
            &active.user_uid,
            is_root,
            &rid,
            &project_uid,
            &table_uid,
            &field_uid,
            body,
        )
        .await
    {
        Ok(config) => with_private_headers(
            (StatusCode::OK, Json(json!({ "config": config }))).into_response(),
        ),
        Err(e) => map_autofill_err(e, rid),
    }
}

async fn run_autofill(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, table_uid, field_uid)): Path<(String, String, String)>,
    body: Option<Json<RunAutofillInput>>,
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
    let mut input = body.map(|Json(v)| v).unwrap_or_default();
    if !state.allow_test_fault_injection {
        input.mock_outputs.clear();
    }

    match services
        .ai_autofill
        .run_autofill(
            &active.user_uid,
            is_root,
            &rid,
            &project_uid,
            &table_uid,
            &field_uid,
            input,
        )
        .await
    {
        Ok(run) => {
            with_private_headers((StatusCode::OK, Json(json!({ "run": run }))).into_response())
        }
        Err(e) => map_autofill_err(e, rid),
    }
}

async fn list_autofill_states(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, table_uid, field_uid)): Path<(String, String, String)>,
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
        .ai_autofill
        .list_autofill_states(
            &active.user_uid,
            is_root,
            &project_uid,
            &table_uid,
            &field_uid,
        )
        .await
    {
        Ok(res) => with_private_headers((StatusCode::OK, Json(res)).into_response()),
        Err(e) => map_autofill_err(e, rid),
    }
}

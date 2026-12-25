//! AI Table Blueprints (Tables, Fields, Options, Relations, Formulas, Default Views)
//! and Physically Isolated Sample Records HTTP API (T124).

use crate::auth_api::{api_err, request_id, require_active_session, require_services};
use crate::{WebState, with_private_headers};
use axum::extract::{Path, State};
use axum::http::{Extensions, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use nookrel_adapters::ai_table_blueprints::{
    AiTableBlueprintError, CommitTableBlueprintInput, PreviewTableBlueprintInput,
};
use nookrel_adapters::observability::redact_secrets;
use serde_json::json;

pub fn ai_table_blueprints_routes() -> Router<WebState> {
    Router::new()
        .route(
            "/api/v1/projects/{project_uid}/ai/tables/blueprint/preview",
            post(preview_blueprint),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/tables/blueprint/{blueprint_uid}",
            get(get_blueprint),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/tables/blueprint/{blueprint_uid}/commit",
            post(commit_blueprint),
        )
        .route(
            "/api/v1/tables/{table_uid}/sample-records",
            get(list_sample_records).delete(clear_sample_records),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/sample-records",
            get(list_project_sample_records).delete(clear_project_sample_records),
        )
        .route(
            "/api/v1/tables/{table_uid}/sample-records/{sample_uid}",
            delete(delete_sample_record),
        )
        .route(
            "/api/v1/tables/{table_uid}/sample-records/{sample_uid}/promote",
            post(promote_sample_record),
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

pub(crate) fn map_blueprint_err(err: AiTableBlueprintError, rid: String) -> Response {
    match err {
        AiTableBlueprintError::Forbidden(m) => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            m,
            rid,
        ),
        AiTableBlueprintError::NotFound(m) => api_err(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "ui.state.not_found",
            m,
            rid,
        ),
        AiTableBlueprintError::InvalidInput(m) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "ui.state.error",
            m,
            rid,
        ),
        AiTableBlueprintError::CircularFormula {
            cycle_path,
            cycle_display,
            message,
        } => with_private_headers(
            (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "code": "CIRCULAR_FORMULA_DETECTED",
                    "message_id": "ai.table_bp.error.circular_formula",
                    "message": message,
                    "request_id": rid,
                    "cycle_path": cycle_path,
                    "cycle_display": cycle_display,
                    "error": {
                        "code": "CIRCULAR_FORMULA_DETECTED",
                        "message_id": "ai.table_bp.error.circular_formula",
                        "message": message,
                        "request_id": rid,
                        "cycle_path": cycle_path,
                        "cycle_display": cycle_display,
                    },
                })),
            )
                .into_response(),
        ),
        AiTableBlueprintError::FormulaInvalid {
            field_key,
            code,
            message,
        } => with_private_headers(
            (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "code": "FORMULA_INVALID",
                    "message_id": "ui.state.error",
                    "message": message,
                    "request_id": rid,
                    "field_key": field_key,
                    "formula_error_code": code,
                    "error": {
                        "code": "FORMULA_INVALID",
                        "message_id": "ui.state.error",
                        "message": message,
                        "request_id": rid,
                        "field_key": field_key,
                        "formula_error_code": code,
                    },
                })),
            )
                .into_response(),
        ),
        AiTableBlueprintError::Conflict(m) => {
            api_err(StatusCode::CONFLICT, "CONFLICT", "ui.state.error", m, rid)
        }
        AiTableBlueprintError::ChangePlan(e) => crate::ai_change_plans_api::map_plan_err(e, rid),
        AiTableBlueprintError::Table(e) => api_err(
            StatusCode::BAD_REQUEST,
            "TABLE_ERROR",
            "ui.state.error",
            redact_secrets(&e.to_string()),
            rid,
        ),
        AiTableBlueprintError::Relation(e) => api_err(
            StatusCode::BAD_REQUEST,
            "RELATION_ERROR",
            "ui.state.error",
            redact_secrets(&e.to_string()),
            rid,
        ),
        AiTableBlueprintError::View(e) => api_err(
            StatusCode::BAD_REQUEST,
            "VIEW_ERROR",
            "ui.state.error",
            redact_secrets(&e.to_string()),
            rid,
        ),
        AiTableBlueprintError::Db(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "system.error.internal",
            redact_secrets(&e.to_string()),
            rid,
        ),
        AiTableBlueprintError::Sqlite(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "system.error.internal",
            redact_secrets(&e.to_string()),
            rid,
        ),
    }
}

async fn preview_blueprint(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(project_uid): Path<String>,
    Json(mut body): Json<PreviewTableBlueprintInput>,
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
        .ai_table_blueprints
        .preview_blueprint(&active.user_uid, is_root, &rid, &project_uid, body)
        .await
    {
        Ok(res) => with_private_headers((StatusCode::CREATED, Json(res)).into_response()),
        Err(e) => map_blueprint_err(e, rid),
    }
}

async fn get_blueprint(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, blueprint_uid)): Path<(String, String)>,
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
        .ai_table_blueprints
        .get_blueprint(&active.user_uid, is_root, &project_uid, &blueprint_uid)
        .await
    {
        Ok(blueprint) => with_private_headers(
            (StatusCode::OK, Json(json!({ "blueprint": blueprint }))).into_response(),
        ),
        Err(e) => map_blueprint_err(e, rid),
    }
}

async fn commit_blueprint(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, blueprint_uid)): Path<(String, String)>,
    body: Option<Json<CommitTableBlueprintInput>>,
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
    let mut input = body.map(|Json(v)| v).unwrap_or(CommitTableBlueprintInput {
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
        .ai_table_blueprints
        .commit_blueprint(
            &active.user_uid,
            active.user_id,
            is_root,
            &rid,
            &project_uid,
            &blueprint_uid,
            input,
        )
        .await
    {
        Ok(res) => with_private_headers((StatusCode::OK, Json(res)).into_response()),
        Err(e) => map_blueprint_err(e, rid),
    }
}

async fn list_sample_records(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(table_uid): Path<String>,
) -> Response {
    list_sample_records_impl(state, jar, headers, extensions, table_uid).await
}

async fn list_project_sample_records(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((_project_uid, table_uid)): Path<(String, String)>,
) -> Response {
    list_sample_records_impl(state, jar, headers, extensions, table_uid).await
}

async fn list_sample_records_impl(
    state: WebState,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    table_uid: String,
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
        .ai_table_blueprints
        .list_sample_records(&active.user_uid, is_root, &table_uid)
        .await
    {
        Ok(res) => with_private_headers((StatusCode::OK, Json(res)).into_response()),
        Err(e) => map_blueprint_err(e, rid),
    }
}

async fn clear_sample_records(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(table_uid): Path<String>,
) -> Response {
    clear_sample_records_impl(state, jar, headers, extensions, table_uid).await
}

async fn clear_project_sample_records(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((_project_uid, table_uid)): Path<(String, String)>,
) -> Response {
    clear_sample_records_impl(state, jar, headers, extensions, table_uid).await
}

async fn clear_sample_records_impl(
    state: WebState,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    table_uid: String,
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
        .ai_table_blueprints
        .clear_sample_records(&active.user_uid, is_root, &table_uid)
        .await
    {
        Ok(deleted_count) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({ "ok": true, "deleted_count": deleted_count })),
            )
                .into_response(),
        ),
        Err(e) => map_blueprint_err(e, rid),
    }
}

async fn delete_sample_record(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((table_uid, sample_uid)): Path<(String, String)>,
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
        .ai_table_blueprints
        .delete_sample_record(&active.user_uid, is_root, &table_uid, &sample_uid)
        .await
    {
        Ok(deleted) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({
                    "ok": true,
                    "deleted": deleted,
                    "sample_uid": sample_uid,
                })),
            )
                .into_response(),
        ),
        Err(e) => map_blueprint_err(e, rid),
    }
}

async fn promote_sample_record(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((table_uid, sample_uid)): Path<(String, String)>,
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
        .ai_table_blueprints
        .promote_sample_record(&active.user_uid, is_root, &table_uid, &sample_uid)
        .await
    {
        Ok(res) => with_private_headers((StatusCode::CREATED, Json(res)).into_response()),
        Err(e) => map_blueprint_err(e, rid),
    }
}

//! AI Change Plans, Itemized Diffs, Filtering & Pagination, Partial Cancel,
//! Dependency & Impact Recalculation, Live Version Conflict Detection,
//! Repreview, Submit-for-Approval & Bilingual Diff Export HTTP API (T118).

use crate::auth_api::{api_err, request_id, require_active_session, require_services};
use crate::{WebState, with_private_headers};
use axum::extract::{Path, Query, State};
use axum::http::{Extensions, HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use nookrel_adapters::ai_change_plans::{
    AiChangePlanError, CreateChangePlanInput, ExportChangePlanFilter, ListChangePlanItemsFilter,
    PatchChangePlanItemsInput,
};
use nookrel_adapters::observability::redact_secrets;
use serde_json::json;

pub fn ai_change_plans_routes() -> Router<WebState> {
    Router::new()
        .route(
            "/api/v1/projects/{project_uid}/ai/change-plans",
            get(list_change_plans).post(create_change_plan),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/change-plans/{plan_uid}",
            get(get_change_plan),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/change-plans/{plan_uid}/items",
            get(list_change_plan_items).patch(patch_change_plan_items),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/change-plans/{plan_uid}/repreview",
            post(repreview_change_plan),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/change-plans/{plan_uid}/submit-for-approval",
            post(submit_change_plan_for_approval),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/change-plans/{plan_uid}/export",
            get(export_change_plan),
        )
}

fn request_locale_header(headers: &HeaderMap) -> Option<&str> {
    headers
        .get("x-nookrel-locale")
        .or_else(|| headers.get(header::ACCEPT_LANGUAGE))
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

pub(crate) fn map_plan_err(err: AiChangePlanError, rid: String) -> Response {
    match err {
        AiChangePlanError::NotFound(m) => api_err(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "ui.state.not_found",
            m,
            rid,
        ),
        AiChangePlanError::Forbidden(m) => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            m,
            rid,
        ),
        AiChangePlanError::InvalidInput(m) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "ui.state.error",
            m,
            rid,
        ),
        AiChangePlanError::Conflict(m) => {
            api_err(StatusCode::CONFLICT, "CONFLICT", "ui.state.error", m, rid)
        }
        AiChangePlanError::PlanInvalid {
            plan_uid,
            broken_dependency_count,
            active_items_count,
            reason,
        } => with_private_headers(
            (
                StatusCode::CONFLICT,
                Json(json!({
                    "code": "PLAN_INVALID",
                    "message_id": "ai.change_plan.invalid",
                    "message": reason,
                    "request_id": rid,
                    "error": {
                        "code": "PLAN_INVALID",
                        "message_id": "ai.change_plan.invalid",
                        "message": reason,
                        "request_id": rid,
                    },
                    "plan_uid": plan_uid,
                    "broken_dependency_count": broken_dependency_count,
                    "active_items_count": active_items_count,
                })),
            )
                .into_response(),
        ),
        AiChangePlanError::PlanExpired {
            plan_uid,
            expires_at_ms,
            recovery_options,
        } => with_private_headers(
            (
                StatusCode::CONFLICT,
                Json(json!({
                    "code": "PLAN_EXPIRED",
                    "message_id": "ai.change_plan.expired",
                    "message": "change plan has expired; repreview to refresh",
                    "request_id": rid,
                    "error": {
                        "code": "PLAN_EXPIRED",
                        "message_id": "ai.change_plan.expired",
                        "message": "change plan has expired; repreview to refresh",
                        "request_id": rid,
                    },
                    "plan_uid": plan_uid,
                    "expires_at_ms": expires_at_ms,
                    "recovery_options": recovery_options,
                })),
            )
                .into_response(),
        ),
        AiChangePlanError::VersionConflict {
            plan_uid,
            conflicts,
            recovery_options,
        } => with_private_headers(
            (
                StatusCode::CONFLICT,
                Json(json!({
                    "code": "VERSION_CONFLICT",
                    "message_id": "ai.change_plan.version_conflict",
                    "message": "underlying source or target resources changed since preview",
                    "request_id": rid,
                    "error": {
                        "code": "VERSION_CONFLICT",
                        "message_id": "ai.change_plan.version_conflict",
                        "message": "underlying source or target resources changed since preview",
                        "request_id": rid,
                    },
                    "plan_uid": plan_uid,
                    "conflicts": conflicts,
                    "recovery_options": recovery_options,
                })),
            )
                .into_response(),
        ),
        AiChangePlanError::Db(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "system.error.internal",
            redact_secrets(&e.to_string()),
            rid,
        ),
        AiChangePlanError::Sqlite(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "system.error.internal",
            redact_secrets(&e.to_string()),
            rid,
        ),
    }
}

async fn list_change_plans(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(project_uid): Path<String>,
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
        .ai_change_plans
        .list_plans(&active.user_uid, is_root, &project_uid)
        .await
    {
        Ok(plans) => {
            with_private_headers((StatusCode::OK, Json(json!({ "plans": plans }))).into_response())
        }
        Err(e) => map_plan_err(e, rid),
    }
}

async fn create_change_plan(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(project_uid): Path<String>,
    Json(body): Json<CreateChangePlanInput>,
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
        .ai_change_plans
        .create_plan(&active.user_uid, is_root, &rid, &project_uid, body)
        .await
    {
        Ok(plan) => with_private_headers(
            (StatusCode::CREATED, Json(json!({ "plan": plan }))).into_response(),
        ),
        Err(e) => map_plan_err(e, rid),
    }
}

async fn get_change_plan(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, plan_uid)): Path<(String, String)>,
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
        .ai_change_plans
        .get_plan(&active.user_uid, is_root, &project_uid, &plan_uid)
        .await
    {
        Ok(plan) => {
            with_private_headers((StatusCode::OK, Json(json!({ "plan": plan }))).into_response())
        }
        Err(e) => map_plan_err(e, rid),
    }
}

async fn list_change_plan_items(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, plan_uid)): Path<(String, String)>,
    Query(filter): Query<ListChangePlanItemsFilter>,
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
        .ai_change_plans
        .list_plan_items(&active.user_uid, is_root, &project_uid, &plan_uid, filter)
        .await
    {
        Ok(page) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({
                    "items": page.items,
                    "total": page.total,
                    "page": page.page,
                    "limit": page.limit,
                    "has_more": page.has_more,
                })),
            )
                .into_response(),
        ),
        Err(e) => map_plan_err(e, rid),
    }
}

async fn patch_change_plan_items(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, plan_uid)): Path<(String, String)>,
    Json(body): Json<PatchChangePlanItemsInput>,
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
        .ai_change_plans
        .patch_plan_items(
            &active.user_uid,
            is_root,
            &rid,
            &project_uid,
            &plan_uid,
            body,
        )
        .await
    {
        Ok(res) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({
                    "plan": res.plan,
                    "items": res.items,
                })),
            )
                .into_response(),
        ),
        Err(e) => map_plan_err(e, rid),
    }
}

async fn repreview_change_plan(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, plan_uid)): Path<(String, String)>,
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
        .ai_change_plans
        .repreview_plan(&active.user_uid, is_root, &rid, &project_uid, &plan_uid)
        .await
    {
        Ok(plan) => {
            with_private_headers((StatusCode::OK, Json(json!({ "plan": plan }))).into_response())
        }
        Err(e) => map_plan_err(e, rid),
    }
}

async fn submit_change_plan_for_approval(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, plan_uid)): Path<(String, String)>,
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
        .ai_approvals
        .submit_plan_for_approval(
            &active.user_uid,
            is_root,
            &rid,
            &project_uid,
            &plan_uid,
            None,
        )
        .await
    {
        Ok((plan, approval)) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({ "plan": plan, "approval": approval })),
            )
                .into_response(),
        ),
        Err(e) => crate::ai_approvals_api::map_approval_err(e, rid),
    }
}

async fn export_change_plan(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, plan_uid)): Path<(String, String)>,
    Query(mut filter): Query<ExportChangePlanFilter>,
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

    if filter
        .locale
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_none()
    {
        filter.locale = request_locale_header(&headers)
            .map(str::to_owned)
            .or_else(|| {
                let loc = active.locale.trim();
                if loc.is_empty() {
                    None
                } else {
                    Some(loc.to_owned())
                }
            });
    }

    match services
        .ai_change_plans
        .export_plan(&active.user_uid, is_root, &project_uid, &plan_uid, filter)
        .await
    {
        Ok(exported) => {
            if let Some(csv) = exported.csv_content {
                let mut resp = (StatusCode::OK, csv).into_response();
                if let Ok(ct) = HeaderValue::from_str(&exported.content_type) {
                    resp.headers_mut().insert(header::CONTENT_TYPE, ct);
                }
                let disp = format!("attachment; filename=\"{}\"", exported.filename);
                if let Ok(cd) = HeaderValue::from_str(&disp) {
                    resp.headers_mut().insert(header::CONTENT_DISPOSITION, cd);
                }
                with_private_headers(resp)
            } else {
                let body = exported.json_payload.unwrap_or_else(|| json!({}));
                with_private_headers((StatusCode::OK, Json(body)).into_response())
            }
        }
        Err(e) => map_plan_err(e, rid),
    }
}

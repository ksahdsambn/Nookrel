//! Built-in AI Project Planning, Template & Module Drafts, Task Breakdown,
//! Duplicate-Project Idempotent Protection, and Document/Session-to-Task
//! Extraction HTTP API (T122).

use crate::auth_api::{api_err, request_id, require_active_session, require_services};
use crate::{WebState, with_private_headers};
use axum::extract::{Path, State};
use axum::http::{Extensions, HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use nookrel_adapters::ai_project_planning::{
    AiProjectPlanningError, CommitProjectPlanInput, PatchProjectPlanItemsInput,
    PreviewDocToTasksInput, PreviewProjectPlanInput, PreviewSessionToTasksInput,
};
use nookrel_adapters::observability::redact_secrets;
use serde_json::json;

pub fn ai_planning_routes() -> Router<WebState> {
    Router::new()
        .route(
            "/api/v1/ai/project-plans/preview",
            post(preview_project_plan),
        )
        .route(
            "/api/v1/ai/project-plans/{project_plan_uid}",
            get(get_project_plan),
        )
        .route(
            "/api/v1/ai/project-plans/{project_plan_uid}/items",
            patch(patch_project_plan_items),
        )
        .route(
            "/api/v1/ai/project-plans/{project_plan_uid}/commit",
            post(commit_project_plan),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/docs/{doc_uid}/to-tasks/preview",
            post(preview_doc_to_tasks),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/sessions/{session_uid}/to-tasks/preview",
            post(preview_session_to_tasks),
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

fn header_idempotency_key(headers: &HeaderMap) -> Option<String> {
    headers
        .get("idempotency-key")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

pub(crate) fn map_planning_err(err: AiProjectPlanningError, rid: String) -> Response {
    match err {
        AiProjectPlanningError::ProjectCreateForbidden(m) => api_err(
            StatusCode::FORBIDDEN,
            "PROJECT_CREATE_FORBIDDEN",
            "auth.error.forbidden",
            m,
            rid,
        ),
        AiProjectPlanningError::AssigneeNotAuthorized(m) => api_err(
            StatusCode::FORBIDDEN,
            "UNAUTHORIZED_ASSIGNEE",
            "auth.error.forbidden",
            m,
            rid,
        ),
        AiProjectPlanningError::Forbidden(m) => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            m,
            rid,
        ),
        AiProjectPlanningError::NotFound(m) => api_err(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "ui.state.not_found",
            m,
            rid,
        ),
        AiProjectPlanningError::InvalidInput(m) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "ui.state.error",
            m,
            rid,
        ),
        AiProjectPlanningError::Conflict(m) => {
            api_err(StatusCode::CONFLICT, "CONFLICT", "ui.state.error", m, rid)
        }
        AiProjectPlanningError::ChangePlan(e) => crate::ai_change_plans_api::map_plan_err(e, rid),
        AiProjectPlanningError::Db(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "system.error.internal",
            redact_secrets(&e.to_string()),
            rid,
        ),
        AiProjectPlanningError::Sqlite(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "system.error.internal",
            redact_secrets(&e.to_string()),
            rid,
        ),
    }
}

async fn preview_project_plan(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(mut body): Json<PreviewProjectPlanInput>,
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
    if body
        .locale
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_none()
    {
        body.locale = request_locale_header(&headers)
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
        .ai_project_planning
        .preview_project_plan(&active.user_uid, &rid, body, None)
        .await
    {
        Ok(project_plan) => with_private_headers(
            (
                StatusCode::CREATED,
                Json(json!({ "project_plan": project_plan })),
            )
                .into_response(),
        ),
        Err(e) => map_planning_err(e, rid),
    }
}

async fn get_project_plan(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(project_plan_uid): Path<String>,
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
        .ai_project_planning
        .get_project_plan(&active.user_uid, is_root, &project_plan_uid)
        .await
    {
        Ok(project_plan) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({ "project_plan": project_plan })),
            )
                .into_response(),
        ),
        Err(e) => map_planning_err(e, rid),
    }
}

async fn patch_project_plan_items(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(project_plan_uid): Path<String>,
    Json(body): Json<PatchProjectPlanItemsInput>,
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
        .ai_project_planning
        .patch_project_plan_items(
            &active.user_uid,
            is_root,
            &rid,
            &project_plan_uid,
            body,
            None,
        )
        .await
    {
        Ok(project_plan) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({ "project_plan": project_plan })),
            )
                .into_response(),
        ),
        Err(e) => map_planning_err(e, rid),
    }
}

async fn commit_project_plan(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(project_plan_uid): Path<String>,
    body: Option<Json<CommitProjectPlanInput>>,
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
    let mut input = body.map(|Json(v)| v).unwrap_or(CommitProjectPlanInput {
        idempotency_key: None,
        confirmed: true,
        simulate_fail_task_key: None,
    });
    if input.simulate_fail_task_key.is_some() && !state.allow_test_fault_injection {
        return api_err(
            StatusCode::BAD_REQUEST,
            "TEST_HOOK_DISABLED",
            "ui.state.error",
            "simulate_fail_task_key is disabled in production",
            rid,
        );
    }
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
        .ai_project_planning
        .commit_project_plan(
            &active.user_uid,
            is_root,
            &rid,
            &project_plan_uid,
            input,
            None,
        )
        .await
    {
        Ok(project_plan) => {
            let project_uid = project_plan.created_project_uid.clone();
            with_private_headers(
                (
                    StatusCode::OK,
                    Json(json!({
                        "project_plan": project_plan,
                        "project_uid": project_uid,
                    })),
                )
                    .into_response(),
            )
        }
        Err(e) => map_planning_err(e, rid),
    }
}

async fn preview_doc_to_tasks(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, doc_uid)): Path<(String, String)>,
    body: Option<Json<PreviewDocToTasksInput>>,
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
        .ai_project_planning
        .preview_doc_to_tasks(
            &active.user_uid,
            is_root,
            &rid,
            &project_uid,
            &doc_uid,
            input,
        )
        .await
    {
        Ok(res) => with_private_headers((StatusCode::CREATED, Json(res)).into_response()),
        Err(e) => map_planning_err(e, rid),
    }
}

async fn preview_session_to_tasks(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, session_uid)): Path<(String, String)>,
    body: Option<Json<PreviewSessionToTasksInput>>,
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
        .ai_project_planning
        .preview_session_to_tasks(
            &active.user_uid,
            is_root,
            &rid,
            &project_uid,
            &session_uid,
            input,
        )
        .await
    {
        Ok(res) => with_private_headers((StatusCode::CREATED, Json(res)).into_response()),
        Err(e) => map_planning_err(e, rid),
    }
}

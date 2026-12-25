//! Built-in AI Project Home Summary, Progress Weekly Report & Risk Analysis,
//! and Consolidated 6-Resource Full-Workspace Planning HTTP API (T128).

use crate::auth_api::{api_err, request_id, require_active_session, require_services};
use crate::{WebState, with_private_headers};
use axum::extract::{Path, State};
use axum::http::{Extensions, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use nookrel_adapters::ai_insights::{
    AiInsightsError, CommitFullWorkspacePlanInput, PatchFullWorkspacePlanItemsInput,
    PreviewFullWorkspacePlanInput, RefreshHomeSummaryInput, RiskAnalysisInput, RisksToTasksInput,
    SummaryToDocInput, SummaryToTasksInput, WeeklyReportInput,
};
use nookrel_adapters::observability::redact_secrets;
use nookrel_adapters::progress::ProgressError;
use nookrel_adapters::workbooks::WorkbookError;
use serde_json::json;

pub fn ai_insights_routes() -> Router<WebState> {
    Router::new()
        .route(
            "/api/v1/projects/{project_uid}/ai/home-summary",
            get(get_latest_home_summary),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/home-summary/refresh",
            post(refresh_home_summary),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/home-summary/to-tasks/preview",
            post(summary_to_tasks_preview),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/home-summary/to-doc/preview",
            post(summary_to_doc_preview),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/progress/weekly-report",
            post(generate_progress_weekly_report),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/progress/risk-analysis",
            post(generate_risk_analysis),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/progress/risk-analysis/to-tasks/preview",
            post(risks_to_followup_tasks_preview),
        )
        .route(
            "/api/v1/ai/full-workspace-plans/preview",
            post(preview_full_workspace_plan),
        )
        .route(
            "/api/v1/ai/full-workspace-plans/{workspace_plan_uid}",
            get(get_full_workspace_plan),
        )
        .route(
            "/api/v1/ai/full-workspace-plans/{workspace_plan_uid}/items",
            patch(patch_full_workspace_plan_items),
        )
        .route(
            "/api/v1/ai/full-workspace-plans/{workspace_plan_uid}/commit",
            post(commit_full_workspace_plan),
        )
}

fn extract_idempotency_key(headers: &HeaderMap) -> Option<String> {
    headers
        .get("idempotency-key")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

pub(crate) fn map_ai_insights_err(err: AiInsightsError, rid: String) -> Response {
    match err {
        AiInsightsError::ProjectCreateForbidden(m) => api_err(
            StatusCode::FORBIDDEN,
            "PROJECT_CREATE_FORBIDDEN",
            "auth.error.forbidden",
            m,
            rid,
        ),
        AiInsightsError::AssigneeNotAuthorized(m) => api_err(
            StatusCode::FORBIDDEN,
            "ASSIGNEE_NOT_AUTHORIZED",
            "auth.error.forbidden",
            m,
            rid,
        ),
        AiInsightsError::Forbidden(m) => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            m,
            rid,
        ),
        AiInsightsError::NotFound(m) => api_err(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "ui.state.not_found",
            m,
            rid,
        ),
        AiInsightsError::InvalidInput(m) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "ui.state.error",
            m,
            rid,
        ),
        AiInsightsError::Conflict(m) => {
            api_err(StatusCode::CONFLICT, "CONFLICT", "ui.state.error", m, rid)
        }
        AiInsightsError::ChangePlan(e) => crate::ai_change_plans_api::map_plan_err(e, rid),
        AiInsightsError::Progress(e) => match e {
            ProgressError::NotFound => api_err(
                StatusCode::NOT_FOUND,
                "NOT_FOUND",
                "ui.state.not_found",
                "progress target not found".to_owned(),
                rid,
            ),
            ProgressError::Forbidden => api_err(
                StatusCode::FORBIDDEN,
                "FORBIDDEN",
                "auth.error.forbidden",
                "progress access forbidden".to_owned(),
                rid,
            ),
            ProgressError::ArchivedReadOnly => api_err(
                StatusCode::CONFLICT,
                "PROJECT_READONLY",
                "project.lifecycle.archived_notice",
                "project is archived and read-only".to_owned(),
                rid,
            ),
            ProgressError::InvalidInput(m) => api_err(
                StatusCode::BAD_REQUEST,
                "INVALID_INPUT",
                "ui.state.error",
                m,
                rid,
            ),
            ProgressError::Db(m) => api_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "DB_ERROR",
                "system.error.internal",
                redact_secrets(&m),
                rid,
            ),
        },
        AiInsightsError::Workbook(e) => match e {
            WorkbookError::NotFound(m) => api_err(
                StatusCode::NOT_FOUND,
                "NOT_FOUND",
                "ui.state.not_found",
                m,
                rid,
            ),
            WorkbookError::Validation(m) => api_err(
                StatusCode::BAD_REQUEST,
                "INVALID_INPUT",
                "ui.state.error",
                m,
                rid,
            ),
            WorkbookError::LastVisibleSheet => api_err(
                StatusCode::BAD_REQUEST,
                "INVALID_INPUT",
                "ui.state.error",
                "cannot hide or delete the last visible sheet".to_owned(),
                rid,
            ),
            WorkbookError::VersionConflict { .. } => api_err(
                StatusCode::CONFLICT,
                "VERSION_CONFLICT",
                "ui.state.error",
                redact_secrets(&e.to_string()),
                rid,
            ),
            WorkbookError::LeaseRequired => api_err(
                StatusCode::LOCKED,
                "LOCKED",
                "ui.state.error",
                "edit lease required or held by another editor".to_owned(),
                rid,
            ),
            WorkbookError::ProtectedRange(m) => api_err(
                StatusCode::FORBIDDEN,
                "FORBIDDEN",
                "auth.error.forbidden",
                m,
                rid,
            ),
            WorkbookError::Db(_) | WorkbookError::Sqlite(_) => api_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "DB_ERROR",
                "system.error.internal",
                redact_secrets(&e.to_string()),
                rid,
            ),
        },
        AiInsightsError::Db(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "system.error.internal",
            redact_secrets(&e.to_string()),
            rid,
        ),
        AiInsightsError::Sqlite(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "system.error.internal",
            redact_secrets(&e.to_string()),
            rid,
        ),
    }
}

async fn get_latest_home_summary(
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
        .ai_insights
        .get_latest_home_summary(&active.user_uid, is_root, &project_uid)
        .await
    {
        Ok(summary) => with_private_headers(
            (StatusCode::OK, Json(json!({ "summary": summary }))).into_response(),
        ),
        Err(e) => map_ai_insights_err(e, rid),
    }
}

async fn refresh_home_summary(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(project_uid): Path<String>,
    body: Option<Json<RefreshHomeSummaryInput>>,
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
        .ai_insights
        .refresh_home_summary(&active.user_uid, is_root, &rid, &project_uid, input)
        .await
    {
        Ok(summary) => with_private_headers(
            (StatusCode::OK, Json(json!({ "summary": summary }))).into_response(),
        ),
        Err(e) => map_ai_insights_err(e, rid),
    }
}

async fn summary_to_tasks_preview(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(project_uid): Path<String>,
    body: Option<Json<SummaryToTasksInput>>,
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
        .ai_insights
        .summary_to_tasks_preview(&active.user_uid, is_root, &rid, &project_uid, input)
        .await
    {
        Ok(preview) => with_private_headers((StatusCode::CREATED, Json(preview)).into_response()),
        Err(e) => map_ai_insights_err(e, rid),
    }
}

async fn summary_to_doc_preview(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(project_uid): Path<String>,
    body: Option<Json<SummaryToDocInput>>,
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
        .ai_insights
        .summary_to_doc_preview(&active.user_uid, is_root, &rid, &project_uid, input)
        .await
    {
        Ok(preview) => with_private_headers((StatusCode::CREATED, Json(preview)).into_response()),
        Err(e) => map_ai_insights_err(e, rid),
    }
}

async fn generate_progress_weekly_report(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(project_uid): Path<String>,
    body: Option<Json<WeeklyReportInput>>,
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
        input.simulate_partial_failure = false;
    }

    match services
        .ai_insights
        .generate_progress_weekly_report(&active.user_uid, is_root, &rid, &project_uid, input)
        .await
    {
        Ok(summary) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({ "summary": &summary, "report": &summary })),
            )
                .into_response(),
        ),
        Err(e) => map_ai_insights_err(e, rid),
    }
}

async fn generate_risk_analysis(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(project_uid): Path<String>,
    body: Option<Json<RiskAnalysisInput>>,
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
        .ai_insights
        .generate_risk_analysis(&active.user_uid, is_root, &rid, &project_uid, input)
        .await
    {
        Ok(summary) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({ "summary": &summary, "analysis": &summary })),
            )
                .into_response(),
        ),
        Err(e) => map_ai_insights_err(e, rid),
    }
}

async fn risks_to_followup_tasks_preview(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(project_uid): Path<String>,
    body: Option<Json<RisksToTasksInput>>,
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
        .ai_insights
        .risks_to_followup_tasks_preview(&active.user_uid, is_root, &rid, &project_uid, input)
        .await
    {
        Ok(preview) => with_private_headers((StatusCode::CREATED, Json(preview)).into_response()),
        Err(e) => map_ai_insights_err(e, rid),
    }
}

async fn preview_full_workspace_plan(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(mut body): Json<PreviewFullWorkspacePlanInput>,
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
    if body.idempotency_key.is_none() {
        body.idempotency_key = extract_idempotency_key(&headers);
    }

    match services
        .ai_insights
        .preview_full_workspace_plan(&active.user_uid, &rid, body, None)
        .await
    {
        Ok(workspace_plan) => with_private_headers(
            (
                StatusCode::CREATED,
                Json(json!({ "workspace_plan": workspace_plan })),
            )
                .into_response(),
        ),
        Err(e) => map_ai_insights_err(e, rid),
    }
}

async fn get_full_workspace_plan(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(workspace_plan_uid): Path<String>,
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
        .ai_insights
        .get_full_workspace_plan(&active.user_uid, is_root, &workspace_plan_uid)
        .await
    {
        Ok(workspace_plan) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({ "workspace_plan": workspace_plan })),
            )
                .into_response(),
        ),
        Err(e) => map_ai_insights_err(e, rid),
    }
}

async fn patch_full_workspace_plan_items(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(workspace_plan_uid): Path<String>,
    Json(body): Json<PatchFullWorkspacePlanItemsInput>,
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
        .ai_insights
        .patch_full_workspace_plan_items(
            &active.user_uid,
            is_root,
            &rid,
            &workspace_plan_uid,
            body,
            None,
        )
        .await
    {
        Ok(workspace_plan) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({ "workspace_plan": workspace_plan })),
            )
                .into_response(),
        ),
        Err(e) => map_ai_insights_err(e, rid),
    }
}

async fn commit_full_workspace_plan(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(workspace_plan_uid): Path<String>,
    body: Option<Json<CommitFullWorkspacePlanInput>>,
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
        input.simulate_fail_item_key = None;
    }
    if input.idempotency_key.is_none() {
        input.idempotency_key = extract_idempotency_key(&headers);
    }

    match services
        .ai_insights
        .commit_full_workspace_plan(
            &active.user_uid,
            is_root,
            &rid,
            &workspace_plan_uid,
            input,
            None,
        )
        .await
    {
        Ok(workspace_plan) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({ "workspace_plan": workspace_plan })),
            )
                .into_response(),
        ),
        Err(e) => map_ai_insights_err(e, rid),
    }
}

//! AI Policy Adjudication & Pre-Authorization HTTP API (T120).
//!
//! Exposes project-admin low-risk pre-authorization management and the
//! 4-level policy adjudication engine (`Forbidden > PerActionManualConfirm >
//! AutoCommitPreAuthorized > DefaultPreview`) with zero business-table writes.

use crate::auth_api::{api_err, request_id, require_active_session, require_services};
use crate::{WebState, with_private_headers};
use axum::extract::{Path, Query, State};
use axum::http::{Extensions, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use nookrel_adapters::ai_policy::{
    AdjudicatePolicyInput, AiPolicyError, CreatePreAuthInput, ListAdjudicationsFilter,
    RevokePreAuthInput,
};
use nookrel_adapters::observability::redact_secrets;
use serde_json::json;

pub fn ai_policy_routes() -> Router<WebState> {
    Router::new()
        .route(
            "/api/v1/projects/{project_uid}/ai/pre-authorizations",
            get(list_pre_authorizations).post(create_pre_authorization),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/pre-authorizations/{preauth_uid}/revoke",
            post(revoke_pre_authorization),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/policy/adjudicate",
            post(adjudicate_policy),
        )
        .route(
            "/api/v1/projects/{project_uid}/ai/policy/adjudications",
            get(list_adjudications),
        )
}

pub(crate) fn map_policy_err(err: AiPolicyError, rid: String) -> Response {
    match err {
        AiPolicyError::NotFound(m) => api_err(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "ui.state.not_found",
            m,
            rid,
        ),
        AiPolicyError::ProjectAdminRequired(m) => api_err(
            StatusCode::FORBIDDEN,
            "PROJECT_ADMIN_REQUIRED",
            "auth.error.forbidden",
            m,
            rid,
        ),
        AiPolicyError::Forbidden(m) => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            m,
            rid,
        ),
        AiPolicyError::InvalidInput(m) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "ui.state.error",
            m,
            rid,
        ),
        AiPolicyError::HighRiskActionNotPreauthorizable(m) => api_err(
            StatusCode::BAD_REQUEST,
            "HIGH_RISK_ACTION_NOT_PREAUTHORIZABLE",
            "ui.state.error",
            m,
            rid,
        ),
        AiPolicyError::ManualApprovalNotReusable(m) => api_err(
            StatusCode::CONFLICT,
            "MANUAL_APPROVAL_NOT_REUSABLE",
            "ui.state.error",
            m,
            rid,
        ),
        AiPolicyError::Conflict(m) => {
            api_err(StatusCode::CONFLICT, "CONFLICT", "ui.state.error", m, rid)
        }
        AiPolicyError::Db(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "system.error.internal",
            redact_secrets(&e.to_string()),
            rid,
        ),
        AiPolicyError::Sqlite(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "system.error.internal",
            redact_secrets(&e.to_string()),
            rid,
        ),
    }
}

async fn list_pre_authorizations(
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
        .ai_policy
        .list_preauths(&active.user_uid, is_root, &project_uid, None)
        .await
    {
        Ok(items) => with_private_headers(
            (StatusCode::OK, Json(json!({ "pre_authorizations": items }))).into_response(),
        ),
        Err(e) => map_policy_err(e, rid),
    }
}

async fn create_pre_authorization(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(project_uid): Path<String>,
    Json(body): Json<CreatePreAuthInput>,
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
        .ai_policy
        .create_preauth(&active.user_uid, is_root, &rid, &project_uid, body, None)
        .await
    {
        Ok(record) => with_private_headers(
            (
                StatusCode::CREATED,
                Json(json!({ "pre_authorization": record })),
            )
                .into_response(),
        ),
        Err(e) => map_policy_err(e, rid),
    }
}

async fn revoke_pre_authorization(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, preauth_uid)): Path<(String, String)>,
    body: Option<Json<RevokePreAuthInput>>,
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
        .ai_policy
        .revoke_preauth(
            &active.user_uid,
            is_root,
            &rid,
            &project_uid,
            &preauth_uid,
            input,
            None,
        )
        .await
    {
        Ok(record) => with_private_headers(
            (StatusCode::OK, Json(json!({ "pre_authorization": record }))).into_response(),
        ),
        Err(e) => map_policy_err(e, rid),
    }
}

async fn adjudicate_policy(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(project_uid): Path<String>,
    Json(body): Json<AdjudicatePolicyInput>,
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
        .ai_policy
        .adjudicate(&active.user_uid, is_root, &rid, &project_uid, body, None)
        .await
    {
        Ok(result) => with_private_headers(
            (StatusCode::OK, Json(json!({ "adjudication": result }))).into_response(),
        ),
        Err(e) => map_policy_err(e, rid),
    }
}

async fn list_adjudications(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(project_uid): Path<String>,
    Query(filter): Query<ListAdjudicationsFilter>,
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
        .ai_policy
        .list_adjudications(&active.user_uid, is_root, &project_uid, filter)
        .await
    {
        Ok(records) => with_private_headers(
            (StatusCode::OK, Json(json!({ "adjudications": records }))).into_response(),
        ),
        Err(e) => map_policy_err(e, rid),
    }
}

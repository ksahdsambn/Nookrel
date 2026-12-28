//! HTTP API routes for member offboarding/handover and Agent management (T048).

use crate::auth_api::{api_err, now_ms, request_id, require_active_session, require_services};
use crate::{WebState, with_private_headers};
use axum::extract::{Path, State};
use axum::http::{Extensions, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use nookrel_adapters::offboarding::OffboardingError;
use serde::Deserialize;

fn map_off_err(e: &OffboardingError, rid: String) -> Response {
    match e {
        OffboardingError::Forbidden => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            "administrator privilege required",
            rid,
        ),
        OffboardingError::NotFound => api_err(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "ui.state.not_found",
            "resource not found",
            rid,
        ),
        OffboardingError::LastAdminProtected => api_err(
            StatusCode::CONFLICT,
            "LAST_ADMIN_PROTECTED",
            "settings.error.last_admin_protected",
            "cannot disable last active root_admin",
            rid,
        ),
        OffboardingError::ServiceIdentityReconfirmRequired => api_err(
            StatusCode::CONFLICT,
            "SERVICE_IDENTITY_RECONFIRM_REQUIRED",
            "settings.agents.reconfirm_required",
            "service identity must be explicitly reconfirmed after owner departure before activation",
            rid,
        ),
        OffboardingError::InvalidInput(msg) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "system.error.internal",
            msg.clone(),
            rid,
        ),
        OffboardingError::Db(msg) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL_ERROR",
            "system.error.internal",
            msg.clone(),
            rid,
        ),
    }
}

async fn is_root_admin(svc: &crate::auth_api::AppServices, user_id: i64) -> bool {
    svc.sessions
        .get_user_profile_summary(user_id)
        .await
        .ok()
        .flatten()
        .is_some_and(|p| {
            p.team_role == "root_admin" && p.account_kind == "human" && p.status == "active"
        })
}

async fn preview_offboarding(
    State(state): State<WebState>,
    Path(user_uid): Path<String>,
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
    if !is_root_admin(&svc, active.user_id).await {
        return map_off_err(&OffboardingError::Forbidden, rid);
    }
    match svc.offboarding.preview_offboarding(&user_uid).await {
        Ok(p) => with_private_headers((StatusCode::OK, Json(p)).into_response()),
        Err(e) => map_off_err(&e, rid),
    }
}

#[derive(Debug, Deserialize)]
struct HandoverBody {
    handover_to_user_uid: String,
    #[serde(default = "default_true")]
    disable_member: bool,
}

fn default_true() -> bool {
    true
}

async fn execute_handover(
    State(state): State<WebState>,
    Path(user_uid): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<HandoverBody>,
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
    if !is_root_admin(&svc, active.user_id).await {
        return map_off_err(&OffboardingError::Forbidden, rid);
    }
    match svc
        .offboarding
        .execute_handover(
            &active.user_uid,
            &user_uid,
            &body.handover_to_user_uid,
            body.disable_member,
            &rid,
            now_ms(),
        )
        .await
    {
        Ok(res) => with_private_headers((StatusCode::OK, Json(res)).into_response()),
        Err(e) => map_off_err(&e, rid),
    }
}

async fn list_agents(
    State(state): State<WebState>,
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
    if !is_root_admin(&svc, active.user_id).await {
        return map_off_err(&OffboardingError::Forbidden, rid);
    }
    match svc.offboarding.list_agents().await {
        Ok(agents) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "agents": agents })),
            )
                .into_response(),
        ),
        Err(e) => map_off_err(&e, rid),
    }
}

#[derive(Debug, Deserialize)]
struct CreateAgentBody {
    display_name: String,
    responsibility: String,
    owner_user_uid: String,
    #[serde(default)]
    rest_enabled: bool,
    #[serde(default)]
    mcp_enabled: bool,
}

async fn create_agent(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<CreateAgentBody>,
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
    if !is_root_admin(&svc, active.user_id).await {
        return map_off_err(&OffboardingError::Forbidden, rid);
    }
    match svc
        .offboarding
        .create_agent(
            &active.user_uid,
            &body.display_name,
            &body.responsibility,
            &body.owner_user_uid,
            body.rest_enabled,
            body.mcp_enabled,
            &rid,
            now_ms(),
        )
        .await
    {
        Ok(agent) => with_private_headers((StatusCode::CREATED, Json(agent)).into_response()),
        Err(e) => map_off_err(&e, rid),
    }
}

#[derive(Debug, Deserialize)]
struct TransferOwnerBody {
    owner_user_uid: String,
}

async fn transfer_agent_owner(
    State(state): State<WebState>,
    Path(agent_uid): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<TransferOwnerBody>,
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
    if !is_root_admin(&svc, active.user_id).await {
        return map_off_err(&OffboardingError::Forbidden, rid);
    }
    match svc
        .offboarding
        .transfer_agent_owner(
            &active.user_uid,
            &agent_uid,
            &body.owner_user_uid,
            &rid,
            now_ms(),
        )
        .await
    {
        Ok(agent) => with_private_headers((StatusCode::OK, Json(agent)).into_response()),
        Err(e) => map_off_err(&e, rid),
    }
}

#[derive(Debug, Deserialize)]
struct AgentStatusBody {
    status: String,
}

async fn set_agent_status(
    State(state): State<WebState>,
    Path(agent_uid): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<AgentStatusBody>,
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
    if !is_root_admin(&svc, active.user_id).await {
        return map_off_err(&OffboardingError::Forbidden, rid);
    }
    match svc
        .offboarding
        .set_agent_status(&active.user_uid, &agent_uid, &body.status, &rid, now_ms())
        .await
    {
        Ok(agent) => with_private_headers((StatusCode::OK, Json(agent)).into_response()),
        Err(e) => map_off_err(&e, rid),
    }
}

#[derive(Debug, Deserialize)]
struct IssueCredBody {
    #[serde(default)]
    label: String,
}

async fn issue_agent_credential(
    State(state): State<WebState>,
    Path(agent_uid): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<IssueCredBody>,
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
    let root = is_root_admin(&svc, active.user_id).await;
    match svc
        .offboarding
        .issue_agent_credential(
            root,
            &active.user_uid,
            &agent_uid,
            &body.label,
            &rid,
            now_ms(),
        )
        .await
    {
        Ok(cred) => with_private_headers((StatusCode::CREATED, Json(cred)).into_response()),
        Err(e) => map_off_err(&e, rid),
    }
}

#[derive(Debug, Deserialize)]
struct AgentWebLoginBody {
    enabled: bool,
    #[serde(default)]
    username: Option<String>,
    #[serde(default)]
    password: Option<String>,
}

async fn configure_agent_web_login(
    State(state): State<WebState>,
    Path(agent_uid): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<AgentWebLoginBody>,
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
    if !is_root_admin(&svc, active.user_id).await {
        return map_off_err(&OffboardingError::Forbidden, rid);
    }
    match svc
        .offboarding
        .configure_agent_web_login(
            &active.user_uid,
            &agent_uid,
            body.enabled,
            body.username.as_deref(),
            body.password.as_deref(),
            &rid,
            now_ms(),
        )
        .await
    {
        Ok(res) => with_private_headers((StatusCode::OK, Json(res)).into_response()),
        Err(e) => map_off_err(&e, rid),
    }
}

#[derive(Debug, Deserialize)]
struct UpdateWorkspaceSettingsBody {
    workspace_name: String,
    default_locale: String,
    default_timezone: String,
}

async fn get_workspace_settings(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    if let Err(r) = require_active_session(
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
        return r;
    }
    match svc.offboarding.get_workspace_settings().await {
        Ok(settings) => with_private_headers((StatusCode::OK, Json(settings)).into_response()),
        Err(e) => map_off_err(&e, rid),
    }
}

async fn update_workspace_settings(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<UpdateWorkspaceSettingsBody>,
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
    if !is_root_admin(&svc, active.user_id).await {
        return map_off_err(&OffboardingError::Forbidden, rid);
    }
    match svc
        .offboarding
        .update_workspace_settings(
            &active.user_uid,
            &body.workspace_name,
            &body.default_locale,
            &body.default_timezone,
            &rid,
            now_ms(),
        )
        .await
    {
        Ok(settings) => with_private_headers((StatusCode::OK, Json(settings)).into_response()),
        Err(e) => map_off_err(&e, rid),
    }
}

pub fn offboarding_routes() -> Router<WebState> {
    Router::new()
        .route(
            "/api/v1/admin/workspace-settings",
            get(get_workspace_settings).post(update_workspace_settings),
        )
        .route(
            "/api/v1/admin/members/{user_uid}/offboarding-preview",
            get(preview_offboarding),
        )
        .route(
            "/api/v1/admin/members/{user_uid}/handover",
            post(execute_handover),
        )
        .route("/api/v1/agents", get(list_agents).post(create_agent))
        .route(
            "/api/v1/agents/{agent_uid}/owner",
            post(transfer_agent_owner),
        )
        .route("/api/v1/agents/{agent_uid}/status", post(set_agent_status))
        .route(
            "/api/v1/agents/{agent_uid}/credentials",
            post(issue_agent_credential),
        )
        .route(
            "/api/v1/agents/{agent_uid}/web-login",
            post(configure_agent_web_login),
        )
}

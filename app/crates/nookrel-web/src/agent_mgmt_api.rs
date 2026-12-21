//! Agent Management Center, API Management Overview & Allowlisted Project Member
//! Maintenance HTTP API (T139, PRD §11.1, §3.2#13, §10.3, §2.2#6).

use crate::auth_api::{
    AppServices, api_err, effective_allowed_origin, now_ms, request_id, require_active_session,
    require_services,
};
use crate::{WebState, with_private_headers};
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{Extensions, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use nookrel_adapters::agent_management::{
    AgentMgmtError, AgentProjectGrantInput, AgentWizardInput, DecideMemberChangeInput,
    IssueChannelTokenInput, RevokeTokenInput, RotateTokenInput, UpdateAgentConfigInput,
    UpsertMemberPolicyInput,
};
use nookrel_adapters::observability::redact_secrets;
use nookrel_adapters::session::ActiveSession;
use serde::Deserialize;
use serde_json::json;

pub fn agent_mgmt_routes() -> Router<WebState> {
    Router::new()
        .route("/api/v1/agents/wizard", post(create_agent_wizard))
        .route("/api/v1/agents/detailed", get(list_agents_detailed))
        .route("/api/v1/agents/{agent_uid}/detail", get(get_agent_detail))
        .route(
            "/api/v1/agents/{agent_uid}/config",
            post(update_agent_config),
        )
        .route(
            "/api/v1/agents/{agent_uid}/project-grants",
            post(set_agent_project_grant),
        )
        .route(
            "/api/v1/agents/{agent_uid}/test-connection",
            post(test_agent_connection),
        )
        .route(
            "/api/v1/agents/{agent_uid}/tokens",
            post(issue_channel_token),
        )
        .route(
            "/api/v1/agents/{agent_uid}/tokens/{token_uid}/rotate",
            post(rotate_agent_token),
        )
        .route(
            "/api/v1/agents/{agent_uid}/tokens/{token_uid}/revoke",
            post(revoke_agent_token),
        )
        .route(
            "/api/v1/agents/{agent_uid}/tokens/{token_uid}/reissue",
            post(reissue_agent_token),
        )
        .route(
            "/api/v1/agents/{agent_uid}/emergency-revoke",
            post(emergency_revoke_agent),
        )
        .route(
            "/api/v1/agents/{agent_uid}/reconfirm-service-identity",
            post(reconfirm_service_identity),
        )
        .route(
            "/api/v1/api-management/overview",
            get(get_api_management_overview),
        )
        .route(
            "/api/v1/projects/{project_uid}/agent-member-policies",
            get(list_member_policies).post(upsert_member_policy),
        )
        .route(
            "/api/v1/projects/{project_uid}/agent-member-changes",
            get(list_member_changes),
        )
        .route(
            "/api/v1/projects/agent-member-changes/{request_uid}/decide",
            post(decide_member_change),
        )
}

fn map_agent_mgmt_err(err: AgentMgmtError, rid: String) -> Response {
    match err {
        AgentMgmtError::CodedForbidden { code, message } => api_err(
            StatusCode::FORBIDDEN,
            code,
            "auth.error.forbidden",
            message,
            rid,
        ),
        AgentMgmtError::Forbidden(msg) => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            msg,
            rid,
        ),
        AgentMgmtError::NotFound(msg) => api_err(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "ui.state.not_found",
            msg,
            rid,
        ),
        AgentMgmtError::InvalidInput(msg) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "ui.state.error",
            msg,
            rid,
        ),
        AgentMgmtError::Conflict(msg) => {
            api_err(StatusCode::CONFLICT, "CONFLICT", "ui.state.error", msg, rid)
        }
        AgentMgmtError::Db(msg) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL_ERROR",
            "system.error.internal",
            redact_secrets(&msg),
            rid,
        ),
    }
}

async fn is_human_root_admin(svc: &AppServices, active: &ActiveSession) -> bool {
    if !active.account_kind.eq_ignore_ascii_case("human") {
        return false;
    }
    svc.sessions
        .get_user_profile_summary(active.user_id)
        .await
        .ok()
        .flatten()
        .is_some_and(|p| p.team_role == "root_admin")
}

fn parse_optional_json<T: serde::de::DeserializeOwned>(
    bytes: &Bytes,
    default_fn: impl FnOnce() -> T,
    rid: &str,
) -> Result<T, Response> {
    if bytes.is_empty() || bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(default_fn());
    }
    serde_json::from_slice(bytes).map_err(|e| {
        api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "ui.state.error",
            format!("invalid JSON body: {e}"),
            rid.to_owned(),
        )
    })
}

async fn create_agent_wizard(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<AgentWizardInput>,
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
    let origin = effective_allowed_origin(&state, &svc, &headers, &extensions);
    match svc
        .agent_management
        .create_agent_wizard(&active.user_uid, body, &origin, &rid, now_ms())
        .await
    {
        Ok(result) => with_private_headers((StatusCode::CREATED, Json(result)).into_response()),
        Err(e) => map_agent_mgmt_err(e, rid),
    }
}

async fn list_agents_detailed(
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
    if !is_human_root_admin(&svc, &active).await {
        return map_agent_mgmt_err(
            AgentMgmtError::Forbidden("root_admin privilege required".to_owned()),
            rid,
        );
    }
    let origin = effective_allowed_origin(&state, &svc, &headers, &extensions);
    match svc
        .agent_management
        .list_agents_detailed(&origin, now_ms())
        .await
    {
        Ok(agents) => with_private_headers(
            (StatusCode::OK, Json(json!({ "agents": agents }))).into_response(),
        ),
        Err(e) => map_agent_mgmt_err(e, rid),
    }
}

async fn get_agent_detail(
    State(state): State<WebState>,
    Path(agent_uid): Path<String>,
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
    if !is_human_root_admin(&svc, &active).await {
        return map_agent_mgmt_err(
            AgentMgmtError::Forbidden("root_admin privilege required".to_owned()),
            rid,
        );
    }
    let origin = effective_allowed_origin(&state, &svc, &headers, &extensions);
    match svc
        .agent_management
        .get_agent_detail(&agent_uid, &origin, now_ms())
        .await
    {
        Ok(detail) => with_private_headers((StatusCode::OK, Json(detail)).into_response()),
        Err(e) => map_agent_mgmt_err(e, rid),
    }
}

async fn update_agent_config(
    State(state): State<WebState>,
    Path(agent_uid): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<UpdateAgentConfigInput>,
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
    let origin = effective_allowed_origin(&state, &svc, &headers, &extensions);
    match svc
        .agent_management
        .update_agent_config(&active.user_uid, &agent_uid, body, &origin, &rid, now_ms())
        .await
    {
        Ok(detail) => with_private_headers((StatusCode::OK, Json(detail)).into_response()),
        Err(e) => map_agent_mgmt_err(e, rid),
    }
}

async fn set_agent_project_grant(
    State(state): State<WebState>,
    Path(agent_uid): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<AgentProjectGrantInput>,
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
    let origin = effective_allowed_origin(&state, &svc, &headers, &extensions);
    match svc
        .agent_management
        .set_agent_project_grant(&active.user_uid, &agent_uid, body, &origin, &rid, now_ms())
        .await
    {
        Ok(detail) => with_private_headers((StatusCode::OK, Json(detail)).into_response()),
        Err(e) => map_agent_mgmt_err(e, rid),
    }
}

async fn test_agent_connection(
    State(state): State<WebState>,
    Path(agent_uid): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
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
    let origin = effective_allowed_origin(&state, &svc, &headers, &extensions);
    match svc
        .agent_management
        .test_agent_connection(&active.user_uid, &agent_uid, &origin, &rid, now_ms())
        .await
    {
        Ok(result) => with_private_headers((StatusCode::OK, Json(result)).into_response()),
        Err(e) => map_agent_mgmt_err(e, rid),
    }
}

async fn issue_channel_token(
    State(state): State<WebState>,
    Path(agent_uid): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<IssueChannelTokenInput>,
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
    let origin = effective_allowed_origin(&state, &svc, &headers, &extensions);
    match svc
        .agent_management
        .issue_channel_token(&active.user_uid, &agent_uid, body, &origin, &rid, now_ms())
        .await
    {
        Ok(issued) => with_private_headers((StatusCode::CREATED, Json(issued)).into_response()),
        Err(e) => map_agent_mgmt_err(e, rid),
    }
}

async fn rotate_agent_token(
    State(state): State<WebState>,
    Path((agent_uid, token_uid)): Path<(String, String)>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    body_bytes: Bytes,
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
    let body: RotateTokenInput = match parse_optional_json(
        &body_bytes,
        || RotateTokenInput {
            ttl_days: None,
            label: None,
            revoke_old_immediately: true,
        },
        &rid,
    ) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let origin = effective_allowed_origin(&state, &svc, &headers, &extensions);
    match svc
        .agent_management
        .rotate_token(
            &active.user_uid,
            &agent_uid,
            &token_uid,
            body,
            &origin,
            &rid,
            now_ms(),
        )
        .await
    {
        Ok(issued) => with_private_headers((StatusCode::CREATED, Json(issued)).into_response()),
        Err(e) => map_agent_mgmt_err(e, rid),
    }
}

async fn revoke_agent_token(
    State(state): State<WebState>,
    Path((agent_uid, token_uid)): Path<(String, String)>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    body_bytes: Bytes,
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
    let body: RevokeTokenInput = match parse_optional_json(
        &body_bytes,
        || RevokeTokenInput {
            reason: String::new(),
        },
        &rid,
    ) {
        Ok(v) => v,
        Err(r) => return r,
    };
    match svc
        .agent_management
        .revoke_single_token(
            &active.user_uid,
            &agent_uid,
            &token_uid,
            &body.reason,
            &rid,
            now_ms(),
        )
        .await
    {
        Ok(meta) => with_private_headers((StatusCode::OK, Json(meta)).into_response()),
        Err(e) => map_agent_mgmt_err(e, rid),
    }
}

#[derive(Debug, Default, Deserialize)]
struct ReissueTokenBody {
    #[serde(default)]
    ttl_days: Option<i64>,
}

async fn reissue_agent_token(
    State(state): State<WebState>,
    Path((agent_uid, token_uid)): Path<(String, String)>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    body_bytes: Bytes,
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
    let body: ReissueTokenBody =
        match parse_optional_json(&body_bytes, ReissueTokenBody::default, &rid) {
            Ok(v) => v,
            Err(r) => return r,
        };
    let origin = effective_allowed_origin(&state, &svc, &headers, &extensions);
    match svc
        .agent_management
        .reissue_lost_token(
            &active.user_uid,
            &agent_uid,
            &token_uid,
            body.ttl_days,
            &origin,
            &rid,
            now_ms(),
        )
        .await
    {
        Ok(issued) => with_private_headers((StatusCode::CREATED, Json(issued)).into_response()),
        Err(e) => map_agent_mgmt_err(e, rid),
    }
}

async fn emergency_revoke_agent(
    State(state): State<WebState>,
    Path(agent_uid): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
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
        .agent_management
        .emergency_revoke_agent(&active.user_uid, &agent_uid, &rid, now_ms())
        .await
    {
        Ok(val) => with_private_headers((StatusCode::OK, Json(val)).into_response()),
        Err(e) => map_agent_mgmt_err(e, rid),
    }
}

async fn get_api_management_overview(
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
    if !is_human_root_admin(&svc, &active).await {
        return map_agent_mgmt_err(
            AgentMgmtError::Forbidden("root_admin privilege required".to_owned()),
            rid,
        );
    }
    let origin = effective_allowed_origin(&state, &svc, &headers, &extensions);
    match svc
        .agent_management
        .get_api_management_overview(&origin, now_ms())
        .await
    {
        Ok(overview) => with_private_headers((StatusCode::OK, Json(overview)).into_response()),
        Err(e) => map_agent_mgmt_err(e, rid),
    }
}

async fn list_member_policies(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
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
    if let Err(e) = svc
        .agent_management
        .assert_human_project_or_root_admin(&active.user_uid, &project_uid)
        .await
    {
        return map_agent_mgmt_err(e, rid);
    }
    match svc
        .agent_management
        .list_member_policies(&project_uid)
        .await
    {
        Ok(policies) => with_private_headers(
            (StatusCode::OK, Json(json!({ "policies": policies }))).into_response(),
        ),
        Err(e) => map_agent_mgmt_err(e, rid),
    }
}

async fn upsert_member_policy(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<UpsertMemberPolicyInput>,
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
        .agent_management
        .upsert_member_policy(&active.user_uid, &project_uid, body, &rid, now_ms())
        .await
    {
        Ok(rec) => with_private_headers((StatusCode::OK, Json(rec)).into_response()),
        Err(e) => map_agent_mgmt_err(e, rid),
    }
}

async fn list_member_changes(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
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
    if let Err(e) = svc
        .agent_management
        .assert_human_project_or_root_admin(&active.user_uid, &project_uid)
        .await
    {
        return map_agent_mgmt_err(e, rid);
    }
    match svc
        .agent_management
        .list_member_change_requests(&project_uid, None)
        .await
    {
        Ok(requests) => with_private_headers(
            (StatusCode::OK, Json(json!({ "requests": requests }))).into_response(),
        ),
        Err(e) => map_agent_mgmt_err(e, rid),
    }
}

async fn decide_member_change(
    State(state): State<WebState>,
    Path(request_uid): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<DecideMemberChangeInput>,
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
        .agent_management
        .decide_agent_member_change(&active.user_uid, &request_uid, body, &rid, now_ms())
        .await
    {
        Ok(rec) => with_private_headers((StatusCode::OK, Json(rec)).into_response()),
        Err(e) => map_agent_mgmt_err(e, rid),
    }
}

async fn reconfirm_service_identity(
    State(state): State<WebState>,
    Path(agent_uid): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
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
    let origin = effective_allowed_origin(&state, &svc, &headers, &extensions);
    match svc
        .agent_management
        .reconfirm_service_identity(&active.user_uid, &agent_uid, &origin, &rid, now_ms())
        .await
    {
        Ok(detail) => with_private_headers((StatusCode::OK, Json(detail)).into_response()),
        Err(e) => map_agent_mgmt_err(e, rid),
    }
}

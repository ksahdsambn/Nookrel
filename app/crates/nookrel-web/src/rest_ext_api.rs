//! External Agent REST API v1 Gateway (`/api/v1/ext/**`) & OpenAPI 3.1 Discovery
//! (`/api/v1/openapi.json`) (T129–T134, PRD §11.1 & §11.2).
//!
//! Guarantees:
//! - Strict Bearer-token channel isolation (`RestAgentAuth`): only valid `rest` Agent
//!   tokens (`Authorization: Bearer <token>`) are accepted. Missing/malformed tokens ->
//!   `401 UNAUTHORIZED`, revoked/disabled -> `401 TOKEN_REVOKED`, expired -> `401 TOKEN_EXPIRED`,
//!   and MCP tokens / web session cookies / model API keys -> `403 CHANNEL_MISMATCH`.
//! - Bilingual structured error envelopes (`zh-CN` / `en`) following PRD §2.3 priority
//!   (`X-Nookrel-Locale` > `Accept-Language` > `agent.locale` > `zh-CN`) with invariant
//!   `code`, `message_id`, `retryable`, and `request_id`.
//! - Per-`(agent_uid, token_uid)` sliding-window rate limiting with `X-RateLimit-Limit`,
//!   `X-RateLimit-Remaining`, `X-RateLimit-Reset`, and `Retry-After` on `429 RATE_LIMITED`.
//! - SQLite-backed `Idempotency-Key` replay (`X-Idempotency-Replayed: true|false`) and
//!   `409 IDEMPOTENCY_KEY_CONFLICT`.
//! - Cursor-paginated collections with strict `1..=100` limit validation and expiring
//!   controlled large-result references (`ext_result_refs`, `410 RESULT_REF_EXPIRED`).

use crate::auth_api::{AppServices, now_ms, request_id, require_active_session, require_services};
use crate::{WebState, with_private_headers};
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{Extensions, HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use nookrel_adapters::agent_dispatch::{DEFAULT_POLL_AFTER_SECS, SubmitDeliveryInput};
use nookrel_adapters::agent_management::RequestMemberChangeInput;
use nookrel_adapters::external_ops::{
    ApproveProjectRequestInput, CreateProjectRequestInput, EXT_API_VERSION, ExtActivityQuery,
    ExtCompleteTaskInput, ExtCreateCommentInput, ExtCreateDocInput, ExtCreateTaskInput,
    ExtDocLocalEditInput, ExtEchoInput, ExtListTasksQuery, ExtProgressQuery, ExtSearchQuery,
    ExtUpdateTaskInput, ExternalCaller, ExternalOpsError, ExternalOpsService, RateLimitStatus,
    RejectProjectRequestInput,
};
use nookrel_adapters::observability::record_denied_audit;
use nookrel_contracts::Locale;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

pub fn rest_ext_routes() -> Router<WebState> {
    Router::new()
        .route("/api/v1/openapi.json", get(get_openapi_spec))
        .route("/api/v1/ext/meta", get(ext_get_meta))
        .route("/api/v1/ext/agent/tasks/poll", get(ext_poll_agent_tasks))
        .route("/api/v1/ext/projects", get(ext_list_projects))
        .route(
            "/api/v1/ext/projects/creation-requests",
            post(ext_create_project_request),
        )
        .route(
            "/api/v1/ext/projects/creation-requests/{request_uid}",
            get(ext_get_project_creation_request),
        )
        .route("/api/v1/ext/projects/{project_uid}", get(ext_get_project))
        .route(
            "/api/v1/ext/projects/{project_uid}/progress",
            get(ext_get_project_progress),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/activity",
            get(ext_list_project_activity),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/member-changes",
            get(ext_list_member_changes).post(ext_request_member_change),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/tasks",
            get(ext_list_tasks).post(ext_create_task),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/tasks/{task_uid}",
            get(ext_get_task).patch(ext_update_task),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/tasks/{task_uid}/complete",
            post(ext_complete_task),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/tasks/{task_uid}/claim",
            post(ext_claim_agent_task),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/tasks/{task_uid}/renew",
            post(ext_renew_agent_task_lease),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/tasks/{task_uid}/progress",
            post(ext_report_agent_task_progress),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/tasks/{task_uid}/block",
            post(ext_block_agent_task),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/tasks/{task_uid}/pause-approval",
            post(ext_pause_agent_task_approval),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/tasks/{task_uid}/deliver",
            post(ext_submit_agent_task_delivery),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/tasks/{task_uid}/deliveries",
            get(ext_list_agent_task_deliveries),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/tasks/{task_uid}/comments",
            get(ext_list_task_comments).post(ext_create_task_comment),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/docs",
            get(ext_list_docs).post(ext_create_doc),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/docs/{doc_uid}",
            get(ext_get_doc),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/docs/{doc_uid}/blocks",
            get(ext_read_doc_blocks),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/docs/{doc_uid}/diff-preview",
            post(ext_preview_doc_diff),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/docs/{doc_uid}/local-edit",
            post(ext_local_edit_doc),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/docs/{doc_uid}/versions",
            get(ext_list_doc_versions),
        )
        .route("/api/v1/ext/search", get(ext_search))
        .route("/api/v1/ext/ping-items", get(ext_list_ping_items))
        .route("/api/v1/ext/echo-idempotent", post(ext_echo_idempotent))
        .route("/api/v1/ext/result-refs", post(ext_create_result_ref))
        .route("/api/v1/ext/result-refs/{ref_uid}", get(ext_get_result_ref))
        .route(
            "/api/v1/projects/creation-requests",
            get(human_list_project_creation_requests),
        )
        .route(
            "/api/v1/projects/creation-requests/{request_uid}/approve",
            post(human_approve_project_creation_request),
        )
        .route(
            "/api/v1/projects/creation-requests/{request_uid}/reject",
            post(human_reject_project_creation_request),
        )
        .merge(crate::rest_ext_tables_api::rest_ext_tables_routes())
        .merge(crate::rest_ext_workbooks_api::rest_ext_workbooks_routes())
        .merge(crate::rest_ext_files_exec_api::rest_ext_files_exec_routes())
}

/// Authenticated External REST Agent caller context + rate-limit receipt + request ID.
pub(crate) struct RestAgentAuth {
    pub caller: ExternalCaller,
    pub rate_limit: RateLimitStatus,
    pub request_id: String,
}

pub(crate) fn extract_request_lang(headers: &HeaderMap) -> Option<String> {
    if let Some(raw) = headers
        .get("x-nookrel-locale")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(raw.to_owned());
    }
    headers
        .get(header::ACCEPT_LANGUAGE)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

pub(crate) fn extract_bearer_token(headers: &HeaderMap) -> Result<Option<String>, ()> {
    let Some(raw) = headers.get(header::AUTHORIZATION) else {
        return Ok(None);
    };
    let Ok(val) = raw.to_str() else {
        return Err(());
    };
    let trimmed = val.trim();
    if trimmed.len() <= 7 {
        return Err(());
    }
    let (scheme, rest) = trimmed.split_at(7);
    if !scheme.eq_ignore_ascii_case("bearer ") {
        return Err(());
    }
    let token = rest.trim();
    if token.is_empty() {
        return Err(());
    }
    Ok(Some(token.to_owned()))
}

pub(crate) fn has_web_session_cookie(headers: &HeaderMap) -> bool {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .any(|c| c.contains("nookrel_session="))
}

pub(crate) fn set_header_str(resp: &mut Response, name: &'static str, value: &str) {
    if let Ok(hv) = HeaderValue::from_str(value) {
        resp.headers_mut().insert(HeaderName::from_static(name), hv);
    }
}

pub(crate) fn attach_standard_ext_headers(
    mut resp: Response,
    rid: &str,
    locale: Locale,
    rate_limit: Option<RateLimitStatus>,
) -> Response {
    set_header_str(&mut resp, "x-request-id", rid);
    set_header_str(&mut resp, "content-language", locale.as_tag());
    if let Some(rl) = rate_limit {
        set_header_str(&mut resp, "x-ratelimit-limit", &rl.limit.to_string());
        set_header_str(
            &mut resp,
            "x-ratelimit-remaining",
            &rl.remaining.to_string(),
        );
        set_header_str(
            &mut resp,
            "x-ratelimit-reset",
            &rl.reset_epoch_s.to_string(),
        );
        if rl.retry_after_secs > 0 {
            set_header_str(&mut resp, "retry-after", &rl.retry_after_secs.to_string());
        }
    }
    with_private_headers(resp)
}

pub(crate) fn ext_error_response(
    err: ExternalOpsError,
    locale: Locale,
    rid: &str,
    rate_limit: Option<RateLimitStatus>,
) -> Response {
    let effective_rl = match &err {
        ExternalOpsError::RateLimited {
            limit,
            reset_epoch_s,
            retry_after_secs,
        } => Some(RateLimitStatus {
            limit: *limit,
            remaining: 0,
            reset_epoch_s: *reset_epoch_s,
            retry_after_secs: *retry_after_secs,
        }),
        _ => rate_limit,
    };
    let (status_u16, payload) = err.to_api_payload(locale, rid);
    let status = StatusCode::from_u16(status_u16).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let resp = (status, Json(payload)).into_response();
    attach_standard_ext_headers(resp, rid, locale, effective_rl)
}

pub(crate) fn ext_json_response<T: serde::Serialize>(
    status: StatusCode,
    body: &T,
    auth: &RestAgentAuth,
) -> Response {
    let resp = (status, Json(body)).into_response();
    attach_standard_ext_headers(
        resp,
        &auth.request_id,
        auth.caller.effective_locale,
        Some(auth.rate_limit),
    )
}

pub(crate) async fn require_rest_agent(
    state: &WebState,
    headers: &HeaderMap,
) -> Result<(Arc<AppServices>, RestAgentAuth), Response> {
    let rid = request_id(headers);
    let req_lang = extract_request_lang(headers);
    let fallback_locale = ExternalOpsService::resolve_ext_locale(req_lang.as_deref(), None);

    let services = match require_services(state, &rid) {
        Ok(s) => s,
        Err(_) => {
            return Err(ext_error_response(
                ExternalOpsError::Internal("services unavailable".to_owned()),
                fallback_locale,
                &rid,
                None,
            ));
        }
    };

    let raw_token = match extract_bearer_token(headers) {
        Ok(Some(tok)) => tok,
        Ok(None) => {
            if has_web_session_cookie(headers) {
                let rid_audit = rid.clone();
                let _ = services
                    .pool
                    .write(move |conn| {
                        let _ = record_denied_audit(
                            conn,
                            &rid_audit,
                            "ext_anonymous",
                            "ext.auth_channel_mismatch",
                            "expected=rest actual=web_session_cookie",
                        );
                        Ok(())
                    })
                    .await;
                return Err(ext_error_response(
                    ExternalOpsError::ChannelMismatch {
                        expected: "rest".to_owned(),
                        actual: "web_session".to_owned(),
                    },
                    fallback_locale,
                    &rid,
                    None,
                ));
            }
            return Err(ext_error_response(
                ExternalOpsError::Unauthorized("missing Authorization Bearer header".to_owned()),
                fallback_locale,
                &rid,
                None,
            ));
        }
        Err(()) => {
            return Err(ext_error_response(
                ExternalOpsError::Unauthorized(
                    "malformed Authorization header; expected Bearer token".to_owned(),
                ),
                fallback_locale,
                &rid,
                None,
            ));
        }
    };

    let caller = match services
        .external_ops
        .verify_rest_caller(&raw_token, req_lang.as_deref(), &rid, None)
        .await
    {
        Ok(c) => c,
        Err(e) => return Err(ext_error_response(e, fallback_locale, &rid, None)),
    };

    let rate_limit = match services.external_ops.check_rate_limit(&caller, None) {
        Ok(rl) => rl,
        Err(e) => {
            return Err(ext_error_response(e, caller.effective_locale, &rid, None));
        }
    };

    Ok((
        services,
        RestAgentAuth {
            caller,
            rate_limit,
            request_id: rid,
        },
    ))
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct RawCursorQuery {
    #[serde(default)]
    pub(crate) cursor: Option<String>,
    #[serde(default)]
    pub(crate) limit: Option<String>,
}

pub(crate) fn parse_optional_limit(raw: Option<&str>) -> Result<Option<usize>, ExternalOpsError> {
    let Some(s) = raw.map(str::trim).filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    let parsed = s.parse::<usize>().map_err(|_| {
        ExternalOpsError::Validation("limit must be an integer between 1 and 100".to_owned())
    })?;
    Ok(Some(parsed))
}

#[derive(Debug, Deserialize)]
struct CreateResultRefBody {
    project_uid: String,
    #[serde(default)]
    content_type: Option<String>,
    #[serde(default)]
    payload: Value,
    #[serde(default)]
    ttl_secs: Option<i64>,
}

async fn ext_get_meta(State(state): State<WebState>, headers: HeaderMap) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let meta = services
        .external_ops
        .build_meta(&auth.caller, auth.rate_limit);
    let _ = services
        .agent_management
        .record_call_log(
            &auth.caller.agent_uid,
            Some(&auth.caller.token_uid),
            "rest",
            "GET /api/v1/ext/meta",
            None,
            "allowed",
            200,
            &auth.request_id,
            now_ms(),
        )
        .await;
    ext_json_response(StatusCode::OK, &meta, &auth)
}

async fn ext_list_projects(
    State(state): State<WebState>,
    headers: HeaderMap,
    Query(query): Query<RawCursorQuery>,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let limit = match parse_optional_limit(query.limit.as_deref()) {
        Ok(v) => v,
        Err(e) => {
            return ext_error_response(
                e,
                auth.caller.effective_locale,
                &auth.request_id,
                Some(auth.rate_limit),
            );
        }
    };
    match services
        .external_ops
        .list_authorized_projects_page(&auth.caller, query.cursor.as_deref(), limit)
        .await
    {
        Ok(page) => {
            let _ = services
                .agent_management
                .record_call_log(
                    &auth.caller.agent_uid,
                    Some(&auth.caller.token_uid),
                    "rest",
                    "GET /api/v1/ext/projects",
                    None,
                    "allowed",
                    200,
                    &auth.request_id,
                    now_ms(),
                )
                .await;
            ext_json_response(StatusCode::OK, &page, &auth)
        }
        Err(e) => {
            let (status_u16, _) = e.to_api_payload(auth.caller.effective_locale, &auth.request_id);
            let _ = services
                .agent_management
                .record_call_log(
                    &auth.caller.agent_uid,
                    Some(&auth.caller.token_uid),
                    "rest",
                    "GET /api/v1/ext/projects",
                    None,
                    if status_u16 == 403 { "denied" } else { "error" },
                    i64::from(status_u16),
                    &auth.request_id,
                    now_ms(),
                )
                .await;
            ext_error_response(
                e,
                auth.caller.effective_locale,
                &auth.request_id,
                Some(auth.rate_limit),
            )
        }
    }
}

async fn ext_request_member_change(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path(project_uid): Path<String>,
    body_bytes: Bytes,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let clean_puid = project_uid.trim();
    if auth
        .caller
        .scoped_project_uid
        .as_deref()
        .is_some_and(|sp| sp != clean_puid)
    {
        let _ = services
            .agent_management
            .record_call_log(
                &auth.caller.agent_uid,
                Some(&auth.caller.token_uid),
                "rest",
                "POST /api/v1/ext/projects/{project_uid}/member-changes",
                Some(clean_puid),
                "denied",
                404,
                &auth.request_id,
                now_ms(),
            )
            .await;
        return ext_error_response(
            ExternalOpsError::NotFound("project not found".to_owned()),
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        );
    }
    let input: RequestMemberChangeInput = match serde_json::from_slice(&body_bytes) {
        Ok(v) => v,
        Err(_) => {
            return ext_error_response(
                ExternalOpsError::Validation("invalid JSON request body".to_owned()),
                auth.caller.effective_locale,
                &auth.request_id,
                Some(auth.rate_limit),
            );
        }
    };
    match services
        .agent_management
        .request_agent_member_change(
            &auth.caller.agent_uid,
            "rest",
            clean_puid,
            input,
            &auth.request_id,
            now_ms(),
        )
        .await
    {
        Ok(rec) => {
            let _ = services
                .agent_management
                .record_call_log(
                    &auth.caller.agent_uid,
                    Some(&auth.caller.token_uid),
                    "rest",
                    "POST /api/v1/ext/projects/{project_uid}/member-changes",
                    Some(clean_puid),
                    "allowed",
                    201,
                    &auth.request_id,
                    now_ms(),
                )
                .await;
            ext_json_response(StatusCode::CREATED, &json!({ "request": rec }), &auth)
        }
        Err(e) => {
            let ext_err = ExternalOpsError::from(e);
            let (status_u16, _) =
                ext_err.to_api_payload(auth.caller.effective_locale, &auth.request_id);
            let _ = services
                .agent_management
                .record_call_log(
                    &auth.caller.agent_uid,
                    Some(&auth.caller.token_uid),
                    "rest",
                    "POST /api/v1/ext/projects/{project_uid}/member-changes",
                    Some(clean_puid),
                    if status_u16 == 403 { "denied" } else { "error" },
                    i64::from(status_u16),
                    &auth.request_id,
                    now_ms(),
                )
                .await;
            ext_error_response(
                ext_err,
                auth.caller.effective_locale,
                &auth.request_id,
                Some(auth.rate_limit),
            )
        }
    }
}

async fn ext_list_member_changes(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path(project_uid): Path<String>,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let clean_puid = project_uid.trim();
    if auth
        .caller
        .scoped_project_uid
        .as_deref()
        .is_some_and(|sp| sp != clean_puid)
    {
        return ext_error_response(
            ExternalOpsError::NotFound("project not found".to_owned()),
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        );
    }
    let Some(grant) = auth
        .caller
        .grants
        .iter()
        .find(|g| g.project_uid == clean_puid)
    else {
        let _ = services
            .agent_management
            .record_call_log(
                &auth.caller.agent_uid,
                Some(&auth.caller.token_uid),
                "rest",
                "GET /api/v1/ext/projects/{project_uid}/member-changes",
                Some(clean_puid),
                "denied",
                404,
                &auth.request_id,
                now_ms(),
            )
            .await;
        return ext_error_response(
            ExternalOpsError::NotFound("project not found".to_owned()),
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        );
    };
    if !grant.granted_actions.iter().any(|a| a == "member_manage") {
        let _ = services
            .agent_management
            .record_call_log(
                &auth.caller.agent_uid,
                Some(&auth.caller.token_uid),
                "rest",
                "GET /api/v1/ext/projects/{project_uid}/member-changes",
                Some(clean_puid),
                "denied",
                403,
                &auth.request_id,
                now_ms(),
            )
            .await;
        return ext_error_response(
            ExternalOpsError::CodedForbidden {
                code: "MEMBER_MANAGE_NOT_GRANTED",
                detail: "agent lacks explicit member_manage grant on this project".to_owned(),
            },
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        );
    }
    match services
        .agent_management
        .list_member_change_requests(clean_puid, Some(&auth.caller.agent_uid))
        .await
    {
        Ok(requests) => {
            let _ = services
                .agent_management
                .record_call_log(
                    &auth.caller.agent_uid,
                    Some(&auth.caller.token_uid),
                    "rest",
                    "GET /api/v1/ext/projects/{project_uid}/member-changes",
                    Some(clean_puid),
                    "allowed",
                    200,
                    &auth.request_id,
                    now_ms(),
                )
                .await;
            ext_json_response(StatusCode::OK, &json!({ "requests": requests }), &auth)
        }
        Err(e) => {
            let ext_err = ExternalOpsError::from(e);
            let (status_u16, _) =
                ext_err.to_api_payload(auth.caller.effective_locale, &auth.request_id);
            let _ = services
                .agent_management
                .record_call_log(
                    &auth.caller.agent_uid,
                    Some(&auth.caller.token_uid),
                    "rest",
                    "GET /api/v1/ext/projects/{project_uid}/member-changes",
                    Some(clean_puid),
                    "error",
                    i64::from(status_u16),
                    &auth.request_id,
                    now_ms(),
                )
                .await;
            ext_error_response(
                ext_err,
                auth.caller.effective_locale,
                &auth.request_id,
                Some(auth.rate_limit),
            )
        }
    }
}

#[derive(Debug, Default, Deserialize)]
struct RawPollAgentTasksQuery {
    #[serde(default)]
    project_uid: Option<String>,
    #[serde(default)]
    limit: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct ExtClaimTaskBody {
    #[serde(default)]
    holder_id: Option<String>,
    #[serde(default)]
    lease_ttl_secs: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct ExtRenewLeaseBody {
    lease_token: String,
    lease_generation: i64,
    #[serde(default)]
    lease_ttl_secs: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct ExtProgressBody {
    lease_token: String,
    lease_generation: i64,
    percent: i64,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    step_name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ExtBlockTaskBody {
    lease_token: String,
    lease_generation: i64,
    kind: String,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    next_step: Option<String>,
    #[serde(default)]
    missing_permissions: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct ExtPauseApprovalBody {
    lease_token: String,
    lease_generation: i64,
    approval_uid: String,
    #[serde(default)]
    summary: Option<String>,
}

async fn ext_poll_agent_tasks(
    State(state): State<WebState>,
    headers: HeaderMap,
    Query(query): Query<RawPollAgentTasksQuery>,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let limit = match parse_optional_limit(query.limit.as_deref()) {
        Ok(v) => v,
        Err(e) => {
            return ext_error_response(
                e,
                auth.caller.effective_locale,
                &auth.request_id,
                Some(auth.rate_limit),
            );
        }
    };
    let proj_filter = query
        .project_uid
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match services
        .agent_dispatch
        .poll_pending_dispatches(
            &auth.caller.agent_uid,
            auth.caller.scoped_project_uid.as_deref(),
            proj_filter,
            limit,
            now_ms(),
        )
        .await
    {
        Ok(items) => {
            let _ = services
                .agent_management
                .record_call_log(
                    &auth.caller.agent_uid,
                    Some(&auth.caller.token_uid),
                    "rest",
                    "GET /api/v1/ext/agent/tasks/poll",
                    proj_filter,
                    "allowed",
                    200,
                    &auth.request_id,
                    now_ms(),
                )
                .await;
            ext_json_response(
                StatusCode::OK,
                &json!({
                    "items": items,
                    "poll_after_secs": DEFAULT_POLL_AFTER_SECS,
                }),
                &auth,
            )
        }
        Err(e) => {
            let ext_err = ExternalOpsError::from(e);
            let (status_u16, _) =
                ext_err.to_api_payload(auth.caller.effective_locale, &auth.request_id);
            let _ = services
                .agent_management
                .record_call_log(
                    &auth.caller.agent_uid,
                    Some(&auth.caller.token_uid),
                    "rest",
                    "GET /api/v1/ext/agent/tasks/poll",
                    proj_filter,
                    if status_u16 == 403 { "denied" } else { "error" },
                    i64::from(status_u16),
                    &auth.request_id,
                    now_ms(),
                )
                .await;
            ext_error_response(
                ext_err,
                auth.caller.effective_locale,
                &auth.request_id,
                Some(auth.rate_limit),
            )
        }
    }
}

async fn ext_claim_agent_task(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, task_uid)): Path<(String, String)>,
    body_bytes: Bytes,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let input: ExtClaimTaskBody =
        if body_bytes.is_empty() || body_bytes.iter().all(u8::is_ascii_whitespace) {
            ExtClaimTaskBody::default()
        } else {
            match serde_json::from_slice(&body_bytes) {
                Ok(v) => v,
                Err(_) => {
                    return ext_error_response(
                        ExternalOpsError::Validation("invalid JSON request body".to_owned()),
                        auth.caller.effective_locale,
                        &auth.request_id,
                        Some(auth.rate_limit),
                    );
                }
            }
        };
    let clean_puid = project_uid.trim();
    match services
        .agent_dispatch
        .claim_dispatch(
            &auth.caller.agent_uid,
            auth.caller.scoped_project_uid.as_deref(),
            "rest",
            clean_puid,
            task_uid.trim(),
            input.holder_id.as_deref(),
            input.lease_ttl_secs,
            &auth.request_id,
            now_ms(),
        )
        .await
    {
        Ok(receipt) => {
            let _ = services
                .agent_management
                .record_call_log(
                    &auth.caller.agent_uid,
                    Some(&auth.caller.token_uid),
                    "rest",
                    "POST /api/v1/ext/projects/{project_uid}/tasks/{task_uid}/claim",
                    Some(clean_puid),
                    "allowed",
                    200,
                    &auth.request_id,
                    now_ms(),
                )
                .await;
            ext_json_response(StatusCode::OK, &receipt, &auth)
        }
        Err(e) => {
            let ext_err = ExternalOpsError::from(e);
            let (status_u16, _) =
                ext_err.to_api_payload(auth.caller.effective_locale, &auth.request_id);
            let _ = services
                .agent_management
                .record_call_log(
                    &auth.caller.agent_uid,
                    Some(&auth.caller.token_uid),
                    "rest",
                    "POST /api/v1/ext/projects/{project_uid}/tasks/{task_uid}/claim",
                    Some(clean_puid),
                    if status_u16 == 403 { "denied" } else { "error" },
                    i64::from(status_u16),
                    &auth.request_id,
                    now_ms(),
                )
                .await;
            ext_error_response(
                ext_err,
                auth.caller.effective_locale,
                &auth.request_id,
                Some(auth.rate_limit),
            )
        }
    }
}

async fn ext_renew_agent_task_lease(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, task_uid)): Path<(String, String)>,
    body_bytes: Bytes,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let input: ExtRenewLeaseBody = match serde_json::from_slice(&body_bytes) {
        Ok(v) => v,
        Err(_) => {
            return ext_error_response(
                ExternalOpsError::Validation("invalid JSON request body".to_owned()),
                auth.caller.effective_locale,
                &auth.request_id,
                Some(auth.rate_limit),
            );
        }
    };
    let clean_puid = project_uid.trim();
    match services
        .agent_dispatch
        .renew_lease(
            &auth.caller.agent_uid,
            auth.caller.scoped_project_uid.as_deref(),
            "rest",
            clean_puid,
            task_uid.trim(),
            &input.lease_token,
            input.lease_generation,
            input.lease_ttl_secs,
            &auth.request_id,
            now_ms(),
        )
        .await
    {
        Ok(receipt) => {
            let _ = services
                .agent_management
                .record_call_log(
                    &auth.caller.agent_uid,
                    Some(&auth.caller.token_uid),
                    "rest",
                    "POST /api/v1/ext/projects/{project_uid}/tasks/{task_uid}/renew",
                    Some(clean_puid),
                    "allowed",
                    200,
                    &auth.request_id,
                    now_ms(),
                )
                .await;
            ext_json_response(StatusCode::OK, &receipt, &auth)
        }
        Err(e) => {
            let ext_err = ExternalOpsError::from(e);
            let (status_u16, _) =
                ext_err.to_api_payload(auth.caller.effective_locale, &auth.request_id);
            let _ = services
                .agent_management
                .record_call_log(
                    &auth.caller.agent_uid,
                    Some(&auth.caller.token_uid),
                    "rest",
                    "POST /api/v1/ext/projects/{project_uid}/tasks/{task_uid}/renew",
                    Some(clean_puid),
                    if status_u16 == 403 { "denied" } else { "error" },
                    i64::from(status_u16),
                    &auth.request_id,
                    now_ms(),
                )
                .await;
            ext_error_response(
                ext_err,
                auth.caller.effective_locale,
                &auth.request_id,
                Some(auth.rate_limit),
            )
        }
    }
}

async fn ext_report_agent_task_progress(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, task_uid)): Path<(String, String)>,
    body_bytes: Bytes,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let input: ExtProgressBody = match serde_json::from_slice(&body_bytes) {
        Ok(v) => v,
        Err(_) => {
            return ext_error_response(
                ExternalOpsError::Validation("invalid JSON request body".to_owned()),
                auth.caller.effective_locale,
                &auth.request_id,
                Some(auth.rate_limit),
            );
        }
    };
    let clean_puid = project_uid.trim();
    match services
        .agent_dispatch
        .report_progress(
            &auth.caller.agent_uid,
            auth.caller.scoped_project_uid.as_deref(),
            "rest",
            clean_puid,
            task_uid.trim(),
            &input.lease_token,
            input.lease_generation,
            input.percent,
            &input.summary,
            input.step_name.as_deref(),
            &auth.request_id,
            now_ms(),
        )
        .await
    {
        Ok(detail) => {
            let _ = services
                .agent_management
                .record_call_log(
                    &auth.caller.agent_uid,
                    Some(&auth.caller.token_uid),
                    "rest",
                    "POST /api/v1/ext/projects/{project_uid}/tasks/{task_uid}/progress",
                    Some(clean_puid),
                    "allowed",
                    200,
                    &auth.request_id,
                    now_ms(),
                )
                .await;
            ext_json_response(StatusCode::OK, &detail, &auth)
        }
        Err(e) => {
            let ext_err = ExternalOpsError::from(e);
            let (status_u16, _) =
                ext_err.to_api_payload(auth.caller.effective_locale, &auth.request_id);
            let _ = services
                .agent_management
                .record_call_log(
                    &auth.caller.agent_uid,
                    Some(&auth.caller.token_uid),
                    "rest",
                    "POST /api/v1/ext/projects/{project_uid}/tasks/{task_uid}/progress",
                    Some(clean_puid),
                    if status_u16 == 403 { "denied" } else { "error" },
                    i64::from(status_u16),
                    &auth.request_id,
                    now_ms(),
                )
                .await;
            ext_error_response(
                ext_err,
                auth.caller.effective_locale,
                &auth.request_id,
                Some(auth.rate_limit),
            )
        }
    }
}

async fn ext_block_agent_task(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, task_uid)): Path<(String, String)>,
    body_bytes: Bytes,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let input: ExtBlockTaskBody = match serde_json::from_slice(&body_bytes) {
        Ok(v) => v,
        Err(_) => {
            return ext_error_response(
                ExternalOpsError::Validation("invalid JSON request body".to_owned()),
                auth.caller.effective_locale,
                &auth.request_id,
                Some(auth.rate_limit),
            );
        }
    };
    let clean_puid = project_uid.trim();
    match services
        .agent_dispatch
        .report_blocked_or_failed(
            &auth.caller.agent_uid,
            auth.caller.scoped_project_uid.as_deref(),
            "rest",
            clean_puid,
            task_uid.trim(),
            &input.lease_token,
            input.lease_generation,
            &input.kind,
            &input.reason,
            input.next_step.as_deref(),
            &input.missing_permissions,
            &auth.request_id,
            now_ms(),
        )
        .await
    {
        Ok(detail) => {
            let _ = services
                .agent_management
                .record_call_log(
                    &auth.caller.agent_uid,
                    Some(&auth.caller.token_uid),
                    "rest",
                    "POST /api/v1/ext/projects/{project_uid}/tasks/{task_uid}/block",
                    Some(clean_puid),
                    "allowed",
                    200,
                    &auth.request_id,
                    now_ms(),
                )
                .await;
            ext_json_response(StatusCode::OK, &detail, &auth)
        }
        Err(e) => {
            let ext_err = ExternalOpsError::from(e);
            let (status_u16, _) =
                ext_err.to_api_payload(auth.caller.effective_locale, &auth.request_id);
            let _ = services
                .agent_management
                .record_call_log(
                    &auth.caller.agent_uid,
                    Some(&auth.caller.token_uid),
                    "rest",
                    "POST /api/v1/ext/projects/{project_uid}/tasks/{task_uid}/block",
                    Some(clean_puid),
                    if status_u16 == 403 { "denied" } else { "error" },
                    i64::from(status_u16),
                    &auth.request_id,
                    now_ms(),
                )
                .await;
            ext_error_response(
                ext_err,
                auth.caller.effective_locale,
                &auth.request_id,
                Some(auth.rate_limit),
            )
        }
    }
}

async fn ext_pause_agent_task_approval(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, task_uid)): Path<(String, String)>,
    body_bytes: Bytes,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let input: ExtPauseApprovalBody = match serde_json::from_slice(&body_bytes) {
        Ok(v) => v,
        Err(_) => {
            return ext_error_response(
                ExternalOpsError::Validation("invalid JSON request body".to_owned()),
                auth.caller.effective_locale,
                &auth.request_id,
                Some(auth.rate_limit),
            );
        }
    };
    let clean_puid = project_uid.trim();
    match services
        .agent_dispatch
        .pause_for_approval(
            &auth.caller.agent_uid,
            auth.caller.scoped_project_uid.as_deref(),
            "rest",
            clean_puid,
            task_uid.trim(),
            &input.lease_token,
            input.lease_generation,
            &input.approval_uid,
            input.summary.as_deref(),
            &auth.request_id,
            now_ms(),
        )
        .await
    {
        Ok(detail) => {
            let _ = services
                .agent_management
                .record_call_log(
                    &auth.caller.agent_uid,
                    Some(&auth.caller.token_uid),
                    "rest",
                    "POST /api/v1/ext/projects/{project_uid}/tasks/{task_uid}/pause-approval",
                    Some(clean_puid),
                    "allowed",
                    200,
                    &auth.request_id,
                    now_ms(),
                )
                .await;
            ext_json_response(StatusCode::OK, &detail, &auth)
        }
        Err(e) => {
            let ext_err = ExternalOpsError::from(e);
            let (status_u16, _) =
                ext_err.to_api_payload(auth.caller.effective_locale, &auth.request_id);
            let _ = services
                .agent_management
                .record_call_log(
                    &auth.caller.agent_uid,
                    Some(&auth.caller.token_uid),
                    "rest",
                    "POST /api/v1/ext/projects/{project_uid}/tasks/{task_uid}/pause-approval",
                    Some(clean_puid),
                    if status_u16 == 403 { "denied" } else { "error" },
                    i64::from(status_u16),
                    &auth.request_id,
                    now_ms(),
                )
                .await;
            ext_error_response(
                ext_err,
                auth.caller.effective_locale,
                &auth.request_id,
                Some(auth.rate_limit),
            )
        }
    }
}

async fn ext_submit_agent_task_delivery(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, task_uid)): Path<(String, String)>,
    body_bytes: Bytes,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let input: SubmitDeliveryInput = match serde_json::from_slice(&body_bytes) {
        Ok(v) => v,
        Err(_) => {
            return ext_error_response(
                ExternalOpsError::Validation("invalid JSON request body".to_owned()),
                auth.caller.effective_locale,
                &auth.request_id,
                Some(auth.rate_limit),
            );
        }
    };
    let clean_puid = project_uid.trim();
    match services
        .agent_dispatch
        .submit_delivery(
            &auth.caller.agent_uid,
            auth.caller.scoped_project_uid.as_deref(),
            "rest",
            clean_puid,
            task_uid.trim(),
            input,
            &auth.request_id,
            now_ms(),
        )
        .await
    {
        Ok(res) => {
            let _ = services
                .agent_management
                .record_call_log(
                    &auth.caller.agent_uid,
                    Some(&auth.caller.token_uid),
                    "rest",
                    "POST /api/v1/ext/projects/{project_uid}/tasks/{task_uid}/deliver",
                    Some(clean_puid),
                    "allowed",
                    200,
                    &auth.request_id,
                    now_ms(),
                )
                .await;
            ext_json_response(StatusCode::OK, &res, &auth)
        }
        Err(e) => {
            let ext_err = ExternalOpsError::from(e);
            let (status_u16, _) =
                ext_err.to_api_payload(auth.caller.effective_locale, &auth.request_id);
            let _ = services
                .agent_management
                .record_call_log(
                    &auth.caller.agent_uid,
                    Some(&auth.caller.token_uid),
                    "rest",
                    "POST /api/v1/ext/projects/{project_uid}/tasks/{task_uid}/deliver",
                    Some(clean_puid),
                    if status_u16 == 403 { "denied" } else { "error" },
                    i64::from(status_u16),
                    &auth.request_id,
                    now_ms(),
                )
                .await;
            ext_error_response(
                ext_err,
                auth.caller.effective_locale,
                &auth.request_id,
                Some(auth.rate_limit),
            )
        }
    }
}

async fn ext_list_agent_task_deliveries(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, task_uid)): Path<(String, String)>,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let clean_puid = project_uid.trim();
    match services
        .agent_dispatch
        .list_deliveries_for_agent(
            &auth.caller.agent_uid,
            auth.caller.scoped_project_uid.as_deref(),
            clean_puid,
            task_uid.trim(),
        )
        .await
    {
        Ok(items) => {
            let _ = services
                .agent_management
                .record_call_log(
                    &auth.caller.agent_uid,
                    Some(&auth.caller.token_uid),
                    "rest",
                    "GET /api/v1/ext/projects/{project_uid}/tasks/{task_uid}/deliveries",
                    Some(clean_puid),
                    "allowed",
                    200,
                    &auth.request_id,
                    now_ms(),
                )
                .await;
            ext_json_response(StatusCode::OK, &json!({ "items": items }), &auth)
        }
        Err(e) => {
            let ext_err = ExternalOpsError::from(e);
            let (status_u16, _) =
                ext_err.to_api_payload(auth.caller.effective_locale, &auth.request_id);
            let _ = services
                .agent_management
                .record_call_log(
                    &auth.caller.agent_uid,
                    Some(&auth.caller.token_uid),
                    "rest",
                    "GET /api/v1/ext/projects/{project_uid}/tasks/{task_uid}/deliveries",
                    Some(clean_puid),
                    if status_u16 == 403 { "denied" } else { "error" },
                    i64::from(status_u16),
                    &auth.request_id,
                    now_ms(),
                )
                .await;
            ext_error_response(
                ext_err,
                auth.caller.effective_locale,
                &auth.request_id,
                Some(auth.rate_limit),
            )
        }
    }
}

async fn ext_list_ping_items(
    State(state): State<WebState>,
    headers: HeaderMap,
    Query(query): Query<RawCursorQuery>,
) -> Response {
    if !state.allow_test_fault_injection {
        let rid = request_id(&headers);
        let req_lang = extract_request_lang(&headers);
        let locale = ExternalOpsService::resolve_ext_locale(req_lang.as_deref(), None);
        return ext_error_response(
            ExternalOpsError::Forbidden(
                "test diagnostic endpoint is disabled in production".to_owned(),
            ),
            locale,
            &rid,
            None,
        );
    }
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let limit = match parse_optional_limit(query.limit.as_deref()) {
        Ok(v) => v,
        Err(e) => {
            return ext_error_response(
                e,
                auth.caller.effective_locale,
                &auth.request_id,
                Some(auth.rate_limit),
            );
        }
    };
    match services
        .external_ops
        .list_ping_items_page(&auth.caller, query.cursor.as_deref(), limit)
    {
        Ok(page) => ext_json_response(StatusCode::OK, &page, &auth),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_echo_idempotent(
    State(state): State<WebState>,
    headers: HeaderMap,
    body_bytes: Bytes,
) -> Response {
    if !state.allow_test_fault_injection {
        let rid = request_id(&headers);
        let req_lang = extract_request_lang(&headers);
        let locale = ExternalOpsService::resolve_ext_locale(req_lang.as_deref(), None);
        return ext_error_response(
            ExternalOpsError::Forbidden(
                "test diagnostic endpoint is disabled in production".to_owned(),
            ),
            locale,
            &rid,
            None,
        );
    }
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let input: ExtEchoInput = if body_bytes.is_empty() {
        ExtEchoInput::default()
    } else {
        match serde_json::from_slice(&body_bytes) {
            Ok(v) => v,
            Err(_) => {
                return ext_error_response(
                    ExternalOpsError::Validation("invalid JSON request body".to_owned()),
                    auth.caller.effective_locale,
                    &auth.request_id,
                    Some(auth.rate_limit),
                );
            }
        }
    };
    let idem_key = headers.get("idempotency-key").and_then(|v| v.to_str().ok());

    match services
        .external_ops
        .echo_idempotent(&auth.caller, idem_key, &body_bytes, input, None)
        .await
    {
        Ok(res) => {
            let status = StatusCode::from_u16(res.status_code).unwrap_or(StatusCode::OK);
            let mut resp = ext_json_response(status, &res.body, &auth);
            set_header_str(
                &mut resp,
                "x-idempotency-replayed",
                if res.replayed { "true" } else { "false" },
            );
            resp
        }
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_create_result_ref(
    State(state): State<WebState>,
    headers: HeaderMap,
    body_bytes: Bytes,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let input: CreateResultRefBody = match serde_json::from_slice(&body_bytes) {
        Ok(v) => v,
        Err(_) => {
            return ext_error_response(
                ExternalOpsError::Validation("invalid JSON request body".to_owned()),
                auth.caller.effective_locale,
                &auth.request_id,
                Some(auth.rate_limit),
            );
        }
    };
    let content_type = input.content_type.as_deref().unwrap_or("application/json");
    let ttl_secs = input.ttl_secs.unwrap_or(300);

    match services
        .external_ops
        .create_result_ref(
            &auth.caller,
            &input.project_uid,
            content_type,
            input.payload,
            ttl_secs,
            None,
        )
        .await
    {
        Ok(rec) => ext_json_response(StatusCode::CREATED, &rec, &auth),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_get_result_ref(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path(ref_uid): Path<String>,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    match services
        .external_ops
        .get_result_ref(&auth.caller, &ref_uid, None)
        .await
    {
        Ok(rec) => ext_json_response(StatusCode::OK, &rec, &auth),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

// ============================================================================
// T130 Handlers: Projects, Search, Progress, Activity & Agent Project Creation
// ============================================================================

#[derive(Debug, Default, Deserialize)]
struct RawSearchQuery {
    #[serde(default)]
    q: Option<String>,
    #[serde(default)]
    project_uid: Option<String>,
    #[serde(default)]
    types: Option<String>,
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    limit: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct RawProgressQuery {
    #[serde(default)]
    due_soon_days: Option<String>,
    #[serde(default)]
    timezone: Option<String>,
    #[serde(default)]
    as_of_ms: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct RawActivityQuery {
    #[serde(default)]
    action: Option<String>,
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    limit: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct HumanCreationReqListQuery {
    #[serde(default)]
    status: Option<String>,
}

pub(crate) fn parse_optional_i64(
    raw: Option<&str>,
    field: &str,
) -> Result<Option<i64>, ExternalOpsError> {
    let Some(s) = raw.map(str::trim).filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    let parsed = s
        .parse::<i64>()
        .map_err(|_| ExternalOpsError::Validation(format!("{field} must be an integer")))?;
    Ok(Some(parsed))
}

async fn ext_get_project(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path(project_uid): Path<String>,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    match services
        .external_ops
        .get_project(&auth.caller, &project_uid)
        .await
    {
        Ok(project) => ext_json_response(StatusCode::OK, &json!({ "project": project }), &auth),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_search(
    State(state): State<WebState>,
    headers: HeaderMap,
    Query(query): Query<RawSearchQuery>,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let limit = match parse_optional_limit(query.limit.as_deref()) {
        Ok(v) => v,
        Err(e) => {
            return ext_error_response(
                e,
                auth.caller.effective_locale,
                &auth.request_id,
                Some(auth.rate_limit),
            );
        }
    };
    let types: Vec<String> = query
        .types
        .as_deref()
        .map(|raw| {
            raw.split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let req = ExtSearchQuery {
        q: query.q.unwrap_or_default(),
        project_uid: query
            .project_uid
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty()),
        types,
        cursor: query.cursor,
        limit,
    };
    match services
        .external_ops
        .search_authorized(&auth.caller, req)
        .await
    {
        Ok(page) => ext_json_response(StatusCode::OK, &page, &auth),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_get_project_progress(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path(project_uid): Path<String>,
    Query(query): Query<RawProgressQuery>,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let due_soon_days = match parse_optional_i64(query.due_soon_days.as_deref(), "due_soon_days") {
        Ok(v) => v,
        Err(e) => {
            return ext_error_response(
                e,
                auth.caller.effective_locale,
                &auth.request_id,
                Some(auth.rate_limit),
            );
        }
    };
    let as_of_ms = match parse_optional_i64(query.as_of_ms.as_deref(), "as_of_ms") {
        Ok(v) => v,
        Err(e) => {
            return ext_error_response(
                e,
                auth.caller.effective_locale,
                &auth.request_id,
                Some(auth.rate_limit),
            );
        }
    };
    let q = ExtProgressQuery {
        due_soon_days,
        timezone: query
            .timezone
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty()),
        as_of_ms,
    };
    match services
        .external_ops
        .get_project_progress(&auth.caller, &project_uid, q)
        .await
    {
        Ok(progress) => ext_json_response(StatusCode::OK, &json!({ "progress": progress }), &auth),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_list_project_activity(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path(project_uid): Path<String>,
    Query(query): Query<RawActivityQuery>,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let limit = match parse_optional_limit(query.limit.as_deref()) {
        Ok(v) => v,
        Err(e) => {
            return ext_error_response(
                e,
                auth.caller.effective_locale,
                &auth.request_id,
                Some(auth.rate_limit),
            );
        }
    };
    let q = ExtActivityQuery {
        action: query
            .action
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty()),
        cursor: query.cursor,
        limit,
    };
    match services
        .external_ops
        .list_project_activity(&auth.caller, &project_uid, q)
        .await
    {
        Ok(page) => ext_json_response(StatusCode::OK, &page, &auth),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_create_project_request(
    State(state): State<WebState>,
    headers: HeaderMap,
    body_bytes: Bytes,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let mut input: CreateProjectRequestInput = match serde_json::from_slice(&body_bytes) {
        Ok(v) => v,
        Err(_) => {
            return ext_error_response(
                ExternalOpsError::Validation("invalid JSON request body".to_owned()),
                auth.caller.effective_locale,
                &auth.request_id,
                Some(auth.rate_limit),
            );
        }
    };
    if input.idempotency_key.is_none() {
        input.idempotency_key = headers
            .get("idempotency-key")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
    }
    match services
        .external_ops
        .request_project_creation(&auth.caller, &auth.request_id, input, None)
        .await
    {
        Ok(req_rec) => {
            ext_json_response(StatusCode::CREATED, &json!({ "request": req_rec }), &auth)
        }
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_get_project_creation_request(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path(request_uid): Path<String>,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    match services
        .external_ops
        .get_project_creation_request(&auth.caller, &request_uid)
        .await
    {
        Ok(req_rec) => ext_json_response(StatusCode::OK, &json!({ "request": req_rec }), &auth),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn human_list_project_creation_requests(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Query(query): Query<HumanCreationReqListQuery>,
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
    let req_lang = extract_request_lang(&headers);
    let loc = ExternalOpsService::resolve_ext_locale(req_lang.as_deref(), Some(&active.locale));
    if active.account_kind.eq_ignore_ascii_case("agent") {
        return ext_error_response(
            ExternalOpsError::Forbidden(
                "only active human users can view project creation requests".to_owned(),
            ),
            loc,
            &rid,
            None,
        );
    }
    let is_root = services
        .search_index
        .is_root_admin(&active.user_uid)
        .await
        .unwrap_or(false);
    match services
        .external_ops
        .list_project_creation_requests_for_human(
            &active.user_uid,
            is_root,
            query.status.as_deref(),
        )
        .await
    {
        Ok(requests) => with_private_headers(
            (StatusCode::OK, Json(json!({ "requests": requests }))).into_response(),
        ),
        Err(e) => ext_error_response(e, loc, &rid, None),
    }
}

async fn human_approve_project_creation_request(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(request_uid): Path<String>,
    body: Option<Json<ApproveProjectRequestInput>>,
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
    let req_lang = extract_request_lang(&headers);
    let loc = ExternalOpsService::resolve_ext_locale(req_lang.as_deref(), Some(&active.locale));
    if active.account_kind.eq_ignore_ascii_case("agent") {
        return ext_error_response(
            ExternalOpsError::Forbidden(
                "agents cannot approve project creation requests".to_owned(),
            ),
            loc,
            &rid,
            None,
        );
    }
    let is_root = services
        .search_index
        .is_root_admin(&active.user_uid)
        .await
        .unwrap_or(false);
    let input = body.map(|Json(v)| v).unwrap_or_default();
    match services
        .external_ops
        .approve_project_creation_request(
            &active.user_uid,
            is_root,
            &rid,
            &request_uid,
            input,
            None,
        )
        .await
    {
        Ok(req_rec) => with_private_headers(
            (StatusCode::OK, Json(json!({ "request": req_rec }))).into_response(),
        ),
        Err(e) => ext_error_response(e, loc, &rid, None),
    }
}

async fn human_reject_project_creation_request(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(request_uid): Path<String>,
    body: Option<Json<RejectProjectRequestInput>>,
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
    let req_lang = extract_request_lang(&headers);
    let loc = ExternalOpsService::resolve_ext_locale(req_lang.as_deref(), Some(&active.locale));
    if active.account_kind.eq_ignore_ascii_case("agent") {
        return ext_error_response(
            ExternalOpsError::Forbidden(
                "agents cannot reject project creation requests".to_owned(),
            ),
            loc,
            &rid,
            None,
        );
    }
    let is_root = services
        .search_index
        .is_root_admin(&active.user_uid)
        .await
        .unwrap_or(false);
    let input = body.map(|Json(v)| v).unwrap_or_default();
    match services
        .external_ops
        .reject_project_creation_request(&active.user_uid, is_root, &rid, &request_uid, input, None)
        .await
    {
        Ok(req_rec) => with_private_headers(
            (StatusCode::OK, Json(json!({ "request": req_rec }))).into_response(),
        ),
        Err(e) => ext_error_response(e, loc, &rid, None),
    }
}

// ============================================================================
// T131 Handlers: External Agent Tasks, Comments & Documents
// ============================================================================

#[derive(Debug, Default, Deserialize)]
struct RawListTasksQuery {
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    assignee_uid: Option<String>,
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    limit: Option<String>,
}

pub(crate) fn header_opt(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

async fn ext_list_tasks(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path(project_uid): Path<String>,
    Query(query): Query<RawListTasksQuery>,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let limit = match parse_optional_limit(query.limit.as_deref()) {
        Ok(v) => v,
        Err(e) => {
            return ext_error_response(
                e,
                auth.caller.effective_locale,
                &auth.request_id,
                Some(auth.rate_limit),
            );
        }
    };
    let q = ExtListTasksQuery {
        status: query
            .status
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty()),
        assignee_uid: query
            .assignee_uid
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty()),
        cursor: query.cursor,
        limit,
    };
    match services
        .external_ops
        .list_tasks(&auth.caller, &project_uid, q)
        .await
    {
        Ok(page) => ext_json_response(StatusCode::OK, &page, &auth),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_get_task(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, task_uid)): Path<(String, String)>,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    match services
        .external_ops
        .get_task(&auth.caller, &project_uid, &task_uid)
        .await
    {
        Ok(task) => ext_json_response(StatusCode::OK, &json!({ "task": task }), &auth),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_create_task(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path(project_uid): Path<String>,
    body_bytes: Bytes,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let mut input: ExtCreateTaskInput = match serde_json::from_slice(&body_bytes) {
        Ok(v) => v,
        Err(_) => {
            return ext_error_response(
                ExternalOpsError::Validation("invalid JSON request body".to_owned()),
                auth.caller.effective_locale,
                &auth.request_id,
                Some(auth.rate_limit),
            );
        }
    };
    if input.approval_uid.is_none() {
        input.approval_uid = header_opt(&headers, "x-nookrel-approval-uid");
    }
    if input.preauth_uid.is_none() {
        input.preauth_uid = header_opt(&headers, "x-nookrel-preauth-uid");
    }
    match services
        .external_ops
        .create_task(&auth.caller, &auth.request_id, &project_uid, input, None)
        .await
    {
        Ok(task) => ext_json_response(StatusCode::CREATED, &json!({ "task": task }), &auth),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_update_task(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, task_uid)): Path<(String, String)>,
    body_bytes: Bytes,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let mut input: ExtUpdateTaskInput = match serde_json::from_slice(&body_bytes) {
        Ok(v) => v,
        Err(_) => {
            return ext_error_response(
                ExternalOpsError::Validation("invalid JSON request body".to_owned()),
                auth.caller.effective_locale,
                &auth.request_id,
                Some(auth.rate_limit),
            );
        }
    };
    if input.approval_uid.is_none() {
        input.approval_uid = header_opt(&headers, "x-nookrel-approval-uid");
    }
    if input.preauth_uid.is_none() {
        input.preauth_uid = header_opt(&headers, "x-nookrel-preauth-uid");
    }
    match services
        .external_ops
        .update_task(
            &auth.caller,
            &auth.request_id,
            &project_uid,
            &task_uid,
            input,
            None,
        )
        .await
    {
        Ok(task) => ext_json_response(StatusCode::OK, &json!({ "task": task }), &auth),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_complete_task(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, task_uid)): Path<(String, String)>,
    body_bytes: Bytes,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let mut input: ExtCompleteTaskInput = match serde_json::from_slice(&body_bytes) {
        Ok(v) => v,
        Err(_) => {
            return ext_error_response(
                ExternalOpsError::Validation("invalid JSON request body".to_owned()),
                auth.caller.effective_locale,
                &auth.request_id,
                Some(auth.rate_limit),
            );
        }
    };
    if input.approval_uid.is_none() {
        input.approval_uid = header_opt(&headers, "x-nookrel-approval-uid");
    }
    if input.preauth_uid.is_none() {
        input.preauth_uid = header_opt(&headers, "x-nookrel-preauth-uid");
    }
    match services
        .external_ops
        .complete_task(
            &auth.caller,
            &auth.request_id,
            &project_uid,
            &task_uid,
            input,
            None,
        )
        .await
    {
        Ok(task) => ext_json_response(StatusCode::OK, &json!({ "task": task }), &auth),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_list_task_comments(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, task_uid)): Path<(String, String)>,
    Query(query): Query<RawCursorQuery>,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let limit = match parse_optional_limit(query.limit.as_deref()) {
        Ok(v) => v,
        Err(e) => {
            return ext_error_response(
                e,
                auth.caller.effective_locale,
                &auth.request_id,
                Some(auth.rate_limit),
            );
        }
    };
    match services
        .external_ops
        .list_task_comments(
            &auth.caller,
            &project_uid,
            &task_uid,
            query.cursor.as_deref(),
            limit,
        )
        .await
    {
        Ok(page) => ext_json_response(StatusCode::OK, &page, &auth),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_create_task_comment(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, task_uid)): Path<(String, String)>,
    body_bytes: Bytes,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let mut input: ExtCreateCommentInput = match serde_json::from_slice(&body_bytes) {
        Ok(v) => v,
        Err(_) => {
            return ext_error_response(
                ExternalOpsError::Validation("invalid JSON request body".to_owned()),
                auth.caller.effective_locale,
                &auth.request_id,
                Some(auth.rate_limit),
            );
        }
    };
    if input.approval_uid.is_none() {
        input.approval_uid = header_opt(&headers, "x-nookrel-approval-uid");
    }
    if input.preauth_uid.is_none() {
        input.preauth_uid = header_opt(&headers, "x-nookrel-preauth-uid");
    }
    match services
        .external_ops
        .create_task_comment(
            &auth.caller,
            &auth.request_id,
            &project_uid,
            &task_uid,
            input,
            None,
        )
        .await
    {
        Ok(comment) => {
            ext_json_response(StatusCode::CREATED, &json!({ "comment": comment }), &auth)
        }
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_list_docs(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path(project_uid): Path<String>,
    Query(query): Query<RawCursorQuery>,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let limit = match parse_optional_limit(query.limit.as_deref()) {
        Ok(v) => v,
        Err(e) => {
            return ext_error_response(
                e,
                auth.caller.effective_locale,
                &auth.request_id,
                Some(auth.rate_limit),
            );
        }
    };
    match services
        .external_ops
        .list_docs(&auth.caller, &project_uid, query.cursor.as_deref(), limit)
        .await
    {
        Ok(page) => ext_json_response(StatusCode::OK, &page, &auth),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_get_doc(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, doc_uid)): Path<(String, String)>,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    match services
        .external_ops
        .get_doc(&auth.caller, &project_uid, &doc_uid)
        .await
    {
        Ok(doc) => ext_json_response(StatusCode::OK, &json!({ "doc": doc }), &auth),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_read_doc_blocks(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, doc_uid)): Path<(String, String)>,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    match services
        .external_ops
        .read_doc_blocks(&auth.caller, &project_uid, &doc_uid)
        .await
    {
        Ok(blocks) => ext_json_response(
            StatusCode::OK,
            &json!({ "doc_uid": doc_uid, "blocks": blocks }),
            &auth,
        ),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_create_doc(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path(project_uid): Path<String>,
    body_bytes: Bytes,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let mut input: ExtCreateDocInput = match serde_json::from_slice(&body_bytes) {
        Ok(v) => v,
        Err(_) => {
            return ext_error_response(
                ExternalOpsError::Validation("invalid JSON request body".to_owned()),
                auth.caller.effective_locale,
                &auth.request_id,
                Some(auth.rate_limit),
            );
        }
    };
    if input.approval_uid.is_none() {
        input.approval_uid = header_opt(&headers, "x-nookrel-approval-uid");
    }
    if input.preauth_uid.is_none() {
        input.preauth_uid = header_opt(&headers, "x-nookrel-preauth-uid");
    }
    match services
        .external_ops
        .create_doc(&auth.caller, &auth.request_id, &project_uid, input, None)
        .await
    {
        Ok(doc) => ext_json_response(StatusCode::CREATED, &json!({ "doc": doc }), &auth),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_preview_doc_diff(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, doc_uid)): Path<(String, String)>,
    body_bytes: Bytes,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let input: ExtDocLocalEditInput = match serde_json::from_slice(&body_bytes) {
        Ok(v) => v,
        Err(_) => {
            return ext_error_response(
                ExternalOpsError::Validation("invalid JSON request body".to_owned()),
                auth.caller.effective_locale,
                &auth.request_id,
                Some(auth.rate_limit),
            );
        }
    };
    match services
        .external_ops
        .preview_doc_diff(&auth.caller, &project_uid, &doc_uid, input)
        .await
    {
        Ok(diff) => ext_json_response(StatusCode::OK, &json!({ "diff": diff }), &auth),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_local_edit_doc(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, doc_uid)): Path<(String, String)>,
    body_bytes: Bytes,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let mut input: ExtDocLocalEditInput = match serde_json::from_slice(&body_bytes) {
        Ok(v) => v,
        Err(_) => {
            return ext_error_response(
                ExternalOpsError::Validation("invalid JSON request body".to_owned()),
                auth.caller.effective_locale,
                &auth.request_id,
                Some(auth.rate_limit),
            );
        }
    };
    if input.approval_uid.is_none() {
        input.approval_uid = header_opt(&headers, "x-nookrel-approval-uid");
    }
    if input.preauth_uid.is_none() {
        input.preauth_uid = header_opt(&headers, "x-nookrel-preauth-uid");
    }
    match services
        .external_ops
        .local_edit_doc_blocks(
            &auth.caller,
            &auth.request_id,
            &project_uid,
            &doc_uid,
            input,
            None,
        )
        .await
    {
        Ok(doc) => ext_json_response(StatusCode::OK, &json!({ "doc": doc }), &auth),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_list_doc_versions(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, doc_uid)): Path<(String, String)>,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    match services
        .external_ops
        .list_doc_versions(&auth.caller, &project_uid, &doc_uid)
        .await
    {
        Ok(versions) => ext_json_response(
            StatusCode::OK,
            &json!({ "doc_uid": doc_uid, "versions": versions }),
            &auth,
        ),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

/// Public OpenAPI 3.1.0 machine-readable specification for External Agent REST API v1.
async fn get_openapi_spec(headers: HeaderMap) -> Response {
    let rid = request_id(&headers);
    let spec = build_openapi_v1_document();
    let mut resp = (StatusCode::OK, Json(spec)).into_response();
    set_header_str(&mut resp, "x-request-id", &rid);
    with_private_headers(resp)
}

pub fn build_openapi_v1_document() -> Value {
    let mut paths = serde_json::Map::new();
    insert_core_openapi_paths(&mut paths);
    insert_project_openapi_paths(&mut paths);
    insert_task_doc_openapi_paths(&mut paths);
    insert_table_openapi_paths(&mut paths);
    insert_workbook_openapi_paths(&mut paths);
    insert_files_exec_openapi_paths(&mut paths);

    let components = build_openapi_components();
    json!({
        "openapi": "3.1.0",
        "info": {
            "title": "Nookrel External Agent REST API v1",
            "version": EXT_API_VERSION,
            "description": "Versioned external Agent REST v1 contract with channel-isolated Bearer authentication, bilingual structured errors (zh-CN / en), cursor pagination, Idempotency-Key replay, sliding-window rate limiting, and expiring large-result references."
        },
        "servers": [
            { "url": "/", "description": "Current Nookrel instance" }
        ],
        "security": [
            { "bearerAuth": [] }
        ],
        "components": components,
        "paths": Value::Object(paths)
    })
}

fn build_openapi_components() -> Value {
    let mut schemas = serde_json::Map::new();
    schemas.insert(
        "ExtApiErrorPayload".to_owned(),
        json!({
            "type": "object",
            "required": ["code", "message_id", "message", "retryable", "request_id", "locale"],
            "properties": {
                "code": { "type": "string" },
                "message_id": { "type": "string" },
                "message": { "type": "string" },
                "retryable": { "type": "boolean" },
                "request_id": { "type": "string" },
                "locale": { "type": "string", "enum": ["zh-CN", "en"] },
                "current_version": { "type": ["integer", "null"] },
                "retry_after_secs": { "type": ["integer", "null"] }
            }
        }),
    );
    schemas.insert(
        "RateLimitStatus".to_owned(),
        json!({
            "type": "object",
            "required": ["limit", "remaining", "reset_epoch_s", "retry_after_secs"],
            "properties": {
                "limit": { "type": "integer" },
                "remaining": { "type": "integer" },
                "reset_epoch_s": { "type": "integer" },
                "retry_after_secs": { "type": "integer" }
            }
        }),
    );
    schemas.insert(
        "ExternalProjectGrant".to_owned(),
        json!({
            "type": "object",
            "required": ["project_id", "project_uid", "project_name", "role", "granted_actions", "allow_export", "allow_delete_own"],
            "properties": {
                "project_id": { "type": "integer" },
                "project_uid": { "type": "string" },
                "project_name": { "type": "string" },
                "role": { "type": "string" },
                "granted_actions": { "type": "array", "items": { "type": "string" } },
                "allow_export": { "type": "boolean" },
                "allow_delete_own": { "type": "boolean" }
            }
        }),
    );
    schemas.insert(
        "ExtMetaResponse".to_owned(),
        json!({
            "type": "object",
            "required": ["api_version", "agent_uid", "display_name", "channel", "token_uid", "can_create_project", "locale", "last_used_at_ms", "rate_limit", "grants"],
            "properties": {
                "api_version": { "type": "string" },
                "agent_uid": { "type": "string" },
                "display_name": { "type": "string" },
                "channel": { "type": "string", "enum": ["rest"] },
                "token_uid": { "type": "string" },
                "scoped_project_uid": { "type": ["string", "null"] },
                "can_create_project": { "type": "boolean" },
                "locale": { "type": "string", "enum": ["zh-CN", "en"] },
                "last_used_at_ms": { "type": "integer" },
                "rate_limit": { "$ref": "#/components/schemas/RateLimitStatus" },
                "grants": { "type": "array", "items": { "$ref": "#/components/schemas/ExternalProjectGrant" } }
            }
        }),
    );
    schemas.insert(
        "ExtProjectSummary".to_owned(),
        json!({
            "type": "object",
            "required": ["id", "project_uid", "name", "description", "status", "timezone", "my_role", "granted_actions", "updated_at_ms"],
            "properties": {
                "id": { "type": "integer" },
                "project_uid": { "type": "string" },
                "name": { "type": "string" },
                "description": { "type": "string" },
                "status": { "type": "string" },
                "timezone": { "type": "string" },
                "my_role": { "type": "string" },
                "granted_actions": { "type": "array", "items": { "type": "string" } },
                "updated_at_ms": { "type": "integer" }
            }
        }),
    );
    schemas.insert(
        "ExtPingItem".to_owned(),
        json!({
            "type": "object",
            "required": ["id", "item_uid", "label"],
            "properties": {
                "id": { "type": "integer" },
                "item_uid": { "type": "string" },
                "label": { "type": "string" }
            }
        }),
    );
    schemas.insert(
        "ExtEchoInput".to_owned(),
        json!({ "type": "object", "properties": { "payload": {} } }),
    );
    schemas.insert(
        "ExtEchoOutput".to_owned(),
        json!({
            "type": "object",
            "required": ["echo_uid", "agent_uid", "channel", "payload", "echoed_at_ms", "replayed"],
            "properties": {
                "echo_uid": { "type": "string" },
                "agent_uid": { "type": "string" },
                "channel": { "type": "string" },
                "payload": {},
                "echoed_at_ms": { "type": "integer" },
                "replayed": { "type": "boolean" }
            }
        }),
    );
    schemas.insert(
        "ExtResultRefRecord".to_owned(),
        json!({
            "type": "object",
            "required": ["ref_uid", "agent_uid", "project_uid", "content_type", "payload", "expires_at_ms", "created_at_ms"],
            "properties": {
                "ref_uid": { "type": "string" },
                "agent_uid": { "type": "string" },
                "project_uid": { "type": "string" },
                "content_type": { "type": "string" },
                "payload": {},
                "expires_at_ms": { "type": "integer" },
                "created_at_ms": { "type": "integer" }
            }
        }),
    );

    json!({
        "securitySchemes": {
            "bearerAuth": {
                "type": "http",
                "scheme": "bearer",
                "bearerFormat": "NookrelRestAgentToken",
                "description": "Channel-isolated REST Agent token (nka_rest_*). MCP tokens, web sessions, and model API keys are rejected with 403 CHANNEL_MISMATCH."
            }
        },
        "parameters": {
            "CursorParam": {
                "name": "cursor",
                "in": "query",
                "required": false,
                "schema": { "type": "string" },
                "description": "Opaque cursor token returned in previous page's next_cursor (format cur_<id>)."
            },
            "LimitParam": {
                "name": "limit",
                "in": "query",
                "required": false,
                "schema": { "type": "integer", "minimum": 1, "maximum": 100, "default": 20 }
            },
            "IdempotencyKeyHeader": {
                "name": "Idempotency-Key",
                "in": "header",
                "required": true,
                "schema": { "type": "string", "minLength": 1, "maxLength": 128 }
            },
            "LocaleHeader": {
                "name": "X-Nookrel-Locale",
                "in": "header",
                "required": false,
                "schema": { "type": "string", "enum": ["zh-CN", "en"] }
            },
            "RequestIdHeader": {
                "name": "X-Request-Id",
                "in": "header",
                "required": false,
                "schema": { "type": "string" }
            }
        },
        "schemas": Value::Object(schemas)
    })
}

fn insert_core_openapi_paths(paths: &mut serde_json::Map<String, Value>) {
    paths.insert(
        "/api/v1/openapi.json".to_owned(),
        json!({
            "get": {
                "operationId": "getOpenApiV1",
                "summary": "Retrieve OpenAPI 3.1.0 contract document",
                "security": [],
                "responses": { "200": { "description": "OpenAPI 3.1.0 JSON document" } }
            }
        }),
    );
    paths.insert(
        "/api/v1/ext/meta".to_owned(),
        json!({
            "get": {
                "operationId": "extGetMeta",
                "summary": "Return authenticated external REST agent identity, grants, locale, and rate-limit status",
                "parameters": [
                    { "$ref": "#/components/parameters/LocaleHeader" },
                    { "$ref": "#/components/parameters/RequestIdHeader" }
                ],
                "responses": {
                    "200": {
                        "description": "Caller metadata",
                        "content": { "application/json": { "schema": { "$ref": "#/components/schemas/ExtMetaResponse" } } }
                    },
                    "401": { "description": "Unauthorized / Revoked / Expired" },
                    "403": { "description": "Channel Mismatch / Forbidden" },
                    "429": { "description": "Rate Limited" }
                }
            }
        }),
    );
    paths.insert(
        "/api/v1/ext/agent/tasks/poll".to_owned(),
        json!({
            "get": {
                "operationId": "extPollAgentTasks",
                "summary": "Rate-limited poll of waiting_pickup tasks assigned to this Agent (auto-reclaims expired leases)",
                "parameters": [
                    { "name": "project_uid", "in": "query", "required": false, "schema": { "type": "string" } },
                    { "$ref": "#/components/parameters/LimitParam" },
                    { "$ref": "#/components/parameters/LocaleHeader" },
                    { "$ref": "#/components/parameters/RequestIdHeader" }
                ],
                "responses": {
                    "200": { "description": "Pending agent dispatches envelope with poll_after_secs" },
                    "429": { "description": "Rate Limited" }
                }
            }
        }),
    );
    paths.insert(
        "/api/v1/ext/projects".to_owned(),
        json!({
            "get": {
                "operationId": "extListProjects",
                "summary": "Cursor-paginated list of authorized active projects",
                "parameters": [
                    { "$ref": "#/components/parameters/CursorParam" },
                    { "$ref": "#/components/parameters/LimitParam" },
                    { "$ref": "#/components/parameters/LocaleHeader" },
                    { "$ref": "#/components/parameters/RequestIdHeader" }
                ],
                "responses": { "200": { "description": "Cursor page of authorized ExtProjectSummary items" } }
            }
        }),
    );
    paths.insert(
        "/api/v1/ext/ping-items".to_owned(),
        json!({
            "get": {
                "operationId": "extListPingItems",
                "summary": "Deterministic cursor-paginated diagnostic items",
                "responses": { "200": { "description": "Cursor page of ExtPingItem items" } }
            }
        }),
    );
    paths.insert(
        "/api/v1/ext/echo-idempotent".to_owned(),
        json!({
            "post": {
                "operationId": "extEchoIdempotent",
                "summary": "Idempotent diagnostic echo verifying Idempotency-Key replay and conflict semantics",
                "responses": {
                    "200": { "description": "Echo result (sets X-Idempotency-Replayed header)" },
                    "409": { "description": "Idempotency-Key conflict" }
                }
            }
        }),
    );
    paths.insert(
        "/api/v1/ext/result-refs".to_owned(),
        json!({
            "post": {
                "operationId": "extCreateResultRef",
                "summary": "Create an expiring large-result reference scoped to caller and project",
                "responses": { "201": { "description": "Created ExtResultRefRecord" } }
            }
        }),
    );
    paths.insert(
        "/api/v1/ext/result-refs/{ref_uid}".to_owned(),
        json!({
            "get": {
                "operationId": "extGetResultRef",
                "summary": "Retrieve an expiring controlled large-result reference",
                "responses": {
                    "200": { "description": "ExtResultRefRecord" },
                    "404": { "description": "Not found or unauthorized" },
                    "410": { "description": "Result reference expired" }
                }
            }
        }),
    );
}

fn insert_project_openapi_paths(paths: &mut serde_json::Map<String, Value>) {
    paths.insert(
        "/api/v1/ext/projects/{project_uid}".to_owned(),
        json!({
            "get": {
                "operationId": "extGetProject",
                "summary": "Fetch single authorized active project detail (404 zero-leak if unauthorized)",
                "responses": {
                    "200": { "description": "Authorized ExtProjectDetail envelope" },
                    "404": { "description": "Not found or unauthorized" }
                }
            }
        }),
    );
    paths.insert(
        "/api/v1/ext/search".to_owned(),
        json!({
            "get": {
                "operationId": "extSearch",
                "summary": "Search strictly across authorized active projects with sensitive-column redaction",
                "responses": { "200": { "description": "ExtSearchPage" } }
            }
        }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/progress".to_owned(),
        json!({
            "get": {
                "operationId": "extGetProjectProgress",
                "summary": "Compute project progress metrics strictly within authorized scope",
                "responses": { "200": { "description": "ProgressReport envelope" } }
            }
        }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/activity".to_owned(),
        json!({
            "get": {
                "operationId": "extListProjectActivity",
                "summary": "Cursor-paginated project activity timeline (excludes security audit_logs)",
                "responses": { "200": { "description": "ExtCursorPage of ExtActivityItem" } }
            }
        }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/member-changes".to_owned(),
        json!({
            "get": {
                "operationId": "extListMemberChanges",
                "summary": "List this Agent's allowlisted project member change requests (requires explicit member_manage grant)",
                "responses": {
                    "200": { "description": "List of AgentMemberChangeRequestRecord items" },
                    "403": { "description": "Missing explicit member_manage grant" },
                    "404": { "description": "Project not found or unauthorized" }
                }
            },
            "post": {
                "operationId": "extRequestMemberChange",
                "summary": "Submit an allowlisted project member add/remove request pending human confirmation",
                "responses": {
                    "201": { "description": "Pending AgentMemberChangeRequestRecord envelope" },
                    "403": { "description": "Not in allowlist, role ceiling exceeded, self/agent target forbidden, quota exceeded, or missing member_manage grant" },
                    "404": { "description": "Project or target user not found" }
                }
            }
        }),
    );
    paths.insert(
        "/api/v1/ext/projects/creation-requests".to_owned(),
        json!({
            "post": {
                "operationId": "extCreateProjectRequest",
                "summary": "Submit an Agent project-creation request requiring human owner confirmation",
                "responses": {
                    "201": { "description": "Pending ExtProjectCreationRequestRecord envelope" },
                    "403": { "description": "Agent lacks independent can_create_project capability" }
                }
            }
        }),
    );
    paths.insert(
        "/api/v1/ext/projects/creation-requests/{request_uid}".to_owned(),
        json!({
            "get": {
                "operationId": "extGetProjectCreationRequest",
                "summary": "Check status of an Agent's own project-creation request",
                "responses": { "200": { "description": "ExtProjectCreationRequestRecord envelope" } }
            }
        }),
    );
}

fn insert_task_doc_openapi_paths(paths: &mut serde_json::Map<String, Value>) {
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/tasks".to_owned(),
        json!({
            "get": { "operationId": "extListTasks", "summary": "List tasks (tasks grant)", "responses": { "200": { "description": "ExtCursorPage of ExtTaskRecord" } } },
            "post": { "operationId": "extCreateTask", "summary": "Create task with approval or preauth", "responses": { "201": { "description": "Created task envelope" } } }
        }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/tasks/{task_uid}".to_owned(),
        json!({
            "get": { "operationId": "extGetTask", "summary": "Fetch a single task", "responses": { "200": { "description": "Task envelope" } } },
            "patch": { "operationId": "extUpdateTask", "summary": "Update task with expected_version", "responses": { "200": { "description": "Updated task envelope" } } }
        }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/tasks/{task_uid}/complete".to_owned(),
        json!({
            "post": { "operationId": "extCompleteTask", "summary": "Complete human-assigned task (rejects Agent-assigned tasks 409)", "responses": { "200": { "description": "Completed task envelope" } } }
        }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/tasks/{task_uid}/claim".to_owned(),
        json!({
            "post": {
                "operationId": "extClaimAgentTask",
                "summary": "Atomically claim a waiting_pickup Agent task lease (409 LEASE_ALREADY_HELD or TASK_CANCELLED on conflict)",
                "responses": {
                    "200": { "description": "AgentClaimReceipt with one-time lease_token and lease_generation" },
                    "409": { "description": "Lease already held, task cancelled, or invalid dispatch state" }
                }
            }
        }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/tasks/{task_uid}/renew".to_owned(),
        json!({
            "post": {
                "operationId": "extRenewAgentTaskLease",
                "summary": "Renew an active Agent task lease verifying lease_token and lease_generation",
                "responses": {
                    "200": { "description": "AgentLeaseRenewReceipt" },
                    "409": { "description": "Lease expired/stale or task cancelled" }
                }
            }
        }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/tasks/{task_uid}/progress".to_owned(),
        json!({
            "post": {
                "operationId": "extReportAgentTaskProgress",
                "summary": "Report sanitized execution progress for an actively leased Agent task",
                "responses": {
                    "200": { "description": "Updated AgentDispatchDetail" },
                    "403": { "description": "Reassigned, revoked, or unauthorized" },
                    "409": { "description": "Lease expired/stale, cancelled, or project archived" }
                }
            }
        }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/tasks/{task_uid}/block".to_owned(),
        json!({
            "post": {
                "operationId": "extBlockAgentTask",
                "summary": "Report missing_permission, blocked, or failed status, release lease, and notify assigner",
                "responses": {
                    "200": { "description": "Updated AgentDispatchDetail (blocked)" },
                    "403": { "description": "Reassigned, revoked, or unauthorized" },
                    "409": { "description": "Lease expired/stale, cancelled, or project archived" }
                }
            }
        }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/tasks/{task_uid}/pause-approval".to_owned(),
        json!({
            "post": {
                "operationId": "extPauseAgentTaskApproval",
                "summary": "Pause execution into waiting_approval, immediately release lease, and prevent re-dispatch until human approval",
                "responses": {
                    "200": { "description": "Updated AgentDispatchDetail (waiting_approval)" },
                    "403": { "description": "Reassigned, revoked, or unauthorized" },
                    "409": { "description": "Lease expired/stale, cancelled, or project archived" }
                }
            }
        }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/tasks/{task_uid}/deliver".to_owned(),
        json!({
            "post": {
                "operationId": "extSubmitAgentTaskDelivery",
                "summary": "Submit Agent deliverable with server-side artifact readback verification, release lease, and transition to pending_review or authorized auto-complete",
                "responses": {
                    "200": { "description": "AgentDeliverySubmitResult ({ dispatch, delivery })" },
                    "400": { "description": "Missing lease_token or change_summary" },
                    "403": { "description": "Reassigned, revoked, or unauthorized" },
                    "409": { "description": "Lease expired/stale, cancelled, or project archived" }
                }
            }
        }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/tasks/{task_uid}/deliveries".to_owned(),
        json!({
            "get": {
                "operationId": "extListAgentTaskDeliveries",
                "summary": "List immutable Agent delivery revisions and human review feedback for a task",
                "responses": {
                    "200": { "description": "{ items: AgentDeliveryRecord[] } ordered by revision_no ASC" },
                    "403": { "description": "Agent lacks tasks grant or is inactive" },
                    "404": { "description": "Project or dispatch not found" }
                }
            }
        }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/tasks/{task_uid}/comments".to_owned(),
        json!({
            "get": { "operationId": "extListTaskComments", "summary": "List task comments", "responses": { "200": { "description": "ExtCursorPage of ExtCommentItem" } } },
            "post": { "operationId": "extCreateTaskComment", "summary": "Create task comment", "responses": { "201": { "description": "Created comment envelope" } } }
        }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/docs".to_owned(),
        json!({
            "get": { "operationId": "extListDocs", "summary": "List project documents (docs grant)", "responses": { "200": { "description": "ExtCursorPage of ExtDocSummary" } } },
            "post": { "operationId": "extCreateDoc", "summary": "Create block-structured document", "responses": { "201": { "description": "Created ExtDocDetail envelope" } } }
        }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/docs/{doc_uid}".to_owned(),
        json!({ "get": { "operationId": "extGetDoc", "summary": "Fetch document detail", "responses": { "200": { "description": "ExtDocDetail envelope" } } } }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/docs/{doc_uid}/blocks".to_owned(),
        json!({ "get": { "operationId": "extReadDocBlocks", "summary": "Read stable block_uid records", "responses": { "200": { "description": "Ordered block list" } } } }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/docs/{doc_uid}/diff-preview".to_owned(),
        json!({ "post": { "operationId": "extPreviewDocDiff", "summary": "Zero-write block diff preview", "responses": { "200": { "description": "ExtDocDiffPreview envelope" } } } }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/docs/{doc_uid}/local-edit".to_owned(),
        json!({ "post": { "operationId": "extLocalEditDoc", "summary": "Block-scoped local edit", "responses": { "200": { "description": "Updated ExtDocDetail envelope" } } } }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/docs/{doc_uid}/versions".to_owned(),
        json!({ "get": { "operationId": "extListDocVersions", "summary": "List document versions", "responses": { "200": { "description": "Document versions list" } } } }),
    );
}

fn insert_table_openapi_paths(paths: &mut serde_json::Map<String, Value>) {
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/tables".to_owned(),
        json!({
            "get": { "operationId": "extListTables", "summary": "List project tables", "responses": { "200": { "description": "ExtCursorPage of ExtTableSummary" } } },
            "post": { "operationId": "extCreateTable", "summary": "Create structured table", "responses": { "201": { "description": "ExtTableSchemaDetail envelope" } } }
        }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/tables/{table_uid}".to_owned(),
        json!({ "get": { "operationId": "extGetTableSchema", "summary": "Get table schema", "responses": { "200": { "description": "ExtTableSchemaDetail envelope" } } } }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/fields".to_owned(),
        json!({ "post": { "operationId": "extCreateTableField", "summary": "Create table field", "responses": { "201": { "description": "Field and schema_version" } } } }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/fields/{field_uid}".to_owned(),
        json!({ "patch": { "operationId": "extUpdateTableField", "summary": "Update table field", "responses": { "200": { "description": "Updated field and schema_version" } } } }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/relations".to_owned(),
        json!({ "post": { "operationId": "extCreateTableRelation", "summary": "Create table relation", "responses": { "201": { "description": "RelationDefView envelope" } } } }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/formulas/validate".to_owned(),
        json!({ "post": { "operationId": "extValidateTableFormula", "summary": "Validate formula and detect cycles", "responses": { "200": { "description": "ExtFormulaValidationResult envelope" } } } }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/fields/{field_uid}/formula".to_owned(),
        json!({ "put": { "operationId": "extSetTableFieldFormula", "summary": "Set validated field formula", "responses": { "200": { "description": "ExtFormulaValidationResult envelope" } } } }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/views".to_owned(),
        json!({
            "get": { "operationId": "extListTableViews", "summary": "List table views", "responses": { "200": { "description": "Views list" } } },
            "post": { "operationId": "extCreateTableView", "summary": "Create table view", "responses": { "201": { "description": "ExtTableViewRecord envelope" } } }
        }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/records/query".to_owned(),
        json!({ "post": { "operationId": "extQueryTableRecords", "summary": "Query table records with sensitive redaction", "responses": { "200": { "description": "ExtTableRecordPage" } } } }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/records/aggregate".to_owned(),
        json!({ "post": { "operationId": "extAggregateTableRecords", "summary": "Engine-computed table aggregation", "responses": { "200": { "description": "ExtAggregateResult envelope" } } } }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/records/batch".to_owned(),
        json!({ "post": { "operationId": "extBatchMutateTableRecords", "summary": "Batch mutate records by stable record_uid and field_uid", "responses": { "200": { "description": "ExtBatchMutateResult envelope" } } } }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/fields/{field_uid}/autofill/run".to_owned(),
        json!({ "post": { "operationId": "extRunTableAutofill", "summary": "Run ai_fill column auto-fill under verified human approval", "responses": { "200": { "description": "AutofillRunResult envelope" } } } }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/export".to_owned(),
        json!({ "get": { "operationId": "extExportTable", "summary": "Export table as CSV or JSON with sensitive redaction and formula sanitization", "responses": { "200": { "description": "ExtTableExportResult envelope" } } } }),
    );
}

fn insert_workbook_openapi_paths(paths: &mut serde_json::Map<String, Value>) {
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/workbooks".to_owned(),
        json!({
            "get": { "operationId": "extListWorkbooks", "summary": "List project workbooks (workbooks grant)", "responses": { "200": { "description": "ExtCursorPage of WorkbookSummary" } } },
            "post": { "operationId": "extCreateWorkbook", "summary": "Create headless workbook", "responses": { "201": { "description": "WorkbookDetail envelope" } } }
        }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/workbooks/{wb_uid}/sheets".to_owned(),
        json!({
            "get": { "operationId": "extListWorkbookSheets", "summary": "List workbook sheets", "responses": { "200": { "description": "ExtWorkbookSheetsResult" } } },
            "post": { "operationId": "extCreateWorkbookSheet", "summary": "Create workbook sheet", "responses": { "201": { "description": "ExtCreateSheetResult" } } }
        }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/workbooks/{wb_uid}/ranges/read".to_owned(),
        json!({ "post": { "operationId": "extReadWorkbookRange", "summary": "Read cell range values, formulas, and styles", "responses": { "200": { "description": "ExtReadRangeResult envelope" } } } }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/workbooks/{wb_uid}/ranges/write".to_owned(),
        json!({ "post": { "operationId": "extWriteWorkbookRange", "summary": "Write cells or range with expected_version check", "responses": { "200": { "description": "ExtWorkbookMutationResult envelope" } } } }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/workbooks/{wb_uid}/ranges/append".to_owned(),
        json!({ "post": { "operationId": "extAppendWorkbookRows", "summary": "Append rows to a sheet", "responses": { "200": { "description": "ExtWorkbookAppendResult envelope" } } } }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/workbooks/{wb_uid}/ranges/format".to_owned(),
        json!({ "post": { "operationId": "extFormatWorkbookRange", "summary": "Format cell range styles and number formats", "responses": { "200": { "description": "ExtWorkbookMutationResult envelope" } } } }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/workbooks/{wb_uid}/ranges/formula".to_owned(),
        json!({ "post": { "operationId": "extSetWorkbookFormulas", "summary": "Set formulas on target cells", "responses": { "200": { "description": "ExtWorkbookMutationResult envelope" } } } }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/workbooks/{wb_uid}/recalc".to_owned(),
        json!({ "post": { "operationId": "extRecalcWorkbook", "summary": "Run headless deterministic WorkbookJobService recalculation", "responses": { "200": { "description": "ExtWorkbookRecalcResult envelope" } } } }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/workbooks/{wb_uid}/verify".to_owned(),
        json!({ "post": { "operationId": "extVerifyWorkbookReadback", "summary": "Verify readback values, formulas, and zero formula errors", "responses": { "200": { "description": "ExtWorkbookVerifyResult envelope" } } } }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/workbooks/{wb_uid}/versions".to_owned(),
        json!({
            "get": { "operationId": "extListWorkbookVersions", "summary": "List saved workbook versions", "responses": { "200": { "description": "ExtWorkbookVersionsResult" } } },
            "post": { "operationId": "extSaveWorkbookVersion", "summary": "Save labeled restore-compatible workbook version", "responses": { "201": { "description": "ExtSaveVersionResult" } } }
        }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/workbooks/{wb_uid}/export".to_owned(),
        json!({ "post": { "operationId": "extExportWorkbook", "summary": "Headless XLSX/PDF export with OOXML/calamine readback verification", "responses": { "200": { "description": "ExtWorkbookExportResult envelope" } } } }),
    );
}

fn insert_files_exec_openapi_paths(paths: &mut serde_json::Map<String, Value>) {
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/files".to_owned(),
        json!({ "get": { "operationId": "extListFiles", "summary": "Cursor-paginated list of project files", "responses": { "200": { "description": "ExtCursorPage of ExtFileSummary" } } } }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/files/upload-sessions".to_owned(),
        json!({ "post": { "operationId": "extCreateFileUploadSession", "summary": "Start chunked upload session for original or new file version", "responses": { "201": { "description": "UploadSessionInfo envelope" } } } }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/files/upload-sessions/{session_uid}/chunks/{chunk_index}".to_owned(),
        json!({ "put": { "operationId": "extUploadFileChunk", "summary": "Upload raw binary or base64 JSON file chunk", "responses": { "200": { "description": "Updated UploadSessionInfo envelope" } } } }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/files/upload-sessions/{session_uid}/complete".to_owned(),
        json!({ "post": { "operationId": "extCompleteFileUpload", "summary": "Commit uploaded file version", "responses": { "201": { "description": "StoredFileVersion envelope" } } } }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/files/{file_uid}/versions".to_owned(),
        json!({ "get": { "operationId": "extListFileVersions", "summary": "List immutable file versions", "responses": { "200": { "description": "ExtFileVersionsResult" } } } }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/files/{file_uid}/download".to_owned(),
        json!({ "get": { "operationId": "extDownloadFile", "summary": "Download file bytes with live revocation and files_download grant verification", "responses": { "200": { "description": "Raw file bytes" } } } }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/files/{file_uid}/parse-status".to_owned(),
        json!({ "get": { "operationId": "extGetFileParseStatus", "summary": "Query file parse progress and preview metadata", "responses": { "200": { "description": "ExtFileParseStatus envelope" } } } }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/ai/change-plans".to_owned(),
        json!({ "post": { "operationId": "extCreateChangePlan", "summary": "Create draft AI change plan with zero business writes", "responses": { "201": { "description": "ExtChangePlanDetail envelope" } } } }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/ai/change-plans/{plan_uid}/submit-for-approval".to_owned(),
        json!({ "post": { "operationId": "extSubmitChangePlanForApproval", "summary": "Submit change plan for human approval", "responses": { "201": { "description": "ExtSubmitApprovalResult" } } } }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/ai/approvals/{approval_uid}".to_owned(),
        json!({ "get": { "operationId": "extGetApprovalStatus", "summary": "Read-only query of approval status", "responses": { "200": { "description": "ExtApprovalSummary envelope" } } } }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/ai/runs/{run_uid}".to_owned(),
        json!({ "get": { "operationId": "extGetRunStatus", "summary": "Query execution run with bounded step pagination and optional expiring ext_result_refs", "responses": { "200": { "description": "ExtRunStatusResult" } } } }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/ai/runs/{run_uid}/cancel".to_owned(),
        json!({ "post": { "operationId": "extCancelRun", "summary": "Idempotently cancel an active run", "responses": { "200": { "description": "ExtCancelRunResult" } } } }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/ai/runs/{run_uid}/retry".to_owned(),
        json!({ "post": { "operationId": "extRetryRun", "summary": "Idempotently retry failed run steps only", "responses": { "200": { "description": "ExtRetryRunResult" } } } }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/ai/runs/{run_uid}/restore-request".to_owned(),
        json!({ "post": { "operationId": "extRequestRunRestore", "summary": "Create a human-approval-gated restore request (never directly mutates business data)", "responses": { "201": { "description": "ExtRestoreRequestResult envelope" } } } }),
    );
    paths.insert(
        "/api/v1/ext/projects/{project_uid}/resources/{kind}/{uid}/versions".to_owned(),
        json!({ "get": { "operationId": "extListResourceVersions", "summary": "List version history for task, doc, table, workbook, or file", "responses": { "200": { "description": "ExtResourceVersionsResult" } } } }),
    );
}

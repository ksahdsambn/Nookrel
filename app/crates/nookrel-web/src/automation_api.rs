//! Automation Rules Engine HTTP API (T144, PRD 11.4).

use crate::auth_api::{api_err, now_ms, request_id, require_active_session, require_services};
use crate::{WebState, with_private_headers};
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{Extensions, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use nookrel_adapters::automations::{
    AutomationError, CreateAutomationRuleInput, CreateFromTemplateInput, list_builtin_templates,
};
use nookrel_adapters::observability::redact_secrets;
use serde::Deserialize;
use serde_json::{Value, json};

pub fn automation_routes() -> Router<WebState> {
    Router::new()
        .route("/api/v1/automations", get(list_automations))
        .route("/api/v1/automations/templates", get(list_templates))
        .route(
            "/api/v1/projects/{project_uid}/automations",
            post(create_automation),
        )
        .route(
            "/api/v1/projects/{project_uid}/automations/from-template",
            post(create_automation_from_template),
        )
        .route(
            "/api/v1/projects/{project_uid}/automations/dispatch-event",
            post(dispatch_project_event),
        )
        .route(
            "/api/v1/automations/{rule_uid}/toggle",
            post(toggle_automation),
        )
        .route(
            "/api/v1/automations/{rule_uid}/simulate",
            post(simulate_automation),
        )
        .route(
            "/api/v1/automations/{rule_uid}/backfill",
            post(backfill_automation),
        )
        .route("/api/v1/automations/{rule_uid}/runs", get(list_runs))
        .route("/api/v1/automations/{rule_uid}", delete(delete_automation))
}

fn map_automation_err(err: AutomationError, rid: String) -> Response {
    match err {
        AutomationError::InvalidInput(msg) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "ui.state.error",
            msg,
            rid,
        ),
        AutomationError::Forbidden(msg) => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            msg,
            rid,
        ),
        AutomationError::NotFound(msg) => api_err(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "ui.state.not_found",
            msg,
            rid,
        ),
        AutomationError::Conflict(msg) => {
            api_err(StatusCode::CONFLICT, "CONFLICT", "ui.state.error", msg, rid)
        }
        AutomationError::Db(msg) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL_ERROR",
            "system.error.internal",
            redact_secrets(&msg),
            rid,
        ),
    }
}

#[derive(Debug, Default, Deserialize)]
struct ListRulesQuery {
    #[serde(default)]
    project_uid: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct ListRunsQuery {
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Debug, Default, Deserialize)]
struct ToggleRuleBody {
    #[serde(default)]
    enabled: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
struct SimulateRuleBody {
    #[serde(default)]
    target_key: Option<String>,
    #[serde(default)]
    now_ms: Option<i64>,
}

#[derive(Debug, Default, Deserialize)]
struct BackfillRuleBody {
    #[serde(default)]
    target_key: Option<String>,
    #[serde(default)]
    target_keys: Vec<String>,
    #[serde(default)]
    cycle_key: Option<String>,
    #[serde(default)]
    now_ms: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct DispatchEventBody {
    trigger_type: String,
    #[serde(default)]
    target_key: String,
    #[serde(default)]
    cycle_key: Option<String>,
    #[serde(default, alias = "payload")]
    event_payload: Value,
    #[serde(default)]
    trigger_source: String,
    #[serde(default)]
    trigger_depth: i64,
    #[serde(default)]
    now_ms: Option<i64>,
}

fn parse_optional_json<T: Default + serde::de::DeserializeOwned>(
    bytes: &Bytes,
    rid: &str,
) -> Result<T, Response> {
    if bytes.is_empty() || bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(T::default());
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

async fn list_automations(
    State(state): State<WebState>,
    Query(q): Query<ListRulesQuery>,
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
    match svc
        .automations
        .list_rules(&active.user_uid, q.project_uid.as_deref())
        .await
    {
        Ok(rules) => {
            with_private_headers((StatusCode::OK, Json(json!({ "rules": rules }))).into_response())
        }
        Err(e) => map_automation_err(e, rid),
    }
}

async fn create_automation(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<CreateAutomationRuleInput>,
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
        .automations
        .create_rule(&active.user_uid, &project_uid, body, &rid, now_ms())
        .await
    {
        Ok(rule) => with_private_headers((StatusCode::CREATED, Json(rule)).into_response()),
        Err(e) => map_automation_err(e, rid),
    }
}

async fn toggle_automation(
    State(state): State<WebState>,
    Path(rule_uid): Path<String>,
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
    let body: ToggleRuleBody = match parse_optional_json(&body_bytes, &rid) {
        Ok(v) => v,
        Err(r) => return r,
    };
    match svc
        .automations
        .set_rule_enabled(&active.user_uid, &rule_uid, body.enabled, &rid, now_ms())
        .await
    {
        Ok(rule) => with_private_headers((StatusCode::OK, Json(rule)).into_response()),
        Err(e) => map_automation_err(e, rid),
    }
}

async fn simulate_automation(
    State(state): State<WebState>,
    Path(rule_uid): Path<String>,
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
    let body: SimulateRuleBody = match parse_optional_json(&body_bytes, &rid) {
        Ok(v) => v,
        Err(r) => return r,
    };
    if body.now_ms.is_some() && !state.allow_test_fault_injection {
        return api_err(
            StatusCode::BAD_REQUEST,
            "TEST_CLOCK_OVERRIDE_DISABLED",
            "ui.state.error",
            "client-supplied now_ms clock override is disabled in production",
            rid,
        );
    }
    let ts = body.now_ms.unwrap_or_else(now_ms);
    match svc
        .automations
        .simulate_rule(&active.user_uid, &rule_uid, body.target_key.as_deref(), ts)
        .await
    {
        Ok(run) => with_private_headers((StatusCode::OK, Json(run)).into_response()),
        Err(e) => map_automation_err(e, rid),
    }
}

async fn backfill_automation(
    State(state): State<WebState>,
    Path(rule_uid): Path<String>,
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
    let body: BackfillRuleBody = match parse_optional_json(&body_bytes, &rid) {
        Ok(v) => v,
        Err(r) => return r,
    };
    if body.now_ms.is_some() && !state.allow_test_fault_injection {
        return api_err(
            StatusCode::BAD_REQUEST,
            "TEST_CLOCK_OVERRIDE_DISABLED",
            "ui.state.error",
            "client-supplied now_ms clock override is disabled in production",
            rid,
        );
    }
    let mut targets = body.target_keys;
    if let Some(single) = body.target_key {
        let trimmed = single.trim();
        if !trimmed.is_empty() && !targets.iter().any(|t| t.trim() == trimmed) {
            targets.push(trimmed.to_owned());
        }
    }
    let ts = body.now_ms.unwrap_or_else(now_ms);
    match svc
        .automations
        .backfill_rule(
            &active.user_uid,
            &rule_uid,
            targets,
            body.cycle_key.as_deref(),
            &rid,
            ts,
        )
        .await
    {
        Ok(runs) => {
            with_private_headers((StatusCode::OK, Json(json!({ "runs": runs }))).into_response())
        }
        Err(e) => map_automation_err(e, rid),
    }
}

async fn list_runs(
    State(state): State<WebState>,
    Path(rule_uid): Path<String>,
    Query(q): Query<ListRunsQuery>,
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
    match svc
        .automations
        .list_runs(&active.user_uid, &rule_uid, q.limit)
        .await
    {
        Ok(runs) => {
            with_private_headers((StatusCode::OK, Json(json!({ "runs": runs }))).into_response())
        }
        Err(e) => map_automation_err(e, rid),
    }
}

async fn delete_automation(
    State(state): State<WebState>,
    Path(rule_uid): Path<String>,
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
        .automations
        .delete_rule(&active.user_uid, &rule_uid, &rid, now_ms())
        .await
    {
        Ok(()) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({ "deleted": true, "rule_uid": rule_uid })),
            )
                .into_response(),
        ),
        Err(e) => map_automation_err(e, rid),
    }
}

async fn list_templates(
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
    let templates = list_builtin_templates();
    with_private_headers((StatusCode::OK, Json(json!({ "templates": templates }))).into_response())
}

async fn create_automation_from_template(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<CreateFromTemplateInput>,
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
        .automations
        .create_rule_from_template(&active.user_uid, &project_uid, body, &rid, now_ms())
        .await
    {
        Ok(rule) => with_private_headers((StatusCode::CREATED, Json(rule)).into_response()),
        Err(e) => map_automation_err(e, rid),
    }
}

async fn dispatch_project_event(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<DispatchEventBody>,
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
    // Verify admin permission on project before dispatching manual/event trigger.
    if let Err(e) = svc
        .automations
        .list_rules(&active.user_uid, Some(&project_uid))
        .await
    {
        return map_automation_err(e, rid);
    }
    if body.now_ms.is_some() && !state.allow_test_fault_injection {
        return api_err(
            StatusCode::BAD_REQUEST,
            "TEST_CLOCK_OVERRIDE_DISABLED",
            "ui.state.error",
            "client-supplied now_ms clock override is disabled in production",
            rid,
        );
    }
    let ts = body.now_ms.unwrap_or_else(now_ms);
    let src = if body.trigger_source.trim().is_empty() {
        format!("api:{}", active.user_uid)
    } else {
        body.trigger_source
    };
    let payload = if body.event_payload.is_null() {
        json!({})
    } else {
        body.event_payload
    };
    match svc
        .automations
        .dispatch_project_event(
            &project_uid,
            &body.trigger_type,
            &body.target_key,
            body.cycle_key.as_deref(),
            payload,
            &src,
            body.trigger_depth,
            ts,
        )
        .await
    {
        Ok(runs) => {
            with_private_headers((StatusCode::OK, Json(json!({ "runs": runs }))).into_response())
        }
        Err(e) => map_automation_err(e, rid),
    }
}

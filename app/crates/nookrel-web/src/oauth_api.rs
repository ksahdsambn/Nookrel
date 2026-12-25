//! OAuth 2.1 + PKCE `S256` HTTP Routes, RFC 9728/8414 Metadata Discovery,
//! Human Consent API, Token Exchange / Rotation, RFC 7009 Revocation,
//! and Delegation Management (T136).
//!
//! Routes (mounted on the SAME single-port Axum router):
//! - `GET  /.well-known/oauth-protected-resource` (RFC 9728)
//! - `GET  /.well-known/oauth-protected-resource/mcp` (RFC 9728 path-insertion compat)
//! - `GET  /.well-known/oauth-authorization-server` (RFC 8414)
//! - `POST /oauth/register` (RFC 7591 compat DCR / pre-registered / CIMD)
//! - `GET  /api/v1/oauth/authorize/context` (authenticated human session only; Agent -> `403`)
//! - `POST /api/v1/oauth/authorize/decision` (authenticated human session + CSRF; Agent -> `403`)
//! - `POST /oauth/token` (`application/x-www-form-urlencoded` or `application/json`)
//! - `POST /oauth/revoke` (RFC 7009; form or JSON)
//! - `GET  /api/v1/oauth/delegations` (authenticated human session)
//! - `POST /api/v1/oauth/delegations/{delegation_uid}/revoke` (human session + CSRF)
//!
//! Note: `GET /oauth/authorize` is served by the existing SPA fallback (`/index.html`),
//! mounting the lazy-loaded bilingual `OAuthConsentView.svelte` page.

use crate::auth_api::{
    api_err, now_ms, request_id, require_active_session, require_services, resolve_client_ip,
};
use crate::mcp_api::resolve_request_origin;
use crate::{PeerAddr, WebState, with_private_headers};
use axum::body::Bytes;
use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::{Extensions, HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use nookrel_adapters::oauth_service::{
    OAuthAuthorizeDecisionInput, OAuthAuthorizeQuery, OAuthCodeExchangeInput, OAuthError,
    OAuthRefreshExchangeInput, OAuthRegisterClientInput, OAuthService,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, SocketAddr};
use std::sync::{Mutex, OnceLock};

const DCR_RATE_LIMIT_WINDOW_MS: i64 = 60_000;
const DCR_RATE_LIMIT_MAX_PER_IP: usize = 10;

fn check_dcr_ip_rate_limit(client_ip: &str, now: i64) -> Result<(), i64> {
    static DCR_LIMITER: OnceLock<Mutex<HashMap<String, VecDeque<i64>>>> = OnceLock::new();
    let map_mutex = DCR_LIMITER.get_or_init(|| Mutex::new(HashMap::new()));
    let mut map = map_mutex.lock().expect("dcr rate limiter lock");
    if map.len() >= 4096 {
        map.retain(|_, q| {
            q.back()
                .is_some_and(|&ts| now.saturating_sub(ts) <= DCR_RATE_LIMIT_WINDOW_MS)
        });
    }
    let q = map.entry(client_ip.to_owned()).or_default();
    while let Some(&front) = q.front() {
        if now.saturating_sub(front) > DCR_RATE_LIMIT_WINDOW_MS {
            q.pop_front();
        } else {
            break;
        }
    }
    if q.len() >= DCR_RATE_LIMIT_MAX_PER_IP {
        let oldest = q.front().copied().unwrap_or(now);
        let retry_ms = (DCR_RATE_LIMIT_WINDOW_MS - now.saturating_sub(oldest)).max(1_000);
        return Err(retry_ms);
    }
    q.push_back(now);
    Ok(())
}

fn extract_peer_ip(extensions: &Extensions) -> Option<IpAddr> {
    extensions
        .get::<ConnectInfo<PeerAddr>>()
        .map(|ConnectInfo(PeerAddr(addr))| addr.ip())
        .or_else(|| {
            extensions
                .get::<ConnectInfo<SocketAddr>>()
                .map(|ConnectInfo(addr)| addr.ip())
        })
}

pub fn oauth_routes() -> Router<WebState> {
    Router::new()
        .route(
            "/.well-known/oauth-protected-resource",
            get(get_protected_resource_metadata),
        )
        .route(
            "/.well-known/oauth-protected-resource/mcp",
            get(get_protected_resource_metadata),
        )
        .route(
            "/.well-known/oauth-authorization-server",
            get(get_authorization_server_metadata),
        )
        .route("/oauth/register", post(register_oauth_client))
        .route("/oauth/token", post(oauth_token))
        .route("/oauth/revoke", post(oauth_revoke))
        .route(
            "/api/v1/oauth/authorize/context",
            get(get_authorize_context),
        )
        .route(
            "/api/v1/oauth/authorize/decision",
            post(post_authorize_decision),
        )
        .route("/api/v1/oauth/delegations", get(list_delegations))
        .route(
            "/api/v1/oauth/delegations/{delegation_uid}/revoke",
            post(revoke_delegation),
        )
}

fn map_oauth_error_rfc6749(err: OAuthError, rid: &str) -> Response {
    let status = StatusCode::from_u16(err.http_status()).unwrap_or(StatusCode::BAD_REQUEST);
    let oauth_code = err.oauth_error_code();
    let msg = err.to_string();
    with_private_headers(
        (
            status,
            Json(json!({
                "error": oauth_code,
                "error_description": msg,
                "code": oauth_code.to_ascii_uppercase(),
                "message": msg,
                "request_id": rid,
            })),
        )
            .into_response(),
    )
}

fn map_oauth_api_error(err: OAuthError, rid: String) -> Response {
    let status = StatusCode::from_u16(err.http_status()).unwrap_or(StatusCode::BAD_REQUEST);
    let code = match &err {
        OAuthError::InvalidRequest(_) => "INVALID_REQUEST",
        OAuthError::InvalidClient(_) => "INVALID_CLIENT",
        OAuthError::InvalidGrant(_) => "INVALID_GRANT",
        OAuthError::InvalidScope(_) => "INVALID_SCOPE",
        OAuthError::InvalidTarget(_) => "INVALID_TARGET",
        OAuthError::AccessDenied(_) => "ACCESS_DENIED",
        OAuthError::Forbidden(_) => "FORBIDDEN",
        OAuthError::NotFound(_) => "NOT_FOUND",
        OAuthError::Db(_) | OAuthError::Sqlite(_) | OAuthError::Internal(_) => "INTERNAL_ERROR",
    };
    let msg_id = match &err {
        OAuthError::Forbidden(_) | OAuthError::AccessDenied(_) => "auth.error.forbidden",
        OAuthError::NotFound(_) => "ui.state.not_found",
        OAuthError::Db(_) | OAuthError::Sqlite(_) | OAuthError::Internal(_) => {
            "system.error.internal"
        }
        _ => "auth.error.invalid_input",
    };
    api_err(status, code, msg_id, err.to_string(), rid)
}

fn percent_decode_form(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hex = &raw[i + 1..i + 3];
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                } else {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_form_or_json_fields(
    headers: &HeaderMap,
    raw: &Bytes,
) -> Result<HashMap<String, String>, String> {
    let ct = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    let trimmed = raw
        .iter()
        .copied()
        .skip_while(|b| b.is_ascii_whitespace())
        .collect::<Vec<u8>>();

    if ct.contains("application/json") || trimmed.first() == Some(&b'{') {
        let val: Value =
            serde_json::from_slice(raw).map_err(|e| format!("invalid JSON payload: {e}"))?;
        let obj = val
            .as_object()
            .ok_or_else(|| "JSON payload must be an object".to_owned())?;
        let mut map = HashMap::with_capacity(obj.len());
        for (k, v) in obj {
            let s = match v {
                Value::String(st) => st.clone(),
                Value::Null => continue,
                other => other.to_string(),
            };
            map.insert(k.clone(), s);
        }
        return Ok(map);
    }

    let text = std::str::from_utf8(raw).map_err(|_| "invalid UTF-8 form body".to_owned())?;
    let mut map = HashMap::new();
    for pair in text.split('&') {
        if pair.is_empty() {
            continue;
        }
        if let Some((k, v)) = pair.split_once('=') {
            map.insert(percent_decode_form(k), percent_decode_form(v));
        } else {
            map.insert(percent_decode_form(pair), String::new());
        }
    }
    Ok(map)
}

async fn get_protected_resource_metadata(
    State(state): State<WebState>,
    extensions: Extensions,
    headers: HeaderMap,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let origin = resolve_request_origin(&state, &services, &extensions, &headers);
    let meta = OAuthService::protected_resource_metadata(&origin);
    with_private_headers((StatusCode::OK, Json(meta)).into_response())
}

async fn get_authorization_server_metadata(
    State(state): State<WebState>,
    extensions: Extensions,
    headers: HeaderMap,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let origin = resolve_request_origin(&state, &services, &extensions, &headers);
    let meta = OAuthService::authorization_server_metadata(&origin);
    with_private_headers((StatusCode::OK, Json(meta)).into_response())
}

#[derive(Debug, Deserialize)]
struct RegisterClientHttpBody {
    #[serde(alias = "name")]
    client_name: String,
    redirect_uris: Vec<String>,
    #[serde(default)]
    allowed_scopes: Vec<String>,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    linked_agent_uid: Option<String>,
}

async fn register_oauth_client(
    State(state): State<WebState>,
    extensions: Extensions,
    headers: HeaderMap,
    raw_body: Bytes,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let now = now_ms();
    let client_ip = resolve_client_ip(
        &headers,
        extract_peer_ip(&extensions),
        &state.trusted_proxies,
    );
    if let Err(retry_ms) = check_dcr_ip_rate_limit(&client_ip, now) {
        let retry_secs = ((retry_ms + 999) / 1_000).max(1);
        let mut resp = with_private_headers(
            (
                StatusCode::TOO_MANY_REQUESTS,
                Json(json!({
                    "error": "temporarily_unavailable",
                    "error_description": "too many dynamic client registrations from this IP; please retry later",
                    "code": "RATE_LIMITED",
                    "retry_after_ms": retry_ms,
                    "request_id": rid,
                })),
            )
                .into_response(),
        );
        if let Ok(hv) = axum::http::HeaderValue::from_str(&retry_secs.to_string()) {
            resp.headers_mut().insert(header::RETRY_AFTER, hv);
        }
        return resp;
    }

    let parsed: RegisterClientHttpBody = match serde_json::from_slice(&raw_body) {
        Ok(b) => b,
        Err(e) => {
            return map_oauth_error_rfc6749(
                OAuthError::InvalidRequest(format!("invalid registration payload: {e}")),
                &rid,
            );
        }
    };
    let mut allowed_scopes = parsed.allowed_scopes;
    if allowed_scopes.is_empty()
        && let Some(ref scope_str) = parsed.scope
    {
        allowed_scopes = scope_str
            .split_whitespace()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
    }
    // Security invariant (`SEC-04`): unauthenticated HTTP DCR ALWAYS forces server-generated
    // `client_id` and `registration_kind = "dynamic"` (ignoring any caller-supplied overrides).
    let input = OAuthRegisterClientInput {
        client_id: None,
        client_name: parsed.client_name,
        registration_kind: Some("dynamic".to_owned()),
        redirect_uris: parsed.redirect_uris,
        allowed_scopes,
        linked_agent_uid: parsed.linked_agent_uid,
    };
    match services.oauth.register_client(input, None).await {
        Ok(record) => {
            let payload = json!({
                "client_id": record.client_id,
                "client_name": record.client_name,
                "registration_kind": record.registration_kind,
                "redirect_uris": record.redirect_uris,
                "allowed_scopes": record.allowed_scopes,
                "linked_agent_uid": record.linked_agent_uid,
                "status": record.status,
                "grant_types": ["authorization_code", "refresh_token"],
                "response_types": ["code"],
                "token_endpoint_auth_method": "none",
                "client_id_issued_at": record.created_at_ms / 1000,
                "created_at_ms": record.created_at_ms,
                "updated_at_ms": record.updated_at_ms,
            });
            with_private_headers((StatusCode::CREATED, Json(payload)).into_response())
        }
        Err(e) => map_oauth_error_rfc6749(e, &rid),
    }
}

async fn get_authorize_context(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Query(query): Query<OAuthAuthorizeQuery>,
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
    if !active.account_kind.eq_ignore_ascii_case("human") {
        return api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            "OAuth consent requires an active human user session",
            rid,
        );
    }
    let origin = resolve_request_origin(&state, &services, &extensions, &headers);
    match services
        .oauth
        .build_authorize_context(&active.user_uid, query, &origin, None)
        .await
    {
        Ok(context) => with_private_headers(
            (StatusCode::OK, Json(json!({ "context": context }))).into_response(),
        ),
        Err(e) => map_oauth_api_error(e, rid),
    }
}

async fn post_authorize_decision(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    raw_body: Bytes,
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
    if !active.account_kind.eq_ignore_ascii_case("human") {
        return api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            "OAuth consent decision cannot be performed by an Agent session",
            rid,
        );
    }
    let input: OAuthAuthorizeDecisionInput = match serde_json::from_slice(&raw_body) {
        Ok(v) => v,
        Err(e) => {
            return api_err(
                StatusCode::BAD_REQUEST,
                "INVALID_INPUT",
                "auth.error.invalid_input",
                format!("invalid authorize decision body: {e}"),
                rid,
            );
        }
    };
    let origin = resolve_request_origin(&state, &services, &extensions, &headers);
    match services
        .oauth
        .decide_authorization(&active.user_uid, &rid, input, &origin, None)
        .await
    {
        Ok(res) => with_private_headers((StatusCode::OK, Json(res)).into_response()),
        Err(e) => map_oauth_api_error(e, rid),
    }
}

async fn oauth_token(
    State(state): State<WebState>,
    headers: HeaderMap,
    raw_body: Bytes,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let fields = match parse_form_or_json_fields(&headers, &raw_body) {
        Ok(f) => f,
        Err(msg) => return map_oauth_error_rfc6749(OAuthError::InvalidRequest(msg), &rid),
    };
    let grant_type = fields
        .get("grant_type")
        .map(String::as_str)
        .unwrap_or("")
        .trim();

    match grant_type {
        "authorization_code" => {
            let client_id = fields.get("client_id").cloned().unwrap_or_default();
            let code = fields.get("code").cloned().unwrap_or_default();
            let redirect_uri = fields.get("redirect_uri").cloned().unwrap_or_default();
            let code_verifier = fields.get("code_verifier").cloned().unwrap_or_default();
            let resource = fields
                .get("resource")
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty());
            if client_id.trim().is_empty()
                || code.trim().is_empty()
                || redirect_uri.trim().is_empty()
                || code_verifier.trim().is_empty()
            {
                return map_oauth_error_rfc6749(
                    OAuthError::InvalidRequest(
                        "authorization_code grant requires client_id, code, redirect_uri, and code_verifier"
                            .to_owned(),
                    ),
                    &rid,
                );
            }
            let input = OAuthCodeExchangeInput {
                client_id,
                code,
                redirect_uri,
                code_verifier,
                resource,
            };
            match services
                .oauth
                .exchange_authorization_code(&rid, input, None)
                .await
            {
                Ok(tok) => with_private_headers((StatusCode::OK, Json(tok)).into_response()),
                Err(e) => map_oauth_error_rfc6749(e, &rid),
            }
        }
        "refresh_token" => {
            let client_id = fields.get("client_id").cloned().unwrap_or_default();
            let refresh_token = fields.get("refresh_token").cloned().unwrap_or_default();
            let resource = fields
                .get("resource")
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty());
            if client_id.trim().is_empty() || refresh_token.trim().is_empty() {
                return map_oauth_error_rfc6749(
                    OAuthError::InvalidRequest(
                        "refresh_token grant requires client_id and refresh_token".to_owned(),
                    ),
                    &rid,
                );
            }
            let input = OAuthRefreshExchangeInput {
                client_id,
                refresh_token,
                resource,
            };
            match services.oauth.rotate_refresh_token(&rid, input, None).await {
                Ok(tok) => with_private_headers((StatusCode::OK, Json(tok)).into_response()),
                Err(e) => map_oauth_error_rfc6749(e, &rid),
            }
        }
        other => with_private_headers(
            (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error": "unsupported_grant_type",
                    "error_description": format!("unsupported grant_type '{other}'"),
                    "code": "UNSUPPORTED_GRANT_TYPE",
                    "request_id": rid,
                })),
            )
                .into_response(),
        ),
    }
}

async fn oauth_revoke(
    State(state): State<WebState>,
    headers: HeaderMap,
    raw_body: Bytes,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let fields = match parse_form_or_json_fields(&headers, &raw_body) {
        Ok(f) => f,
        Err(msg) => return map_oauth_error_rfc6749(OAuthError::InvalidRequest(msg), &rid),
    };
    let token = fields
        .get("token")
        .map(|s| s.trim().to_owned())
        .unwrap_or_default();
    if token.is_empty() {
        return map_oauth_error_rfc6749(
            OAuthError::InvalidRequest("missing token parameter".to_owned()),
            &rid,
        );
    }
    let actor = fields
        .get("client_id")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());
    match services.oauth.revoke_token(&rid, &token, actor, None).await {
        Ok(matched) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({ "revoked": true, "matched": matched })),
            )
                .into_response(),
        ),
        Err(e) => map_oauth_error_rfc6749(e, &rid),
    }
}

async fn list_delegations(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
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
    if !active.account_kind.eq_ignore_ascii_case("human") {
        return api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            "Only human sessions may inspect OAuth delegations",
            rid,
        );
    }
    match services
        .oauth
        .list_delegations_for_human(&active.user_uid, None)
        .await
    {
        Ok(delegations) => with_private_headers(
            (StatusCode::OK, Json(json!({ "delegations": delegations }))).into_response(),
        ),
        Err(e) => map_oauth_api_error(e, rid),
    }
}

#[derive(Debug, Default, Deserialize)]
struct RevokeDelegationBody {
    #[serde(default)]
    reason: String,
}

async fn revoke_delegation(
    State(state): State<WebState>,
    Path(delegation_uid): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    raw_body: Bytes,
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
    if !active.account_kind.eq_ignore_ascii_case("human") {
        return api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            "Only human sessions may revoke OAuth delegations",
            rid,
        );
    }
    let body: RevokeDelegationBody = if raw_body.is_empty() {
        RevokeDelegationBody::default()
    } else {
        serde_json::from_slice(&raw_body).unwrap_or_default()
    };
    match services
        .oauth
        .revoke_delegation(&active.user_uid, &rid, &delegation_uid, &body.reason, None)
        .await
    {
        Ok(delegation) => with_private_headers(
            (StatusCode::OK, Json(json!({ "delegation": delegation }))).into_response(),
        ),
        Err(e) => map_oauth_api_error(e, rid),
    }
}

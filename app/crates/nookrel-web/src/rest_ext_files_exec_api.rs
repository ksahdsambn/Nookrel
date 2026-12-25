//! External Agent REST API v1 — Files, Parse Progress, Change Plans, Approvals,
//! Runs, Idempotent Cancel/Retry, Resource Versions & Restore Requests (T134, PRD §11.2#10a/#11a/#12b).
//!
//! Delegates 100% to the shared channel-agnostic `ExternalOpsService` so T138 Remote MCP
//! reuses identical live revocation checks, file category grants, approval/preauth gates,
//! bounded step pagination + expiring `ext_result_refs`, idempotent cancel/retry, and
//! human-approval-gated restore requests.

use crate::WebState;
use crate::rest_ext_api::{
    attach_standard_ext_headers, ext_error_response, ext_json_response, header_opt,
    parse_optional_i64, parse_optional_limit, require_rest_agent, set_header_str,
};
use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use base64::Engine as _;
use nookrel_adapters::external_ops::{
    ExtCreateChangePlanInput, ExtCreateUploadSessionInput, ExtGetRunQuery, ExtRestoreRequestInput,
    ExtRetryRunInput, ExternalOpsError,
};
use serde::Deserialize;
use serde_json::json;

pub fn rest_ext_files_exec_routes() -> Router<WebState> {
    Router::new()
        .route(
            "/api/v1/ext/projects/{project_uid}/files",
            get(ext_list_files),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/files/upload-sessions",
            post(ext_create_file_upload_session),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/files/upload-sessions/{session_uid}/chunks/{chunk_index}",
            put(ext_upload_file_chunk).layer(DefaultBodyLimit::max(6 * 1024 * 1024)),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/files/upload-sessions/{session_uid}/complete",
            post(ext_complete_file_upload),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/files/{file_uid}/versions",
            get(ext_list_file_versions),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/files/{file_uid}/download",
            get(ext_download_file),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/files/{file_uid}/parse-status",
            get(ext_get_file_parse_status),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/ai/change-plans",
            post(ext_create_change_plan),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/ai/change-plans/{plan_uid}/submit-for-approval",
            post(ext_submit_change_plan_for_approval),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/ai/approvals/{approval_uid}",
            get(ext_get_approval_status),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/ai/runs/{run_uid}",
            get(ext_get_run_status),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/ai/runs/{run_uid}/cancel",
            post(ext_cancel_run),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/ai/runs/{run_uid}/retry",
            post(ext_retry_run),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/ai/runs/{run_uid}/restore-request",
            post(ext_request_run_restore),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/resources/{kind}/{uid}/versions",
            get(ext_list_resource_versions),
        )
}

#[derive(Debug, Default, Deserialize)]
struct RawListFilesQuery {
    #[serde(default)]
    folder_uid: Option<String>,
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    limit: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct RawVersionUidQuery {
    #[serde(default)]
    version_uid: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct RawGetRunQuery {
    #[serde(default)]
    step_cursor: Option<String>,
    #[serde(default)]
    step_limit: Option<String>,
    #[serde(default)]
    create_result_ref: Option<String>,
    #[serde(default)]
    result_ref_ttl_secs: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Base64ChunkBody {
    content_base64: String,
}

fn parse_optional_bool(raw: Option<&str>, field: &str) -> Result<Option<bool>, ExternalOpsError> {
    let Some(s) = raw.map(str::trim).filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    match s.to_ascii_lowercase().as_str() {
        "true" | "1" => Ok(Some(true)),
        "false" | "0" => Ok(Some(false)),
        _ => Err(ExternalOpsError::Validation(format!(
            "{field} must be a boolean"
        ))),
    }
}

fn sanitize_content_disposition_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|c| c.is_ascii_graphic() && *c != '"' && *c != '\\' && *c != ';')
        .take(120)
        .collect();
    if cleaned.is_empty() {
        "download.bin".to_owned()
    } else {
        cleaned
    }
}

async fn ext_list_files(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path(project_uid): Path<String>,
    Query(query): Query<RawListFilesQuery>,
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
    let folder = query
        .folder_uid
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match services
        .external_ops
        .list_files(
            &auth.caller,
            &project_uid,
            folder,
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

async fn ext_list_file_versions(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, file_uid)): Path<(String, String)>,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    match services
        .external_ops
        .list_file_versions(&auth.caller, &project_uid, &file_uid)
        .await
    {
        Ok(res) => ext_json_response(StatusCode::OK, &res, &auth),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_create_file_upload_session(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path(project_uid): Path<String>,
    body_bytes: Bytes,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let mut input: ExtCreateUploadSessionInput = match serde_json::from_slice(&body_bytes) {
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
        input.idempotency_key = header_opt(&headers, "idempotency-key");
    }
    if input.approval_uid.is_none() {
        input.approval_uid = header_opt(&headers, "x-nookrel-approval-uid");
    }
    if input.preauth_uid.is_none() {
        input.preauth_uid = header_opt(&headers, "x-nookrel-preauth-uid");
    }
    match services
        .external_ops
        .create_file_upload_session(&auth.caller, &auth.request_id, &project_uid, input, None)
        .await
    {
        Ok(session) => {
            ext_json_response(StatusCode::CREATED, &json!({ "session": session }), &auth)
        }
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_upload_file_chunk(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, session_uid, chunk_index)): Path<(String, String, i64)>,
    body_bytes: Bytes,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let is_json = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.to_ascii_lowercase().starts_with("application/json"));

    let raw_chunk: Vec<u8> = if is_json {
        let parsed: Base64ChunkBody = match serde_json::from_slice(&body_bytes) {
            Ok(v) => v,
            Err(_) => {
                return ext_error_response(
                    ExternalOpsError::Validation(
                        "expected JSON body with content_base64".to_owned(),
                    ),
                    auth.caller.effective_locale,
                    &auth.request_id,
                    Some(auth.rate_limit),
                );
            }
        };
        match base64::engine::general_purpose::STANDARD.decode(parsed.content_base64.trim()) {
            Ok(b) => b,
            Err(_) => {
                return ext_error_response(
                    ExternalOpsError::Validation("invalid base64 chunk payload".to_owned()),
                    auth.caller.effective_locale,
                    &auth.request_id,
                    Some(auth.rate_limit),
                );
            }
        }
    } else {
        body_bytes.to_vec()
    };

    match services
        .external_ops
        .upload_file_chunk(
            &auth.caller,
            &auth.request_id,
            &project_uid,
            &session_uid,
            chunk_index,
            &raw_chunk,
            None,
        )
        .await
    {
        Ok(session) => ext_json_response(StatusCode::OK, &json!({ "session": session }), &auth),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_complete_file_upload(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, session_uid)): Path<(String, String)>,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    match services
        .external_ops
        .complete_file_upload(
            &auth.caller,
            &auth.request_id,
            &project_uid,
            &session_uid,
            None,
        )
        .await
    {
        Ok(file) => ext_json_response(StatusCode::CREATED, &json!({ "file": file }), &auth),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_download_file(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, file_uid)): Path<(String, String)>,
    Query(query): Query<RawVersionUidQuery>,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let ver_uid = query
        .version_uid
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match services
        .external_ops
        .download_file(
            &auth.caller,
            &auth.request_id,
            &project_uid,
            &file_uid,
            ver_uid,
            None,
        )
        .await
    {
        Ok(dl) => {
            let mut resp = (StatusCode::OK, dl.bytes).into_response();
            let ct = if dl.detected_mime.is_empty() {
                "application/octet-stream"
            } else {
                &dl.detected_mime
            };
            set_header_str(&mut resp, "content-type", ct);
            set_header_str(&mut resp, "x-content-type-options", "nosniff");
            let safe_name = sanitize_content_disposition_name(&dl.name);
            set_header_str(
                &mut resp,
                "content-disposition",
                &format!("attachment; filename=\"{safe_name}\""),
            );
            set_header_str(&mut resp, "x-file-version", &dl.version_no.to_string());
            set_header_str(&mut resp, "x-file-version-uid", &dl.version_uid);
            set_header_str(&mut resp, "x-file-sha256", &dl.sha256_hex);
            set_header_str(&mut resp, "x-file-blake3", &dl.blake3_hex);
            attach_standard_ext_headers(
                resp,
                &auth.request_id,
                auth.caller.effective_locale,
                Some(auth.rate_limit),
            )
        }
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_get_file_parse_status(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, file_uid)): Path<(String, String)>,
    Query(query): Query<RawVersionUidQuery>,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let ver_uid = query
        .version_uid
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match services
        .external_ops
        .get_file_parse_status(&auth.caller, &project_uid, &file_uid, ver_uid)
        .await
    {
        Ok(parse) => ext_json_response(StatusCode::OK, &json!({ "parse": parse }), &auth),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_create_change_plan(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path(project_uid): Path<String>,
    body_bytes: Bytes,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let input: ExtCreateChangePlanInput = match serde_json::from_slice(&body_bytes) {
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
        .create_change_plan(&auth.caller, &auth.request_id, &project_uid, input, None)
        .await
    {
        Ok(plan) => ext_json_response(StatusCode::CREATED, &json!({ "plan": plan }), &auth),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_submit_change_plan_for_approval(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, plan_uid)): Path<(String, String)>,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    match services
        .external_ops
        .submit_change_plan_for_approval(
            &auth.caller,
            &auth.request_id,
            &project_uid,
            &plan_uid,
            None,
        )
        .await
    {
        Ok(res) => ext_json_response(StatusCode::CREATED, &res, &auth),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_get_approval_status(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, approval_uid)): Path<(String, String)>,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    match services
        .external_ops
        .get_approval_status(&auth.caller, &project_uid, &approval_uid, None)
        .await
    {
        Ok(approval) => ext_json_response(StatusCode::OK, &json!({ "approval": approval }), &auth),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_get_run_status(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, run_uid)): Path<(String, String)>,
    Query(query): Query<RawGetRunQuery>,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let step_limit = match parse_optional_limit(query.step_limit.as_deref()) {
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
    let create_result_ref =
        match parse_optional_bool(query.create_result_ref.as_deref(), "create_result_ref") {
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
    let result_ref_ttl_secs =
        match parse_optional_i64(query.result_ref_ttl_secs.as_deref(), "result_ref_ttl_secs") {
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
    let q = ExtGetRunQuery {
        step_cursor: query.step_cursor,
        step_limit,
        create_result_ref,
        result_ref_ttl_secs,
    };
    match services
        .external_ops
        .get_run_status(&auth.caller, &project_uid, &run_uid, q, None)
        .await
    {
        Ok(res) => ext_json_response(StatusCode::OK, &res, &auth),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_cancel_run(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, run_uid)): Path<(String, String)>,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    match services
        .external_ops
        .cancel_run(&auth.caller, &auth.request_id, &project_uid, &run_uid, None)
        .await
    {
        Ok(res) => ext_json_response(StatusCode::OK, &res, &auth),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_retry_run(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, run_uid)): Path<(String, String)>,
    body_bytes: Bytes,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let mut input: ExtRetryRunInput = if body_bytes.is_empty() {
        ExtRetryRunInput::default()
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
    if input.idempotency_key.is_none() {
        input.idempotency_key = header_opt(&headers, "idempotency-key");
    }
    match services
        .external_ops
        .retry_run(
            &auth.caller,
            &auth.request_id,
            &project_uid,
            &run_uid,
            input,
            None,
        )
        .await
    {
        Ok(res) => ext_json_response(StatusCode::OK, &res, &auth),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_request_run_restore(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, run_uid)): Path<(String, String)>,
    body_bytes: Bytes,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let input: ExtRestoreRequestInput = if body_bytes.is_empty() {
        ExtRestoreRequestInput::default()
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
    match services
        .external_ops
        .request_run_restore(
            &auth.caller,
            &auth.request_id,
            &project_uid,
            &run_uid,
            input,
            None,
        )
        .await
    {
        Ok(restore_request) => ext_json_response(
            StatusCode::CREATED,
            &json!({ "restore_request": restore_request }),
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

async fn ext_list_resource_versions(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, kind, uid)): Path<(String, String, String)>,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    match services
        .external_ops
        .list_resource_versions(&auth.caller, &project_uid, &kind, &uid)
        .await
    {
        Ok(res) => ext_json_response(StatusCode::OK, &res, &auth),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

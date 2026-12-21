//! Data Exchange HTTP API (T098–T102):
//! - Archive-only, Open-in-Workbook, and Structured Table Import Sessions
//! - Separate original / preview / derivation copy authorization policies
//! - Inspection, field inference, mapping, deterministic change plans

use crate::auth_api::{api_err, now_ms, request_id, require_active_session, require_services};
use crate::{WebState, with_private_headers};
use axum::extract::{Path, State};
use axum::http::{Extensions, HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post, put};
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use nookrel_adapters::activity::RecordActivityInput;
use nookrel_adapters::data_exchange::{
    CreateImportSessionInput, ExchangeError, UpdateFilePolicyInput, UpdateImportSessionTargetInput,
};
use nookrel_adapters::import_infer::{ImportMappingConfig, InspectImportRequest};
use nookrel_adapters::import_plan::GenerateImportPlanRequest;
use nookrel_adapters::import_publish::{PublishImportRequest, RetryImportRequest};
use nookrel_adapters::table_export::TableExportRequest;
use serde::Deserialize;
use serde_json::json;

pub fn exchange_routes() -> Router<WebState> {
    Router::new()
        .route(
            "/api/v1/projects/{project_uid}/files/{file_uid}/archive-only",
            post(archive_file_only),
        )
        .route(
            "/api/v1/projects/{project_uid}/files/{file_uid}/open-workbook",
            post(open_file_as_workbook),
        )
        .route(
            "/api/v1/projects/{project_uid}/files/{file_uid}/exchange-policy",
            get(get_file_exchange_policy).patch(update_file_exchange_policy),
        )
        .route(
            "/api/v1/projects/{project_uid}/derivations/{derivation_uid}/access",
            patch(update_derivation_access),
        )
        .route(
            "/api/v1/projects/{project_uid}/import-sessions",
            get(list_import_sessions).post(create_import_session),
        )
        .route(
            "/api/v1/projects/{project_uid}/import-sessions/{session_uid}",
            get(get_import_session).patch(update_import_session_target),
        )
        .route(
            "/api/v1/projects/{project_uid}/import-sessions/{session_uid}/cancel",
            post(cancel_import_session),
        )
        .route(
            "/api/v1/projects/{project_uid}/import-sessions/{session_uid}/inspect",
            post(inspect_import_session),
        )
        .route(
            "/api/v1/projects/{project_uid}/import-sessions/{session_uid}/mapping",
            put(save_import_mapping),
        )
        .route(
            "/api/v1/projects/{project_uid}/import-sessions/{session_uid}/plan",
            post(generate_import_plan),
        )
        .route(
            "/api/v1/projects/{project_uid}/import-sessions/{session_uid}/publish",
            post(publish_import_session),
        )
        .route(
            "/api/v1/projects/{project_uid}/import-sessions/{session_uid}/errors.csv",
            get(download_import_errors_csv),
        )
        .route(
            "/api/v1/projects/{project_uid}/import-sessions/{session_uid}/retry",
            post(retry_import_failed_rows),
        )
        .route(
            "/api/v1/projects/{project_uid}/import-sessions/{session_uid}/rollback",
            post(rollback_import_session),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/export",
            post(export_table_authorized),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/fields/{field_uid}/reevaluate-derivations",
            post(reevaluate_sensitive_derivations),
        )
        .route(
            "/api/v1/projects/{project_uid}/derivations/{derivation_uid}/resume-sharing",
            post(resume_derivation_sharing),
        )
}

fn map_exchange_err(err: &ExchangeError, rid: String) -> Response {
    let (status, code, msg_id) = match err {
        ExchangeError::Forbidden(_) => (
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "exchange.error.forbidden",
        ),
        ExchangeError::NotFound(_) => (
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "exchange.error.not_found",
        ),
        ExchangeError::InvalidInput(_) => (
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "exchange.error.invalid_input",
        ),
        ExchangeError::Conflict(_) => (StatusCode::CONFLICT, "CONFLICT", "exchange.error.conflict"),
        ExchangeError::Throttled(msg) => {
            let code = if msg.starts_with("QUEUE_FULL:") {
                "QUEUE_FULL"
            } else {
                "CONCURRENCY_LIMIT"
            };
            (
                StatusCode::TOO_MANY_REQUESTS,
                code,
                "system.error.throttled",
            )
        }
        ExchangeError::ServiceUnavailable(msg) => {
            let code: &'static str = match msg.split(':').next() {
                Some("MEMORY_PRESSURE_PAUSED") => "MEMORY_PRESSURE_PAUSED",
                Some("COMPUTE_DEGRADED_STORAGE_PROTECTED") => "COMPUTE_DEGRADED_STORAGE_PROTECTED",
                Some("STORAGE_INSUFFICIENT_HEADROOM") => "STORAGE_INSUFFICIENT_HEADROOM",
                Some("STORAGE_SAFE_READ_ONLY") => "STORAGE_SAFE_READ_ONLY",
                Some("TEMP_SPACE_EXCEEDED") => "TEMP_SPACE_EXCEEDED",
                _ if msg.to_ascii_lowercase().contains("memory") => "MEMORY_PRESSURE_PAUSED",
                _ => "COMPUTE_DEGRADED_STORAGE_PROTECTED",
            };
            (
                StatusCode::SERVICE_UNAVAILABLE,
                code,
                "system.error.unavailable",
            )
        }
        ExchangeError::Db(_) | ExchangeError::Sqlite(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL_ERROR",
            "exchange.error.internal",
        ),
    };
    api_err(status, code, msg_id, err.to_string(), rid)
}

async fn archive_file_only(
    State(state): State<WebState>,
    Path((project_uid, file_uid)): Path<(String, String)>,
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
        .data_exchange
        .archive_only(&active.user_uid, &project_uid, &file_uid, now_ms())
        .await
    {
        Ok(res) => {
            let _ = svc
                .activity
                .record(RecordActivityInput {
                    project_uid: project_uid.clone(),
                    actor_uid: active.user_uid.clone(),
                    actor_kind: "human".to_owned(),
                    channel: "web".to_owned(),
                    action: "file.archive_only".to_owned(),
                    resource_type: "file".to_owned(),
                    resource_uid: file_uid.clone(),
                    resource_version: 1,
                    summary: format!("archive original file {file_uid}"),
                    batch_uid: None,
                    batch_success_count: 0,
                    batch_failed_count: 0,
                    batch_items: Vec::new(),
                })
                .await;
            with_private_headers((StatusCode::OK, Json(res)).into_response())
        }
        Err(e) => map_exchange_err(&e, rid),
    }
}

#[derive(Debug, Default, Deserialize)]
struct OpenWorkbookBody {
    version_uid: Option<String>,
    title: Option<String>,
    copy_access: Option<String>,
}

async fn open_file_as_workbook(
    State(state): State<WebState>,
    Path((project_uid, file_uid)): Path<(String, String)>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<OpenWorkbookBody>,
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
        .data_exchange
        .open_file_as_workbook(
            &active.user_uid,
            &project_uid,
            &file_uid,
            body.version_uid.as_deref(),
            body.title.as_deref(),
            body.copy_access.as_deref(),
            &svc.file_store,
            &svc.workbooks,
            now_ms(),
        )
        .await
    {
        Ok(res) => {
            let _ = svc
                .activity
                .record(RecordActivityInput {
                    project_uid: project_uid.clone(),
                    actor_uid: active.user_uid.clone(),
                    actor_kind: "human".to_owned(),
                    channel: "web".to_owned(),
                    action: "file.open_workbook".to_owned(),
                    resource_type: "workbook".to_owned(),
                    resource_uid: res.workbook.workbook_uid.clone(),
                    resource_version: res.workbook.current_version,
                    summary: format!(
                        "open workbook {} from file {}",
                        res.workbook.workbook_uid, file_uid
                    ),
                    batch_uid: None,
                    batch_success_count: 0,
                    batch_failed_count: 0,
                    batch_items: Vec::new(),
                })
                .await;
            with_private_headers((StatusCode::CREATED, Json(res)).into_response())
        }
        Err(e) => map_exchange_err(&e, rid),
    }
}

async fn get_file_exchange_policy(
    State(state): State<WebState>,
    Path((project_uid, file_uid)): Path<(String, String)>,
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
        .data_exchange
        .get_file_policy_and_derivations(&active.user_uid, &project_uid, &file_uid)
        .await
    {
        Ok((policy, derivations)) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({ "policy": policy, "derivations": derivations })),
            )
                .into_response(),
        ),
        Err(e) => map_exchange_err(&e, rid),
    }
}

async fn update_file_exchange_policy(
    State(state): State<WebState>,
    Path((project_uid, file_uid)): Path<(String, String)>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<UpdateFilePolicyInput>,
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
        .data_exchange
        .update_file_policy(&active.user_uid, &project_uid, &file_uid, body, now_ms())
        .await
    {
        Ok(policy) => with_private_headers((StatusCode::OK, Json(policy)).into_response()),
        Err(e) => map_exchange_err(&e, rid),
    }
}

#[derive(Debug, Deserialize)]
struct UpdateDerivationAccessBody {
    copy_access: String,
    is_sanitized: Option<bool>,
}

async fn update_derivation_access(
    State(state): State<WebState>,
    Path((project_uid, derivation_uid)): Path<(String, String)>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<UpdateDerivationAccessBody>,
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
        .data_exchange
        .update_derivation_access(
            &active.user_uid,
            &project_uid,
            &derivation_uid,
            &body.copy_access,
            body.is_sanitized,
            now_ms(),
        )
        .await
    {
        Ok(drv) => with_private_headers((StatusCode::OK, Json(drv)).into_response()),
        Err(e) => map_exchange_err(&e, rid),
    }
}

async fn list_import_sessions(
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
    match svc
        .data_exchange
        .list_import_sessions(&active.user_uid, &project_uid)
        .await
    {
        Ok(sessions) => with_private_headers(
            (StatusCode::OK, Json(json!({ "sessions": sessions }))).into_response(),
        ),
        Err(e) => map_exchange_err(&e, rid),
    }
}

async fn create_import_session(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<CreateImportSessionInput>,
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
        .data_exchange
        .create_import_session(&active.user_uid, &project_uid, body, now_ms())
        .await
    {
        Ok(sess) => with_private_headers((StatusCode::CREATED, Json(sess)).into_response()),
        Err(e) => map_exchange_err(&e, rid),
    }
}

async fn get_import_session(
    State(state): State<WebState>,
    Path((project_uid, session_uid)): Path<(String, String)>,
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
        .data_exchange
        .get_import_session(&active.user_uid, &project_uid, &session_uid)
        .await
    {
        Ok(sess) => with_private_headers((StatusCode::OK, Json(sess)).into_response()),
        Err(e) => map_exchange_err(&e, rid),
    }
}

async fn update_import_session_target(
    State(state): State<WebState>,
    Path((project_uid, session_uid)): Path<(String, String)>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<UpdateImportSessionTargetInput>,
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
        .data_exchange
        .update_import_session_target(&active.user_uid, &project_uid, &session_uid, body, now_ms())
        .await
    {
        Ok(sess) => with_private_headers((StatusCode::OK, Json(sess)).into_response()),
        Err(e) => map_exchange_err(&e, rid),
    }
}

async fn cancel_import_session(
    State(state): State<WebState>,
    Path((project_uid, session_uid)): Path<(String, String)>,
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
        .data_exchange
        .cancel_import_session(&active.user_uid, &project_uid, &session_uid, now_ms())
        .await
    {
        Ok(sess) => with_private_headers((StatusCode::OK, Json(sess)).into_response()),
        Err(e) => map_exchange_err(&e, rid),
    }
}

async fn inspect_import_session(
    State(state): State<WebState>,
    Path((project_uid, session_uid)): Path<(String, String)>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<InspectImportRequest>,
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
        .data_exchange
        .inspect_import_session(
            &active.user_uid,
            &project_uid,
            &session_uid,
            body,
            &svc.file_store,
        )
        .await
    {
        Ok(report) => with_private_headers((StatusCode::OK, Json(report)).into_response()),
        Err(e) => map_exchange_err(&e, rid),
    }
}

async fn save_import_mapping(
    State(state): State<WebState>,
    Path((project_uid, session_uid)): Path<(String, String)>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<ImportMappingConfig>,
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
        .data_exchange
        .save_import_mapping(
            &active.user_uid,
            &project_uid,
            &session_uid,
            body,
            &svc.file_store,
            now_ms(),
        )
        .await
    {
        Ok((session, inspection)) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({ "session": session, "inspection": inspection })),
            )
                .into_response(),
        ),
        Err(e) => map_exchange_err(&e, rid),
    }
}

async fn generate_import_plan(
    State(state): State<WebState>,
    Path((project_uid, session_uid)): Path<(String, String)>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<GenerateImportPlanRequest>,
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
        .data_exchange
        .generate_import_plan(
            &active.user_uid,
            &project_uid,
            &session_uid,
            body,
            &svc.file_store,
            now_ms(),
        )
        .await
    {
        Ok((session, plan)) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({ "session": session, "plan": plan })),
            )
                .into_response(),
        ),
        Err(e) => map_exchange_err(&e, rid),
    }
}

async fn publish_import_session(
    State(state): State<WebState>,
    Path((project_uid, session_uid)): Path<(String, String)>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<PublishImportRequest>,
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
        .data_exchange
        .publish_import_session_with_store(
            &active.user_uid,
            &project_uid,
            &session_uid,
            body,
            Some(&svc.file_store),
            now_ms(),
        )
        .await
    {
        Ok((session, report)) => {
            let _ = svc
                .activity
                .record(RecordActivityInput {
                    project_uid: project_uid.clone(),
                    actor_uid: active.user_uid.clone(),
                    actor_kind: "human".to_owned(),
                    channel: "web".to_owned(),
                    action: "table.import_publish".to_owned(),
                    resource_type: "import_session".to_owned(),
                    resource_uid: session_uid.clone(),
                    resource_version: 1,
                    summary: report.summary_text.clone(),
                    batch_uid: Some(report.batch_uid.clone()),
                    batch_success_count: (report.created_count + report.updated_count) as i64,
                    batch_failed_count: report.failed_count as i64,
                    batch_items: Vec::new(),
                })
                .await;
            with_private_headers(
                (
                    StatusCode::OK,
                    Json(json!({ "session": session, "report": report })),
                )
                    .into_response(),
            )
        }
        Err(e) => map_exchange_err(&e, rid),
    }
}

async fn download_import_errors_csv(
    State(state): State<WebState>,
    Path((project_uid, session_uid)): Path<(String, String)>,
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
        .data_exchange
        .get_import_errors_csv_with_store(
            &active.user_uid,
            &project_uid,
            &session_uid,
            Some(&svc.file_store),
        )
        .await
    {
        Ok((locale, csv)) => {
            let mut resp = (StatusCode::OK, csv).into_response();
            resp.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/csv; charset=utf-8"),
            );
            resp.headers_mut().insert(
                header::CONTENT_DISPOSITION,
                HeaderValue::from_static("attachment; filename=\"import-errors.csv\""),
            );
            if let Ok(hv) = HeaderValue::from_str(&locale) {
                resp.headers_mut().insert(header::CONTENT_LANGUAGE, hv);
            }
            with_private_headers(resp)
        }
        Err(e) => map_exchange_err(&e, rid),
    }
}

async fn retry_import_failed_rows(
    State(state): State<WebState>,
    Path((project_uid, session_uid)): Path<(String, String)>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<RetryImportRequest>,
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
        .data_exchange
        .retry_import_failed_rows(&active.user_uid, &project_uid, &session_uid, body, now_ms())
        .await
    {
        Ok((session, report)) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({ "session": session, "report": report })),
            )
                .into_response(),
        ),
        Err(e) => map_exchange_err(&e, rid),
    }
}

async fn rollback_import_session(
    State(state): State<WebState>,
    Path((project_uid, session_uid)): Path<(String, String)>,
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
        .data_exchange
        .rollback_import_session(&active.user_uid, &project_uid, &session_uid, now_ms())
        .await
    {
        Ok(res) => with_private_headers((StatusCode::OK, Json(res)).into_response()),
        Err(e) => map_exchange_err(&e, rid),
    }
}

async fn export_table_authorized(
    State(state): State<WebState>,
    Path((project_uid, table_uid)): Path<(String, String)>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<TableExportRequest>,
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
        .data_exchange
        .export_table_authorized(
            &active.user_uid,
            &project_uid,
            &table_uid,
            body,
            &svc.workbooks,
            now_ms(),
        )
        .await
    {
        Ok(res) => with_private_headers((StatusCode::OK, Json(res)).into_response()),
        Err(e) => map_exchange_err(&e, rid),
    }
}

async fn reevaluate_sensitive_derivations(
    State(state): State<WebState>,
    Path((project_uid, table_uid, field_uid)): Path<(String, String, String)>,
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
        .data_exchange
        .reevaluate_sensitive_derivations(
            &active.user_uid,
            &project_uid,
            &table_uid,
            &field_uid,
            now_ms(),
        )
        .await
    {
        Ok(res) => with_private_headers((StatusCode::OK, Json(res)).into_response()),
        Err(e) => map_exchange_err(&e, rid),
    }
}

async fn resume_derivation_sharing(
    State(state): State<WebState>,
    Path((project_uid, derivation_uid)): Path<(String, String)>,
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
        .data_exchange
        .resume_derivation_sharing(&active.user_uid, &project_uid, &derivation_uid, now_ms())
        .await
    {
        Ok(drv) => with_private_headers((StatusCode::OK, Json(drv)).into_response()),
        Err(e) => map_exchange_err(&e, rid),
    }
}

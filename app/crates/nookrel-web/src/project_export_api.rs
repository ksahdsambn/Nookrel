//! Verifiable/Re-importable Project Export Package & Unified Full-Resource Recycle Bin
//! HTTP API (T147, PRD 4.1#3 & 12.2#5).

use crate::auth_api::{api_err, now_ms, request_id, require_active_session, require_services};
use crate::{WebState, with_private_headers};
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{Extensions, HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use nookrel_adapters::observability::redact_secrets;
use nookrel_adapters::project_export::{
    ApprovedPermissionMapping, ProjectExportError, decode_base64,
};
use nookrel_adapters::recycle_bin::DEFAULT_RETENTION_DAYS;
use serde::Deserialize;
use serde_json::json;

pub fn project_export_routes() -> Router<WebState> {
    Router::new()
        .route(
            "/api/v1/projects/{project_uid}/exports",
            get(list_project_exports).post(create_project_export),
        )
        .route(
            "/api/v1/projects/{project_uid}/exports/{export_uid}/download",
            get(download_project_export),
        )
        .route(
            "/api/v1/projects/exports/verify",
            post(verify_export).layer(DefaultBodyLimit::max(32 * 1024 * 1024)),
        )
        .route(
            "/api/v1/projects/exports/import",
            post(import_export).layer(DefaultBodyLimit::max(32 * 1024 * 1024)),
        )
        .route("/api/v1/projects/imports", get(list_import_batches))
        .route(
            "/api/v1/projects/imports/{import_uid}/confirm-permissions",
            post(confirm_import_permissions),
        )
        .route("/api/v1/recycle-bin", get(list_recycle_bin))
        .route(
            "/api/v1/recycle-bin/{resource_type}/{resource_uid}/restore",
            post(restore_recycle_item),
        )
        .route(
            "/api/v1/recycle-bin/{resource_type}/{resource_uid}/purge",
            post(purge_recycle_item),
        )
}

fn map_export_err(err: ProjectExportError, rid: String) -> Response {
    match err {
        ProjectExportError::Forbidden(msg) => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            msg,
            rid,
        ),
        ProjectExportError::NotFound(msg) => api_err(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "ui.state.not_found",
            msg,
            rid,
        ),
        ProjectExportError::InvalidInput(msg) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "ui.state.error",
            msg,
            rid,
        ),
        ProjectExportError::ChecksumMismatch(msg) => api_err(
            StatusCode::UNPROCESSABLE_ENTITY,
            "EXPORT_CHECKSUM_MISMATCH",
            "settings.export.error.checksum_mismatch",
            msg,
            rid,
        ),
        ProjectExportError::RecycleBinExpired => api_err(
            StatusCode::GONE,
            "RECYCLE_BIN_EXPIRED",
            "settings.recycle.error.expired",
            "recycle bin item has exceeded the 30-day retention period",
            rid,
        ),
        ProjectExportError::Conflict(msg) => {
            api_err(StatusCode::CONFLICT, "CONFLICT", "ui.state.error", msg, rid)
        }
        ProjectExportError::Io(msg) | ProjectExportError::Db(msg) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL_ERROR",
            "system.error.internal",
            redact_secrets(&msg),
            rid,
        ),
    }
}

#[derive(Debug, Default, Deserialize)]
struct VerifyExportBody {
    #[serde(default)]
    export_uid: Option<String>,
    #[serde(default)]
    package_b64: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct ImportExportBody {
    #[serde(default)]
    export_uid: Option<String>,
    #[serde(default)]
    package_b64: Option<String>,
    #[serde(default)]
    target_project_name: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct ConfirmPermissionsBody {
    #[serde(default)]
    mappings: Vec<ApprovedPermissionMapping>,
}

#[derive(Debug, Default, Deserialize)]
struct RecycleBinQuery {
    #[serde(default)]
    project_uid: Option<String>,
    #[serde(default)]
    resource_type: Option<String>,
    #[serde(default)]
    now_ms: Option<i64>,
}

#[derive(Debug, Default, Deserialize)]
struct RestoreRecycleBody {
    #[serde(default)]
    now_ms: Option<i64>,
}

#[derive(Debug, Default, Deserialize)]
struct PurgeRecycleBody {
    #[serde(default)]
    confirm_text: String,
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

async fn resolve_package_bytes(
    svc: &crate::auth_api::AppServices,
    actor_uid: &str,
    export_uid: Option<&str>,
    package_b64: Option<String>,
) -> Result<Vec<u8>, ProjectExportError> {
    if let Some(b64) = package_b64.filter(|s| !s.trim().is_empty()) {
        return tokio::task::spawn_blocking(move || decode_base64(b64.trim()))
            .await
            .map_err(|e| {
                ProjectExportError::Io(format!("base64 decode worker join failed: {e}"))
            })?;
    }
    if let Some(euid) = export_uid.map(str::trim).filter(|s| !s.is_empty()) {
        let (_meta, bytes) = svc
            .project_export
            .load_export_package_bytes(actor_uid, None, euid)
            .await?;
        return Ok(bytes);
    }
    Err(ProjectExportError::InvalidInput(
        "either export_uid or package_b64 is required".to_owned(),
    ))
}

fn resolve_test_gated_now_ms(
    state: &WebState,
    client_now_ms: Option<i64>,
    rid: &str,
) -> Result<i64, Response> {
    if let Some(ts) = client_now_ms {
        if !state.allow_test_fault_injection {
            return Err(api_err(
                StatusCode::FORBIDDEN,
                "TEST_HOOK_DISABLED",
                "auth.error.forbidden",
                "client-supplied now_ms clock override is disabled in production",
                rid.to_owned(),
            ));
        }
        return Ok(ts);
    }
    Ok(now_ms())
}

async fn create_project_export(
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
    let (active, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(a) => a,
            Err(r) => return r,
        };
    match svc
        .project_export
        .export_project(&active.user_uid, &project_uid, &rid, now_ms())
        .await
    {
        Ok(meta) => with_private_headers((StatusCode::CREATED, Json(meta)).into_response()),
        Err(e) => map_export_err(e, rid),
    }
}

async fn list_project_exports(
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
        .project_export
        .list_project_exports(&active.user_uid, &project_uid)
        .await
    {
        Ok(exports) => with_private_headers(
            (StatusCode::OK, Json(json!({ "exports": exports }))).into_response(),
        ),
        Err(e) => map_export_err(e, rid),
    }
}

async fn download_project_export(
    State(state): State<WebState>,
    Path((project_uid, export_uid)): Path<(String, String)>,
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
        .project_export
        .load_export_package_bytes(&active.user_uid, Some(&project_uid), &export_uid)
        .await
    {
        Ok((meta, bytes)) => {
            let mut resp = (StatusCode::OK, bytes).into_response();
            let h = resp.headers_mut();
            h.insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/zstd"),
            );
            h.insert(
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            );
            if let Ok(val) = HeaderValue::from_str(&meta.package_sha256) {
                h.insert("x-export-sha256", val);
            }
            if let Ok(cd) = HeaderValue::from_str(&format!(
                "attachment; filename=\"{}.nkproj.zst\"",
                meta.export_uid
            )) {
                h.insert(header::CONTENT_DISPOSITION, cd);
            }
            with_private_headers(resp)
        }
        Err(e) => map_export_err(e, rid),
    }
}

async fn verify_export(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<VerifyExportBody>,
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
    let bytes = match resolve_package_bytes(
        &svc,
        &active.user_uid,
        body.export_uid.as_deref(),
        body.package_b64,
    )
    .await
    {
        Ok(b) => b,
        Err(e) => return map_export_err(e, rid),
    };
    let svc_pe = svc.project_export.clone();
    let verify_res = tokio::task::spawn_blocking(move || svc_pe.verify_package_bytes(&bytes)).await;
    match verify_res {
        Ok(Ok(report)) if report.ok => {
            with_private_headers((StatusCode::OK, Json(report)).into_response())
        }
        Ok(Ok(report)) => map_export_err(
            ProjectExportError::ChecksumMismatch(report.checksum_mismatches.join("; ")),
            rid,
        ),
        Ok(Err(e)) => map_export_err(e, rid),
        Err(e) => map_export_err(
            ProjectExportError::Io(format!("verify package worker join failed: {e}")),
            rid,
        ),
    }
}

async fn import_export(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<ImportExportBody>,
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
    let bytes = match resolve_package_bytes(
        &svc,
        &active.user_uid,
        body.export_uid.as_deref(),
        body.package_b64,
    )
    .await
    {
        Ok(b) => b,
        Err(e) => return map_export_err(e, rid),
    };
    match svc
        .project_export
        .import_project_package(
            &active.user_uid,
            &bytes,
            body.target_project_name.as_deref(),
            &rid,
            now_ms(),
        )
        .await
    {
        Ok(batch) => with_private_headers((StatusCode::CREATED, Json(batch)).into_response()),
        Err(e) => map_export_err(e, rid),
    }
}

async fn list_import_batches(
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
    match svc
        .project_export
        .list_import_batches(&active.user_uid)
        .await
    {
        Ok(imports) => with_private_headers(
            (StatusCode::OK, Json(json!({ "imports": imports }))).into_response(),
        ),
        Err(e) => map_export_err(e, rid),
    }
}

async fn confirm_import_permissions(
    State(state): State<WebState>,
    Path(import_uid): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<ConfirmPermissionsBody>,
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
        .project_export
        .confirm_import_permissions(&active.user_uid, &import_uid, body.mappings, &rid, now_ms())
        .await
    {
        Ok(batch) => with_private_headers((StatusCode::OK, Json(batch)).into_response()),
        Err(e) => map_export_err(e, rid),
    }
}

async fn list_recycle_bin(
    State(state): State<WebState>,
    Query(q): Query<RecycleBinQuery>,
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
    let ts = match resolve_test_gated_now_ms(&state, q.now_ms, &rid) {
        Ok(v) => v,
        Err(r) => return r,
    };
    match svc
        .project_export
        .list_recycle_bin(
            &active.user_uid,
            q.project_uid.as_deref(),
            q.resource_type.as_deref(),
            ts,
        )
        .await
    {
        Ok(items) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({
                    "items": items,
                    "default_retention_days": DEFAULT_RETENTION_DAYS,
                })),
            )
                .into_response(),
        ),
        Err(e) => map_export_err(e, rid),
    }
}

async fn restore_recycle_item(
    State(state): State<WebState>,
    Path((resource_type, resource_uid)): Path<(String, String)>,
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
    let body: RestoreRecycleBody = match parse_optional_json(&body_bytes, &rid) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let ts = match resolve_test_gated_now_ms(&state, body.now_ms, &rid) {
        Ok(v) => v,
        Err(r) => return r,
    };
    match svc
        .project_export
        .restore_recycle_item(&active.user_uid, &resource_type, &resource_uid, &rid, ts)
        .await
    {
        Ok(res) => with_private_headers((StatusCode::OK, Json(res)).into_response()),
        Err(e) => map_export_err(e, rid),
    }
}

async fn purge_recycle_item(
    State(state): State<WebState>,
    Path((resource_type, resource_uid)): Path<(String, String)>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<PurgeRecycleBody>,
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
        .project_export
        .purge_recycle_item(
            &active.user_uid,
            &resource_type,
            &resource_uid,
            &body.confirm_text,
            &rid,
            now_ms(),
        )
        .await
    {
        Ok(res) => with_private_headers((StatusCode::OK, Json(res)).into_response()),
        Err(e) => map_export_err(e, rid),
    }
}

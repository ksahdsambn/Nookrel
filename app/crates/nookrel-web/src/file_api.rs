//! Axum HTTP API routes for chunked uploads, resume, cancel, single-publish
//! idempotency, expired cleanup, and per-request authorized Range downloads (T051+).

use crate::auth_api::{api_err, now_ms, request_id, require_active_session, require_services};
use crate::{WebState, with_private_headers};
use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{Extensions, HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use nookrel_adapters::activity::RecordActivityInput;
use nookrel_adapters::file_center::FileCenterError;
use nookrel_adapters::file_preview::build_safe_preview;
use nookrel_adapters::file_security::ISOLATED_PREVIEW_CSP;
use nookrel_adapters::file_store::FileStoreError;
use nookrel_adapters::file_uploads::{MAX_CHUNK_BYTES, UploadError};
use serde::Deserialize;
use std::io::SeekFrom;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_stream::wrappers::ReceiverStream;

/// Build an RFC 6266 / RFC 5987 compliant ASCII `Content-Disposition: attachment` header
/// so Chinese / Unicode / special-character filenames never fail `HeaderValue::from_str`
/// while browsers still receive the exact UTF-8 filename via `filename*=UTF-8''...`.
fn build_content_disposition_attachment(name: &str) -> String {
    let ascii_fallback: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_graphic() && !matches!(c, '"' | '\\' | ';' | '/' | '\r' | '\n') {
                c
            } else if c == ' ' {
                ' '
            } else {
                '_'
            }
        })
        .take(120)
        .collect();
    let trimmed = ascii_fallback.trim();
    let stem = trimmed.rsplit_once('.').map(|(s, _)| s).unwrap_or(trimmed);
    let fallback = if trimmed.is_empty()
        || stem.is_empty()
        || stem.chars().all(|c| matches!(c, '_' | '.' | ' '))
    {
        match name.rsplit_once('.') {
            Some((_, ext))
                if !ext.is_empty()
                    && ext.len() <= 16
                    && ext.chars().all(|c| c.is_ascii_alphanumeric()) =>
            {
                format!("download.{ext}")
            }
            _ => "download".to_owned(),
        }
    } else {
        trimmed.to_owned()
    };

    let mut encoded = String::with_capacity(name.len() * 3);
    for &b in name.as_bytes() {
        if b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'!' | b'#' | b'$' | b'&' | b'+' | b'-' | b'.' | b'^' | b'_' | b'`' | b'|' | b'~'
            )
        {
            encoded.push(b as char);
        } else {
            use std::fmt::Write;
            let _ = write!(&mut encoded, "%{b:02X}");
        }
    }
    format!("attachment; filename=\"{fallback}\"; filename*=UTF-8''{encoded}")
}

fn map_upload_err(e: &UploadError, rid: String) -> Response {
    match e {
        UploadError::NotFound => api_err(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "ui.state.not_found",
            "resource not found",
            rid,
        ),
        UploadError::Forbidden => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            "forbidden",
            rid,
        ),
        UploadError::Expired => api_err(
            StatusCode::GONE,
            "UPLOAD_EXPIRED",
            "system.error.internal",
            "upload session expired",
            rid,
        ),
        UploadError::Closed => api_err(
            StatusCode::CONFLICT,
            "UPLOAD_CLOSED",
            "system.error.internal",
            "upload session closed",
            rid,
        ),
        UploadError::ChunkConflict => api_err(
            StatusCode::CONFLICT,
            "CHUNK_CONFLICT",
            "system.error.internal",
            "chunk already uploaded with different bytes",
            rid,
        ),
        UploadError::SizeLimitExceeded(m) => api_err(
            StatusCode::PAYLOAD_TOO_LARGE,
            "SIZE_LIMIT_EXCEEDED",
            "system.error.internal",
            m.clone(),
            rid,
        ),
        UploadError::Incomplete(m) | UploadError::InvalidInput(m) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_UPLOAD",
            "system.error.internal",
            m.clone(),
            rid,
        ),
        UploadError::ChecksumMismatch => api_err(
            StatusCode::UNPROCESSABLE_ENTITY,
            "CHECKSUM_MISMATCH",
            "system.error.internal",
            "checksum mismatch",
            rid,
        ),
        UploadError::Io(m)
            if m.starts_with("CONCURRENCY_LIMIT:") || m.starts_with("QUEUE_FULL:") =>
        {
            let code = if m.starts_with("QUEUE_FULL:") {
                "QUEUE_FULL"
            } else {
                "CONCURRENCY_LIMIT"
            };
            api_err(
                StatusCode::TOO_MANY_REQUESTS,
                code,
                "system.error.throttled",
                m.clone(),
                rid,
            )
        }
        UploadError::Io(m)
            if m.starts_with("MEMORY_PRESSURE_PAUSED:")
                || m.starts_with("COMPUTE_DEGRADED_STORAGE_PROTECTED:")
                || m.starts_with("STORAGE_INSUFFICIENT_HEADROOM:")
                || m.starts_with("STORAGE_SAFE_READ_ONLY:")
                || m.starts_with("TEMP_SPACE_EXCEEDED:") =>
        {
            let code: &'static str = match m.split(':').next() {
                Some("MEMORY_PRESSURE_PAUSED") => "MEMORY_PRESSURE_PAUSED",
                Some("COMPUTE_DEGRADED_STORAGE_PROTECTED") => "COMPUTE_DEGRADED_STORAGE_PROTECTED",
                Some("STORAGE_INSUFFICIENT_HEADROOM") => "STORAGE_INSUFFICIENT_HEADROOM",
                Some("STORAGE_SAFE_READ_ONLY") => "STORAGE_SAFE_READ_ONLY",
                Some("TEMP_SPACE_EXCEEDED") => "TEMP_SPACE_EXCEEDED",
                _ => "MEMORY_PRESSURE_PAUSED",
            };
            api_err(
                StatusCode::SERVICE_UNAVAILABLE,
                code,
                "system.error.unavailable",
                m.clone(),
                rid,
            )
        }
        UploadError::Io(m) | UploadError::Db(m) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL_ERROR",
            "system.error.internal",
            m.clone(),
            rid,
        ),
    }
}

#[derive(Debug, Deserialize)]
struct CreateUploadBody {
    file_name: String,
    #[serde(default)]
    declared_mime: String,
    folder_uid: Option<String>,
    total_size_bytes: i64,
    #[serde(default = "default_chunk_size")]
    chunk_size_bytes: i64,
    expected_blake3: Option<String>,
    idempotency_key: Option<String>,
    ttl_ms: Option<i64>,
}

fn default_chunk_size() -> i64 {
    1024 * 1024
}

async fn create_upload_session(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<CreateUploadBody>,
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
        .file_uploads
        .create_session(
            &active.user_uid,
            &project_uid,
            body.folder_uid.as_deref(),
            &body.file_name,
            &body.declared_mime,
            body.total_size_bytes,
            body.chunk_size_bytes,
            body.expected_blake3.as_deref(),
            body.idempotency_key.as_deref(),
            body.ttl_ms,
            now_ms(),
        )
        .await
    {
        Ok(info) => with_private_headers((StatusCode::CREATED, Json(info)).into_response()),
        Err(e) => map_upload_err(&e, rid),
    }
}

async fn get_upload_session(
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
        .file_uploads
        .get_session_status(&active.user_uid, &project_uid, &session_uid, now_ms())
        .await
    {
        Ok(info) => with_private_headers((StatusCode::OK, Json(info)).into_response()),
        Err(e) => map_upload_err(&e, rid),
    }
}

async fn upload_chunk(
    State(state): State<WebState>,
    Path((project_uid, session_uid, chunk_index)): Path<(String, String, i64)>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    body: axum::body::Bytes,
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
        .file_uploads
        .put_chunk(
            &active.user_uid,
            &project_uid,
            &session_uid,
            chunk_index,
            &body,
            now_ms(),
        )
        .await
    {
        Ok(info) => with_private_headers((StatusCode::OK, Json(info)).into_response()),
        Err(e) => map_upload_err(&e, rid),
    }
}

async fn complete_upload(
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
        .file_uploads
        .complete_session(&active.user_uid, &project_uid, &session_uid, now_ms())
        .await
    {
        Ok(stored) => {
            let _ = svc
                .activity
                .record(RecordActivityInput {
                    project_uid: project_uid.clone(),
                    actor_uid: active.user_uid.clone(),
                    actor_kind: "human".to_owned(),
                    channel: "web".to_owned(),
                    action: "file.upload".to_owned(),
                    resource_type: "file".to_owned(),
                    resource_uid: stored.file_uid.clone(),
                    resource_version: stored.version_no,
                    summary: format!("{} (v{})", stored.name, stored.version_no),
                    batch_uid: None,
                    batch_success_count: 0,
                    batch_failed_count: 0,
                    batch_items: Vec::new(),
                })
                .await;
            with_private_headers((StatusCode::OK, Json(stored)).into_response())
        }
        Err(e) => map_upload_err(&e, rid),
    }
}

async fn cancel_upload(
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
        .file_uploads
        .cancel_session(&active.user_uid, &project_uid, &session_uid, now_ms())
        .await
    {
        Ok(()) => with_private_headers(
            (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response(),
        ),
        Err(e) => map_upload_err(&e, rid),
    }
}

async fn cleanup_expired_uploads(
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
    let (active, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(a) => a,
            Err(r) => return r,
        };
    let is_root = svc
        .sessions
        .get_user_profile_summary(active.user_id)
        .await
        .ok()
        .flatten()
        .is_some_and(|p| p.team_role == "root_admin");
    if !is_root {
        return map_upload_err(&UploadError::Forbidden, rid);
    }
    match svc.file_uploads.cleanup_expired_sessions(now_ms()).await {
        Ok(cleaned) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "cleaned": cleaned })),
            )
                .into_response(),
        ),
        Err(e) => map_upload_err(&e, rid),
    }
}

#[derive(Debug, Default, Deserialize)]
struct DownloadQuery {
    version_uid: Option<String>,
}

fn parse_byte_range(header_val: &str, total: u64) -> Option<(u64, u64)> {
    let s = header_val.trim().strip_prefix("bytes=")?;
    if s.contains(',') || total == 0 {
        return None;
    }
    let (start_s, end_s) = s.split_once('-')?;
    if start_s.is_empty() {
        let suffix: u64 = end_s.parse().ok()?;
        if suffix == 0 {
            return None;
        }
        let start = total.saturating_sub(suffix);
        Some((start, total - 1))
    } else {
        let start: u64 = start_s.parse().ok()?;
        let end: u64 = if end_s.is_empty() {
            total - 1
        } else {
            end_s.parse::<u64>().ok()?.min(total - 1)
        };
        if start > end || start >= total {
            return None;
        }
        Some((start, end))
    }
}

async fn download_file(
    State(state): State<WebState>,
    Path((project_uid, file_uid)): Path<(String, String)>,
    Query(q): Query<DownloadQuery>,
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

    // Per-request live logical-resource authorization
    let (meta, abs_path) = match svc
        .file_store
        .resolve_authorized_blob(
            &active.user_uid,
            &project_uid,
            &file_uid,
            q.version_uid.as_deref(),
        )
        .await
    {
        Ok(v) => v,
        Err(FileStoreError::NotFound) => return map_upload_err(&UploadError::NotFound, rid),
        Err(FileStoreError::Forbidden) => return map_upload_err(&UploadError::Forbidden, rid),
        Err(e) => return map_upload_err(&UploadError::Io(e.to_string()), rid),
    };
    if svc
        .data_exchange
        .check_file_surface_access(&active.user_uid, &project_uid, &file_uid, "original")
        .await
        .is_err()
    {
        return map_upload_err(&UploadError::Forbidden, rid);
    }

    let total = meta.size_bytes.max(0) as u64;
    let range_hdr = headers.get(header::RANGE).and_then(|v| v.to_str().ok());

    let (status, start, content_len, content_range) = if let Some(rh) = range_hdr {
        match parse_byte_range(rh, total) {
            Some((start, end)) => (
                StatusCode::PARTIAL_CONTENT,
                start,
                end - start + 1,
                Some(format!("bytes {start}-{end}/{total}")),
            ),
            None => {
                let mut resp = StatusCode::RANGE_NOT_SATISFIABLE.into_response();
                if let Ok(hv) = HeaderValue::from_str(&format!("bytes */{total}")) {
                    resp.headers_mut().insert(header::CONTENT_RANGE, hv);
                }
                return with_private_headers(resp);
            }
        }
    } else {
        (StatusCode::OK, 0, total, None)
    };

    let mut file = match tokio::fs::File::open(&abs_path).await {
        Ok(f) => f,
        Err(e) => return map_upload_err(&UploadError::Io(e.to_string()), rid),
    };
    if start > 0
        && let Err(e) = file.seek(SeekFrom::Start(start)).await
    {
        return map_upload_err(&UploadError::Io(format!("range seek failed: {e}")), rid);
    }

    // Stream file in bounded 64 KiB chunks with backpressure (max ~256 KiB in flight; zero full-file RAM buffer)
    let body = if content_len == 0 {
        Body::empty()
    } else {
        let (tx, rx) = tokio::sync::mpsc::channel::<Result<axum::body::Bytes, std::io::Error>>(4);
        tokio::spawn(async move {
            let mut remaining = content_len;
            let mut buf = vec![0u8; 64 * 1024];
            while remaining > 0 {
                let want = (remaining as usize).min(buf.len());
                match file.read(&mut buf[..want]).await {
                    Ok(0) => break,
                    Ok(n) => {
                        remaining -= n as u64;
                        if tx
                            .send(Ok(axum::body::Bytes::copy_from_slice(&buf[..n])))
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                    Err(e) => {
                        let _ = tx.send(Err(e)).await;
                        break;
                    }
                }
            }
        });
        Body::from_stream(ReceiverStream::new(rx))
    };

    let mut resp = Response::new(body);
    *resp.status_mut() = status;
    let headers = resp.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    if let Ok(hv) = HeaderValue::from_str(&content_len.to_string()) {
        headers.insert(header::CONTENT_LENGTH, hv);
    }
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    let disposition = build_content_disposition_attachment(&meta.name);
    let cd_hv = HeaderValue::from_str(&disposition)
        .unwrap_or_else(|_| HeaderValue::from_static("attachment; filename=\"download\""));
    headers.insert(header::CONTENT_DISPOSITION, cd_hv);
    if let Some(cr) = content_range
        && let Ok(hv) = HeaderValue::from_str(&cr)
    {
        headers.insert(header::CONTENT_RANGE, hv);
    }
    with_private_headers(resp)
}

fn map_center_err(e: &FileCenterError, rid: String) -> Response {
    match e {
        FileCenterError::NotFound => api_err(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "ui.state.not_found",
            "resource not found",
            rid,
        ),
        FileCenterError::Forbidden => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            "forbidden",
            rid,
        ),
        FileCenterError::InvalidInput(m) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "system.error.internal",
            m.clone(),
            rid,
        ),
        FileCenterError::Db(m) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL_ERROR",
            "system.error.internal",
            m.clone(),
            rid,
        ),
    }
}

#[derive(Debug, Default, Deserialize)]
struct ListFilesQuery {
    folder_uid: Option<String>,
}

async fn list_files(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
    Query(q): Query<ListFilesQuery>,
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
        .file_center
        .list_entries(&active.user_uid, &project_uid, q.folder_uid.as_deref())
        .await
    {
        Ok((folders, files)) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "folders": folders, "files": files })),
            )
                .into_response(),
        ),
        Err(e) => map_center_err(&e, rid),
    }
}

#[derive(Debug, Deserialize)]
struct CreateFolderBody {
    name: String,
    parent_folder_uid: Option<String>,
}

async fn create_folder(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<CreateFolderBody>,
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
        .file_center
        .create_folder(
            &active.user_uid,
            &project_uid,
            body.parent_folder_uid.as_deref(),
            &body.name,
            now_ms(),
        )
        .await
    {
        Ok(f) => with_private_headers((StatusCode::CREATED, Json(f)).into_response()),
        Err(e) => map_center_err(&e, rid),
    }
}

#[derive(Debug, Deserialize)]
struct MoveFileBody {
    target_folder_uid: Option<String>,
}

async fn move_file(
    State(state): State<WebState>,
    Path((project_uid, file_uid)): Path<(String, String)>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<MoveFileBody>,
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
        .file_center
        .move_file(
            &active.user_uid,
            &project_uid,
            &file_uid,
            body.target_folder_uid.as_deref(),
            now_ms(),
        )
        .await
    {
        Ok(()) => {
            let _ = svc
                .activity
                .record(RecordActivityInput {
                    project_uid: project_uid.clone(),
                    actor_uid: active.user_uid.clone(),
                    actor_kind: "human".to_owned(),
                    channel: "web".to_owned(),
                    action: "file.move".to_owned(),
                    resource_type: "file".to_owned(),
                    resource_uid: file_uid.clone(),
                    resource_version: 1,
                    summary: format!("move file {file_uid}"),
                    batch_uid: None,
                    batch_success_count: 0,
                    batch_failed_count: 0,
                    batch_items: Vec::new(),
                })
                .await;
            with_private_headers(
                (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response(),
            )
        }
        Err(e) => map_center_err(&e, rid),
    }
}

async fn list_file_versions(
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
        .file_center
        .list_versions(&active.user_uid, &project_uid, &file_uid)
        .await
    {
        Ok(versions) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "versions": versions })),
            )
                .into_response(),
        ),
        Err(e) => map_center_err(&e, rid),
    }
}

#[derive(Debug, Deserialize)]
struct AttachRefBody {
    target_type: String,
    target_uid: String,
    file_version_uid: Option<String>,
}

async fn attach_file_reference(
    State(state): State<WebState>,
    Path((project_uid, file_uid)): Path<(String, String)>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<AttachRefBody>,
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
        .file_center
        .attach_reference(
            &active.user_uid,
            &project_uid,
            &file_uid,
            body.file_version_uid.as_deref(),
            &body.target_type,
            &body.target_uid,
            now_ms(),
        )
        .await
    {
        Ok(item) => with_private_headers((StatusCode::CREATED, Json(item)).into_response()),
        Err(e) => map_center_err(&e, rid),
    }
}

#[derive(Debug, Deserialize)]
struct AttachmentsQuery {
    target_type: String,
    target_uid: String,
}

async fn list_target_attachments(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
    Query(q): Query<AttachmentsQuery>,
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
        .file_center
        .list_target_attachments(
            &active.user_uid,
            &project_uid,
            &q.target_type,
            &q.target_uid,
        )
        .await
    {
        Ok(items) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "attachments": items })),
            )
                .into_response(),
        ),
        Err(e) => map_center_err(&e, rid),
    }
}

async fn file_delete_impact(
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
        .file_center
        .delete_impact_preview(&active.user_uid, &project_uid, &file_uid)
        .await
    {
        Ok(impact) => with_private_headers((StatusCode::OK, Json(impact)).into_response()),
        Err(e) => map_center_err(&e, rid),
    }
}

async fn delete_file(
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
        .file_center
        .soft_delete_file(&active.user_uid, &project_uid, &file_uid, now_ms())
        .await
    {
        Ok(()) => {
            let _ = svc
                .activity
                .record(RecordActivityInput {
                    project_uid: project_uid.clone(),
                    actor_uid: active.user_uid.clone(),
                    actor_kind: "human".to_owned(),
                    channel: "web".to_owned(),
                    action: "file.delete".to_owned(),
                    resource_type: "file".to_owned(),
                    resource_uid: file_uid.clone(),
                    resource_version: 1,
                    summary: format!("delete file {file_uid}"),
                    batch_uid: None,
                    batch_success_count: 0,
                    batch_failed_count: 0,
                    batch_items: Vec::new(),
                })
                .await;
            with_private_headers(
                (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response(),
            )
        }
        Err(e) => map_center_err(&e, rid),
    }
}

#[derive(Debug, Default, Deserialize)]
struct PreviewQuery {
    version_uid: Option<String>,
    page: Option<usize>,
}

async fn preview_file(
    State(state): State<WebState>,
    Path((project_uid, file_uid)): Path<(String, String)>,
    Query(q): Query<PreviewQuery>,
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
    let (meta, abs_path) = match svc
        .file_store
        .resolve_authorized_blob(
            &active.user_uid,
            &project_uid,
            &file_uid,
            q.version_uid.as_deref(),
        )
        .await
    {
        Ok(v) => v,
        Err(FileStoreError::NotFound) => return map_upload_err(&UploadError::NotFound, rid),
        Err(FileStoreError::Forbidden) => return map_upload_err(&UploadError::Forbidden, rid),
        Err(e) => return map_upload_err(&UploadError::Io(e.to_string()), rid),
    };
    if svc
        .data_exchange
        .check_file_surface_access(&active.user_uid, &project_uid, &file_uid, "preview")
        .await
        .is_err()
    {
        return map_upload_err(&UploadError::Forbidden, rid);
    }
    const MAX_PREVIEW_READ_BYTES: u64 = 16 * 1024 * 1024;
    let bytes = match tokio::task::spawn_blocking(move || -> std::io::Result<Vec<u8>> {
        use std::io::Read;
        let f = std::fs::File::open(&abs_path)?;
        let cap = (meta.size_bytes.max(0) as u64).min(MAX_PREVIEW_READ_BYTES);
        let mut buf = Vec::with_capacity(cap.min(256 * 1024) as usize);
        f.take(cap).read_to_end(&mut buf)?;
        Ok(buf)
    })
    .await
    {
        Ok(Ok(b)) => b,
        Ok(Err(e)) => return map_upload_err(&UploadError::Io(e.to_string()), rid),
        Err(e) => return map_upload_err(&UploadError::Io(e.to_string()), rid),
    };
    let payload = build_safe_preview(&meta, &bytes, q.page.unwrap_or(1));
    let mut resp = (StatusCode::OK, Json(payload)).into_response();
    resp.headers_mut().insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(ISOLATED_PREVIEW_CSP),
    );
    resp.headers_mut().insert(
        header::HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    with_private_headers(resp)
}

async fn thumbnail_file(
    State(state): State<WebState>,
    Path((project_uid, file_uid)): Path<(String, String)>,
    Query(q): Query<DownloadQuery>,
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
    let (meta, bytes) = match svc
        .file_store
        .read_authorized_bytes(
            &active.user_uid,
            &project_uid,
            &file_uid,
            q.version_uid.as_deref(),
        )
        .await
    {
        Ok(v) => v,
        Err(FileStoreError::NotFound) => return map_upload_err(&UploadError::NotFound, rid),
        Err(FileStoreError::Forbidden) => return map_upload_err(&UploadError::Forbidden, rid),
        Err(e) => return map_upload_err(&UploadError::Io(e.to_string()), rid),
    };
    if svc
        .data_exchange
        .check_file_surface_access(&active.user_uid, &project_uid, &file_uid, "preview")
        .await
        .is_err()
    {
        return map_upload_err(&UploadError::Forbidden, rid);
    }
    if meta.parse_status != "ok" || !meta.detected_mime.starts_with("image/") {
        return with_private_headers(StatusCode::NOT_FOUND.into_response());
    }
    let preview = build_safe_preview(&meta, &bytes, 1);
    let mut resp = Response::new(Body::from(bytes));
    *resp.status_mut() = StatusCode::OK;
    let headers = resp.headers_mut();
    let ct_hv = HeaderValue::from_str(&meta.detected_mime)
        .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"));
    headers.insert(header::CONTENT_TYPE, ct_hv);
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(ISOLATED_PREVIEW_CSP),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    if let Ok(hv) = HeaderValue::from_str(&preview.rotation_degrees.to_string()) {
        headers.insert("x-rotation-degrees", hv);
    }
    if let Some(ori) = preview.exif_orientation
        && let Ok(hv) = HeaderValue::from_str(&ori.to_string())
    {
        headers.insert("x-exif-orientation", hv);
    }
    with_private_headers(resp)
}

pub fn file_routes() -> Router<WebState> {
    Router::new()
        .route("/api/v1/projects/{project_uid}/files", get(list_files))
        .route(
            "/api/v1/projects/{project_uid}/files/{file_uid}/preview",
            get(preview_file),
        )
        .route(
            "/api/v1/projects/{project_uid}/files/{file_uid}/thumbnail",
            get(thumbnail_file),
        )
        .route(
            "/api/v1/projects/{project_uid}/folders",
            post(create_folder),
        )
        .route(
            "/api/v1/projects/{project_uid}/files/{file_uid}/move",
            post(move_file),
        )
        .route(
            "/api/v1/projects/{project_uid}/files/{file_uid}/versions",
            get(list_file_versions),
        )
        .route(
            "/api/v1/projects/{project_uid}/files/{file_uid}/references",
            post(attach_file_reference),
        )
        .route(
            "/api/v1/projects/{project_uid}/attachments",
            get(list_target_attachments),
        )
        .route(
            "/api/v1/projects/{project_uid}/files/{file_uid}/delete-impact",
            get(file_delete_impact),
        )
        .route(
            "/api/v1/projects/{project_uid}/files/{file_uid}/delete",
            post(delete_file),
        )
        .route(
            "/api/v1/projects/{project_uid}/uploads",
            post(create_upload_session),
        )
        .route(
            "/api/v1/projects/{project_uid}/uploads/{session_uid}",
            get(get_upload_session),
        )
        .route(
            "/api/v1/projects/{project_uid}/uploads/{session_uid}/chunks/{chunk_index}",
            put(upload_chunk).layer(DefaultBodyLimit::max(MAX_CHUNK_BYTES as usize)),
        )
        .route(
            "/api/v1/projects/{project_uid}/uploads/{session_uid}/complete",
            post(complete_upload),
        )
        .route(
            "/api/v1/projects/{project_uid}/uploads/{session_uid}/cancel",
            post(cancel_upload),
        )
        .route(
            "/api/v1/uploads/cleanup-expired",
            post(cleanup_expired_uploads),
        )
        .route(
            "/api/v1/projects/{project_uid}/files/{file_uid}/download",
            get(download_file),
        )
}

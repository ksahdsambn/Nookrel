//! Axum HTTP API routes for documents: block storage, stable block IDs, whole-document
//! edit leases & admin takeover, incremental save, versions, diffs, and restore (T054+).

use crate::auth_api::{api_err, now_ms, request_id, require_active_session, require_services};
use crate::{WebState, with_private_headers};
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{Extensions, HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use base64::Engine;
use nookrel_adapters::activity::RecordActivityInput;
use nookrel_adapters::doc_exchange::{export_docx, export_markdown, parse_docx, parse_markdown};
use nookrel_adapters::doc_pdf::paginate_document;
use nookrel_adapters::doc_table_refs::{
    CreateDocTableRefInput, DocRefMode, DocRefTargetKind, DocRefViewer, ExportPreflightResult,
    append_table_refs_to_doc,
};
use nookrel_adapters::documents::{DEFAULT_DOC_LEASE_TTL_MS, DocBlockInput, DocError};
use nookrel_adapters::file_store::FailPoint;
use nookrel_adapters::scope_guard::{Channel, OperationMode};
use nookrel_adapters::session::ActiveSession;
use serde::Deserialize;
use std::collections::HashMap;

fn map_doc_err(e: &DocError, rid: String) -> Response {
    match e {
        DocError::NotFound => api_err(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "ui.state.not_found",
            "document not found",
            rid,
        ),
        DocError::Forbidden => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            "forbidden",
            rid,
        ),
        DocError::InvalidInput(m) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "system.error.internal",
            m.clone(),
            rid,
        ),
        DocError::TakeoverReasonRequired => api_err(
            StatusCode::BAD_REQUEST,
            "TAKEOVER_REASON_REQUIRED",
            "docs.lease.takeover_reason_required",
            "admin takeover requires a non-empty reason",
            rid,
        ),
        DocError::AlreadyLocked {
            holder_uid,
            expires_at_ms,
        } => {
            let body = serde_json::json!({
                "ok": false,
                "code": "ALREADY_LOCKED",
                "message_id": "docs.lease.locked",
                "detail": format!("locked by {holder_uid}"),
                "holder_uid": holder_uid,
                "expires_at_ms": expires_at_ms,
                "request_id": rid,
            });
            with_private_headers((StatusCode::LOCKED, Json(body)).into_response())
        }
        DocError::LeaseInvalidOrExpired => api_err(
            StatusCode::LOCKED,
            "LEASE_INVALID_OR_EXPIRED",
            "docs.lease.expired",
            "edit lease invalid, expired, or taken over",
            rid,
        ),
        DocError::VersionConflict { expected, current } => {
            let body = serde_json::json!({
                "ok": false,
                "code": "VERSION_CONFLICT",
                "message_id": "docs.save.conflict",
                "detail": format!("expected v{expected}, current v{current}"),
                "expected_version": expected,
                "current_version": current,
                "request_id": rid,
            });
            with_private_headers((StatusCode::CONFLICT, Json(body)).into_response())
        }
        DocError::VersionNotFound(v) => api_err(
            StatusCode::NOT_FOUND,
            "VERSION_NOT_FOUND",
            "ui.state.not_found",
            format!("version {v} not found"),
            rid,
        ),
        DocError::Compression(m) | DocError::Db(m) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL_ERROR",
            "system.error.internal",
            m.clone(),
            rid,
        ),
    }
}

#[derive(Debug, Deserialize)]
struct CreateDocBody {
    title: String,
    #[serde(default)]
    blocks: Vec<DocBlockInput>,
}

#[derive(Debug, Deserialize)]
struct LeaseBody {
    ttl_ms: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct RenewReleaseBody {
    lease_token: String,
    ttl_ms: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct TakeoverBody {
    reason: String,
    ttl_ms: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct SaveDocBody {
    lease_token: String,
    expected_version: i64,
    title: Option<String>,
    blocks: Vec<DocBlockInput>,
    #[serde(default = "default_save_kind")]
    save_kind: String,
    snapshot_name: Option<String>,
}

fn default_save_kind() -> String {
    "manual".to_owned()
}

#[derive(Debug, Deserialize)]
struct DiffQuery {
    from: i64,
    to: i64,
}

#[derive(Debug, Deserialize)]
struct RestoreDocBody {
    lease_token: String,
    expected_version: i64,
    target_version: i64,
}

async fn list_project_docs(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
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
    match services
        .documents
        .list_documents(&project_uid, active.user_id)
        .await
    {
        Ok(docs) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "ok": true, "documents": docs })),
            )
                .into_response(),
        ),
        Err(e) => map_doc_err(&e, rid),
    }
}

async fn create_project_doc(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<CreateDocBody>,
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
    let now = now_ms();
    match services
        .documents
        .create_document(
            &project_uid,
            active.user_id,
            &active.user_uid,
            &body.title,
            body.blocks,
            now,
        )
        .await
    {
        Ok(doc) => {
            let _ = services
                .activity
                .record(RecordActivityInput {
                    project_uid,
                    actor_uid: active.user_uid.clone(),
                    actor_kind: "human".to_owned(),
                    channel: "web".to_owned(),
                    action: "document.create".to_owned(),
                    resource_type: "document".to_owned(),
                    resource_uid: doc.doc_uid.clone(),
                    resource_version: 1,
                    summary: format!("created document {}", doc.title),
                    batch_uid: None,
                    batch_success_count: 1,
                    batch_failed_count: 0,
                    batch_items: Vec::new(),
                })
                .await;
            with_private_headers(
                (
                    StatusCode::CREATED,
                    Json(serde_json::json!({ "ok": true, "document": doc })),
                )
                    .into_response(),
            )
        }
        Err(e) => map_doc_err(&e, rid),
    }
}

async fn get_doc(
    State(state): State<WebState>,
    Path(doc_uid): Path<String>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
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
    match services
        .documents
        .get_document(&doc_uid, active.user_id, now_ms())
        .await
    {
        Ok(doc) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "ok": true, "document": doc })),
            )
                .into_response(),
        ),
        Err(e) => map_doc_err(&e, rid),
    }
}

async fn acquire_lease(
    State(state): State<WebState>,
    Path(doc_uid): Path<String>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    body: Option<Json<LeaseBody>>,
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
    let ttl = body
        .and_then(|b| b.0.ttl_ms)
        .unwrap_or(DEFAULT_DOC_LEASE_TTL_MS);
    match services
        .documents
        .acquire_doc_lease(
            &doc_uid,
            active.user_id,
            &active.user_uid,
            "human",
            ttl,
            now_ms(),
        )
        .await
    {
        Ok(lease) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "ok": true,
                    "lease": {
                        "resource_key": lease.resource_key,
                        "holder_uid": lease.holder_uid,
                        "holder_kind": lease.holder_kind,
                        "lease_token": lease.lease_token,
                        "expires_at_ms": lease.expires_at_ms,
                    }
                })),
            )
                .into_response(),
        ),
        Err(e) => map_doc_err(&e, rid),
    }
}

async fn renew_lease(
    State(state): State<WebState>,
    Path(doc_uid): Path<String>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<RenewReleaseBody>,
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
    let ttl = body.ttl_ms.unwrap_or(DEFAULT_DOC_LEASE_TTL_MS);
    match services
        .documents
        .renew_doc_lease(&doc_uid, active.user_id, &body.lease_token, ttl, now_ms())
        .await
    {
        Ok(expires_at_ms) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "ok": true, "expires_at_ms": expires_at_ms })),
            )
                .into_response(),
        ),
        Err(e) => map_doc_err(&e, rid),
    }
}

async fn release_lease(
    State(state): State<WebState>,
    Path(doc_uid): Path<String>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<RenewReleaseBody>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (_active, _, _) = match require_active_session(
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
    match services
        .documents
        .release_doc_lease(&doc_uid, &body.lease_token)
        .await
    {
        Ok(()) => with_private_headers(
            (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response(),
        ),
        Err(e) => map_doc_err(&e, rid),
    }
}

async fn takeover_lease(
    State(state): State<WebState>,
    Path(doc_uid): Path<String>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<TakeoverBody>,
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
    let ttl = body.ttl_ms.unwrap_or(DEFAULT_DOC_LEASE_TTL_MS);
    match services
        .documents
        .takeover_doc_lease(
            &doc_uid,
            active.user_id,
            &active.user_uid,
            "human",
            &body.reason,
            ttl,
            now_ms(),
        )
        .await
    {
        Ok(receipt) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "ok": true,
                    "previous_holder_uid": receipt.previous_holder_uid,
                    "notification_event_uid": receipt.notification_event_uid,
                    "lease": {
                        "resource_key": receipt.new_lease.resource_key,
                        "holder_uid": receipt.new_lease.holder_uid,
                        "holder_kind": receipt.new_lease.holder_kind,
                        "lease_token": receipt.new_lease.lease_token,
                        "expires_at_ms": receipt.new_lease.expires_at_ms,
                    }
                })),
            )
                .into_response(),
        ),
        Err(e) => map_doc_err(&e, rid),
    }
}

async fn save_doc(
    State(state): State<WebState>,
    Path(doc_uid): Path<String>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<SaveDocBody>,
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
    let now = now_ms();
    match services
        .documents
        .save_document(
            &doc_uid,
            active.user_id,
            &active.user_uid,
            &body.lease_token,
            body.expected_version,
            body.title,
            body.blocks,
            &body.save_kind,
            body.snapshot_name,
            now,
        )
        .await
    {
        Ok(receipt) => {
            if let Ok(doc) = services
                .documents
                .get_document(&doc_uid, active.user_id, now)
                .await
            {
                let _ = services
                    .activity
                    .record(RecordActivityInput {
                        project_uid: doc.project_uid,
                        actor_uid: active.user_uid.clone(),
                        actor_kind: "human".to_owned(),
                        channel: "web".to_owned(),
                        action: "document.save".to_owned(),
                        resource_type: "document".to_owned(),
                        resource_uid: doc_uid.clone(),
                        resource_version: receipt.version_no,
                        summary: format!("saved v{} ({})", receipt.version_no, receipt.save_kind),
                        batch_uid: None,
                        batch_success_count: 1,
                        batch_failed_count: 0,
                        batch_items: Vec::new(),
                    })
                    .await;
            }
            with_private_headers(
                (
                    StatusCode::OK,
                    Json(serde_json::json!({ "ok": true, "receipt": receipt })),
                )
                    .into_response(),
            )
        }
        Err(e) => map_doc_err(&e, rid),
    }
}

async fn list_versions(
    State(state): State<WebState>,
    Path(doc_uid): Path<String>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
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
    match services
        .documents
        .list_versions(&doc_uid, active.user_id)
        .await
    {
        Ok(versions) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "ok": true, "versions": versions })),
            )
                .into_response(),
        ),
        Err(e) => map_doc_err(&e, rid),
    }
}

async fn replay_version(
    State(state): State<WebState>,
    Path((doc_uid, version_no)): Path<(String, i64)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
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
    match services
        .documents
        .replay_version(&doc_uid, active.user_id, version_no)
        .await
    {
        Ok(replayed) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "ok": true, "replayed": replayed })),
            )
                .into_response(),
        ),
        Err(e) => map_doc_err(&e, rid),
    }
}

async fn diff_versions(
    State(state): State<WebState>,
    Path(doc_uid): Path<String>,
    Query(q): Query<DiffQuery>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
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
    match services
        .documents
        .diff_versions(&doc_uid, active.user_id, q.from, q.to)
        .await
    {
        Ok(diff) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "ok": true, "diff": diff })),
            )
                .into_response(),
        ),
        Err(e) => map_doc_err(&e, rid),
    }
}

async fn restore_version(
    State(state): State<WebState>,
    Path(doc_uid): Path<String>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<RestoreDocBody>,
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
    match services
        .documents
        .restore_version(
            &doc_uid,
            active.user_id,
            &active.user_uid,
            &body.lease_token,
            body.expected_version,
            body.target_version,
            now_ms(),
        )
        .await
    {
        Ok(receipt) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "ok": true, "receipt": receipt })),
            )
                .into_response(),
        ),
        Err(e) => map_doc_err(&e, rid),
    }
}

#[derive(Debug, Deserialize)]
struct CreateFolderBody {
    name: String,
    parent_folder_uid: Option<String>,
}

#[derive(Debug, Deserialize)]
struct UpdateDocMetaBody {
    title: Option<String>,
    folder_uid: Option<Option<String>>,
    sort_order: Option<i64>,
    is_pinned: Option<bool>,
    is_template: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct CopyDocBody {
    title: Option<String>,
}

#[derive(Debug, Deserialize)]
struct FavoriteBody {
    favorited: bool,
}

#[derive(Debug, Deserialize)]
struct CreateLinkBody {
    source_block_uid: Option<String>,
    target_type: String,
    target_uid: String,
    #[serde(default = "default_ref_mode")]
    ref_mode: String,
}

fn default_ref_mode() -> String {
    "live".to_owned()
}

#[derive(Debug, Deserialize)]
struct BacklinkQuery {
    target_type: String,
    target_uid: String,
}

#[derive(Debug, Deserialize)]
struct AddBlockCommentBody {
    block_uid: String,
    body: String,
}

#[derive(Debug, Deserialize)]
struct CommentStatusBody {
    resolved: bool,
}

#[derive(Debug, Deserialize)]
struct TaskRichDescBody {
    rich_json: String,
}

async fn create_doc_folder(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<CreateFolderBody>,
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
    match services
        .doc_org
        .create_folder(
            &project_uid,
            active.user_id,
            body.parent_folder_uid,
            &body.name,
            now_ms(),
        )
        .await
    {
        Ok(folder) => with_private_headers(
            (
                StatusCode::CREATED,
                Json(serde_json::json!({ "ok": true, "folder": folder })),
            )
                .into_response(),
        ),
        Err(e) => map_doc_err(&e, rid),
    }
}

async fn list_doc_folders(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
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
    match services
        .doc_org
        .list_folders(&project_uid, active.user_id)
        .await
    {
        Ok(folders) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "ok": true, "folders": folders })),
            )
                .into_response(),
        ),
        Err(e) => map_doc_err(&e, rid),
    }
}

async fn update_doc_meta(
    State(state): State<WebState>,
    Path(doc_uid): Path<String>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<UpdateDocMetaBody>,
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
    match services
        .doc_org
        .update_doc_meta(
            &doc_uid,
            active.user_id,
            body.title,
            body.folder_uid,
            body.sort_order,
            body.is_pinned,
            body.is_template,
            now_ms(),
        )
        .await
    {
        Ok(()) => with_private_headers(
            (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response(),
        ),
        Err(e) => map_doc_err(&e, rid),
    }
}

async fn copy_doc(
    State(state): State<WebState>,
    Path(doc_uid): Path<String>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    body: Option<Json<CopyDocBody>>,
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
    let title = body.and_then(|b| b.0.title);
    match services
        .doc_org
        .copy_document(&doc_uid, active.user_id, &active.user_uid, title, now_ms())
        .await
    {
        Ok(doc) => with_private_headers(
            (
                StatusCode::CREATED,
                Json(serde_json::json!({ "ok": true, "document": doc })),
            )
                .into_response(),
        ),
        Err(e) => map_doc_err(&e, rid),
    }
}

async fn delete_doc(
    State(state): State<WebState>,
    Path(doc_uid): Path<String>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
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
    match services
        .doc_org
        .soft_delete_document(&doc_uid, active.user_id, now_ms())
        .await
    {
        Ok(()) => with_private_headers(
            (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response(),
        ),
        Err(e) => map_doc_err(&e, rid),
    }
}

async fn set_doc_favorite(
    State(state): State<WebState>,
    Path(doc_uid): Path<String>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<FavoriteBody>,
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
    match services
        .doc_org
        .set_favorite(&doc_uid, active.user_id, body.favorited, now_ms())
        .await
    {
        Ok(fav) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "ok": true, "favorited": fav })),
            )
                .into_response(),
        ),
        Err(e) => map_doc_err(&e, rid),
    }
}

async fn list_doc_favorites(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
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
    match services.doc_org.list_favorites(active.user_id).await {
        Ok(doc_uids) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "ok": true, "doc_uids": doc_uids })),
            )
                .into_response(),
        ),
        Err(e) => map_doc_err(&e, rid),
    }
}

async fn create_doc_link(
    State(state): State<WebState>,
    Path(doc_uid): Path<String>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<CreateLinkBody>,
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
    match services
        .doc_org
        .create_link(
            &doc_uid,
            active.user_id,
            body.source_block_uid,
            &body.target_type,
            &body.target_uid,
            &body.ref_mode,
            now_ms(),
        )
        .await
    {
        Ok(link) => with_private_headers(
            (
                StatusCode::CREATED,
                Json(serde_json::json!({ "ok": true, "link": link })),
            )
                .into_response(),
        ),
        Err(e) => map_doc_err(&e, rid),
    }
}

async fn list_doc_links(
    State(state): State<WebState>,
    Path(doc_uid): Path<String>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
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
    match services
        .doc_org
        .list_doc_links(&doc_uid, active.user_id)
        .await
    {
        Ok(links) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "ok": true, "links": links })),
            )
                .into_response(),
        ),
        Err(e) => map_doc_err(&e, rid),
    }
}

async fn list_backlinks(
    State(state): State<WebState>,
    Query(q): Query<BacklinkQuery>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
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
    match services
        .doc_org
        .list_backlinks(&q.target_type, &q.target_uid, active.user_id)
        .await
    {
        Ok(backlinks) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "ok": true, "backlinks": backlinks })),
            )
                .into_response(),
        ),
        Err(e) => map_doc_err(&e, rid),
    }
}

async fn add_block_comment(
    State(state): State<WebState>,
    Path(doc_uid): Path<String>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<AddBlockCommentBody>,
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
    match services
        .doc_org
        .add_block_comment(
            &doc_uid,
            active.user_id,
            &body.block_uid,
            &body.body,
            now_ms(),
        )
        .await
    {
        Ok(comment) => with_private_headers(
            (
                StatusCode::CREATED,
                Json(serde_json::json!({ "ok": true, "comment": comment })),
            )
                .into_response(),
        ),
        Err(e) => map_doc_err(&e, rid),
    }
}

async fn list_block_comments(
    State(state): State<WebState>,
    Path(doc_uid): Path<String>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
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
    match services
        .doc_org
        .list_block_comments(&doc_uid, active.user_id)
        .await
    {
        Ok(comments) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "ok": true, "comments": comments })),
            )
                .into_response(),
        ),
        Err(e) => map_doc_err(&e, rid),
    }
}

async fn set_block_comment_status(
    State(state): State<WebState>,
    Path(comment_uid): Path<String>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<CommentStatusBody>,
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
    match services
        .doc_org
        .set_comment_status(&comment_uid, active.user_id, body.resolved, now_ms())
        .await
    {
        Ok(comment) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "ok": true, "comment": comment })),
            )
                .into_response(),
        ),
        Err(e) => map_doc_err(&e, rid),
    }
}

async fn set_task_rich_desc(
    State(state): State<WebState>,
    Path(task_uid): Path<String>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<TaskRichDescBody>,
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
    match services
        .doc_org
        .set_task_rich_description(&task_uid, active.user_id, &body.rich_json, now_ms())
        .await
    {
        Ok(rich_json) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "ok": true, "rich_json": rich_json })),
            )
                .into_response(),
        ),
        Err(e) => map_doc_err(&e, rid),
    }
}

async fn get_task_rich_desc(
    State(state): State<WebState>,
    Path(task_uid): Path<String>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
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
    match services
        .doc_org
        .get_task_rich_description(&task_uid, active.user_id)
        .await
    {
        Ok(rich_json) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "ok": true, "rich_json": rich_json })),
            )
                .into_response(),
        ),
        Err(e) => map_doc_err(&e, rid),
    }
}

#[derive(Debug, Deserialize)]
struct ImportDocBody {
    format: String, // "markdown" | "docx"
    file_name: String,
    #[serde(default)]
    title: Option<String>,
    /// UTF-8 text for markdown, or base64-encoded bytes for docx.
    content: String,
}

async fn preview_import_doc(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<ImportDocBody>,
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
    // Verify project read/write access via list_documents before parsing.
    if let Err(e) = services
        .documents
        .list_documents(&project_uid, active.user_id)
        .await
    {
        return map_doc_err(&e, rid);
    }
    let fallback = body
        .title
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&body.file_name);
    let parsed = match body.format.as_str() {
        "markdown" => Ok(parse_markdown(&body.content, fallback)),
        "docx" => {
            let raw = match base64::engine::general_purpose::STANDARD.decode(body.content.trim()) {
                Ok(b) => b,
                Err(e) => {
                    return api_err(
                        StatusCode::BAD_REQUEST,
                        "INVALID_BASE64",
                        "system.error.internal",
                        format!("invalid base64 docx: {e}"),
                        rid,
                    );
                }
            };
            parse_docx(&raw, fallback)
        }
        other => Err(DocError::InvalidInput(format!(
            "unsupported format: {other}"
        ))),
    };
    match parsed {
        Ok(preview) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "ok": true, "preview": preview })),
            )
                .into_response(),
        ),
        Err(e) => map_doc_err(&e, rid),
    }
}

async fn commit_import_doc(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<ImportDocBody>,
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
    let fallback = body
        .title
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&body.file_name);
    let (raw_bytes, mime, parsed) = match body.format.as_str() {
        "markdown" => (
            body.content.as_bytes().to_vec(),
            "text/markdown",
            parse_markdown(&body.content, fallback),
        ),
        "docx" => {
            let raw = match base64::engine::general_purpose::STANDARD.decode(body.content.trim()) {
                Ok(b) => b,
                Err(e) => {
                    return api_err(
                        StatusCode::BAD_REQUEST,
                        "INVALID_BASE64",
                        "system.error.internal",
                        format!("invalid base64 docx: {e}"),
                        rid,
                    );
                }
            };
            let p = match parse_docx(&raw, fallback) {
                Ok(v) => v,
                Err(e) => return map_doc_err(&e, rid),
            };
            (
                raw,
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
                p,
            )
        }
        other => {
            return map_doc_err(
                &DocError::InvalidInput(format!("unsupported format: {other}")),
                rid,
            );
        }
    };

    let now = now_ms();
    // Preserve immutable original file in FileStore!
    let orig_meta = match services
        .file_store
        .store_stream_with_failpoint(
            &active.user_uid,
            &project_uid,
            None,
            &body.file_name,
            mime,
            mime,
            "stored",
            "ok",
            "",
            "{}",
            std::io::Cursor::new(raw_bytes),
            now,
            FailPoint::None,
        )
        .await
    {
        Ok(v) => v,
        Err(e) => {
            return api_err(
                StatusCode::FORBIDDEN,
                "ORIGINAL_STORE_FAILED",
                "auth.error.forbidden",
                e.to_string(),
                rid,
            );
        }
    };

    let final_title = body
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&parsed.suggested_title)
        .to_owned();

    match services
        .documents
        .create_document(
            &project_uid,
            active.user_id,
            &active.user_uid,
            &final_title,
            parsed.blocks,
            now,
        )
        .await
    {
        Ok(doc) => with_private_headers(
            (
                StatusCode::CREATED,
                Json(serde_json::json!({
                    "ok": true,
                    "document": doc,
                    "original_file_uid": orig_meta.file_uid,
                    "original_version_uid": orig_meta.version_uid,
                    "original_blake3": orig_meta.blake3_hex,
                    "issues": parsed.issues,
                })),
            )
                .into_response(),
        ),
        Err(e) => map_doc_err(&e, rid),
    }
}

#[derive(Debug, Deserialize)]
struct CreateDocTableRefBody {
    #[serde(default)]
    block_uid: Option<String>,
    target_kind: DocRefTargetKind,
    table_uid: String,
    target_uid: String,
    ref_mode: DocRefMode,
    #[serde(default)]
    field_uids: Vec<String>,
}

fn doc_ref_viewer_from_session(active: &ActiveSession, mode: OperationMode) -> DocRefViewer {
    DocRefViewer {
        user_id: active.user_id,
        user_uid: active.user_uid.clone(),
        is_agent: false,
        channel: Channel::Web,
        mode,
        field_policies: HashMap::new(),
    }
}

fn export_blocked_response(preflight: &ExportPreflightResult, rid: String) -> Response {
    let body = serde_json::json!({
        "ok": false,
        "code": "EXPORT_REF_UNAUTHORIZED",
        "message_id": "docs.table_ref.export_blocked",
        "message": "document export blocked due to unauthorized table references",
        "blocked_refs": preflight.blocked_refs,
        "request_id": rid,
    });
    with_private_headers((StatusCode::FORBIDDEN, Json(body)).into_response())
}

async fn list_doc_table_refs(
    State(state): State<WebState>,
    Path(doc_uid): Path<String>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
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
    let viewer = doc_ref_viewer_from_session(&active, OperationMode::Read);
    match services
        .doc_table_refs
        .list_refs_for_doc(&doc_uid, &viewer)
        .await
    {
        Ok(table_refs) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "ok": true, "table_refs": table_refs })),
            )
                .into_response(),
        ),
        Err(e) => map_doc_err(&e, rid),
    }
}

async fn create_doc_table_ref(
    State(state): State<WebState>,
    Path(doc_uid): Path<String>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<CreateDocTableRefBody>,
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
    let viewer = doc_ref_viewer_from_session(&active, OperationMode::Edit);
    let input = CreateDocTableRefInput {
        doc_uid,
        block_uid: body.block_uid.unwrap_or_default(),
        target_kind: body.target_kind,
        table_uid: body.table_uid,
        target_uid: body.target_uid,
        ref_mode: body.ref_mode,
        field_uids: body.field_uids,
    };
    match services
        .doc_table_refs
        .create_ref_for_doc(&viewer, &input)
        .await
    {
        Ok(table_ref) => with_private_headers(
            (
                StatusCode::CREATED,
                Json(serde_json::json!({ "ok": true, "table_ref": table_ref })),
            )
                .into_response(),
        ),
        Err(e) => map_doc_err(&e, rid),
    }
}

async fn refresh_doc_table_ref(
    State(state): State<WebState>,
    Path((doc_uid, ref_uid)): Path<(String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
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
    let viewer = doc_ref_viewer_from_session(&active, OperationMode::Edit);
    match services
        .doc_table_refs
        .refresh_snapshot_for_doc(&doc_uid, &ref_uid, &viewer)
        .await
    {
        Ok(table_ref) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "ok": true, "table_ref": table_ref })),
            )
                .into_response(),
        ),
        Err(e) => map_doc_err(&e, rid),
    }
}

async fn delete_doc_table_ref(
    State(state): State<WebState>,
    Path((doc_uid, ref_uid)): Path<(String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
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
    let viewer = doc_ref_viewer_from_session(&active, OperationMode::Edit);
    match services
        .doc_table_refs
        .delete_ref(&doc_uid, &ref_uid, &viewer)
        .await
    {
        Ok(()) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "ok": true, "deleted_ref_uid": ref_uid })),
            )
                .into_response(),
        ),
        Err(e) => map_doc_err(&e, rid),
    }
}

async fn preflight_doc_table_refs_export(
    State(state): State<WebState>,
    Path(doc_uid): Path<String>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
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
    if let Err(e) = services
        .documents
        .get_document(&doc_uid, active.user_id, now_ms())
        .await
    {
        return map_doc_err(&e, rid);
    }
    let exporter = doc_ref_viewer_from_session(&active, OperationMode::Export);
    match services
        .doc_table_refs
        .preflight_export(&doc_uid, &exporter)
        .await
    {
        Ok(preflight) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "ok": true, "preflight": preflight })),
            )
                .into_response(),
        ),
        Err(e) => map_doc_err(&e, rid),
    }
}

async fn export_doc_markdown(
    State(state): State<WebState>,
    Path(doc_uid): Path<String>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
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
    let doc = match services
        .documents
        .get_document(&doc_uid, active.user_id, now_ms())
        .await
    {
        Ok(d) => d,
        Err(e) => return map_doc_err(&e, rid),
    };
    let exporter = doc_ref_viewer_from_session(&active, OperationMode::Export);
    let preflight = match services
        .doc_table_refs
        .preflight_export(&doc_uid, &exporter)
        .await
    {
        Ok(p) => p,
        Err(e) => return map_doc_err(&e, rid),
    };
    if !preflight.allowed {
        return export_blocked_response(&preflight, rid);
    }
    let table_refs = match services
        .doc_table_refs
        .list_refs_for_doc(&doc_uid, &exporter)
        .await
    {
        Ok(r) => r,
        Err(e) => return map_doc_err(&e, rid),
    };
    let doc_for_export = append_table_refs_to_doc(&doc, &table_refs);
    let links = services
        .doc_org
        .list_doc_links(&doc_uid, active.user_id)
        .await
        .unwrap_or_default();
    let exported = export_markdown(&doc_for_export, &links);
    with_private_headers(
        (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "export": exported })),
        )
            .into_response(),
    )
}

async fn export_doc_docx(
    State(state): State<WebState>,
    Path(doc_uid): Path<String>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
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
    let doc = match services
        .documents
        .get_document(&doc_uid, active.user_id, now_ms())
        .await
    {
        Ok(d) => d,
        Err(e) => return map_doc_err(&e, rid),
    };
    let exporter = doc_ref_viewer_from_session(&active, OperationMode::Export);
    let preflight = match services
        .doc_table_refs
        .preflight_export(&doc_uid, &exporter)
        .await
    {
        Ok(p) => p,
        Err(e) => return map_doc_err(&e, rid),
    };
    if !preflight.allowed {
        return export_blocked_response(&preflight, rid);
    }
    let table_refs = match services
        .doc_table_refs
        .list_refs_for_doc(&doc_uid, &exporter)
        .await
    {
        Ok(r) => r,
        Err(e) => return map_doc_err(&e, rid),
    };
    let doc_for_export = append_table_refs_to_doc(&doc, &table_refs);
    let links = services
        .doc_org
        .list_doc_links(&doc_uid, active.user_id)
        .await
        .unwrap_or_default();
    match export_docx(&doc_for_export, &links) {
        Ok(exported) => {
            let mut resp = Response::builder()
                .status(StatusCode::OK)
                .header(
                    header::CONTENT_TYPE,
                    "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
                )
                .header(
                    header::CONTENT_DISPOSITION,
                    format!("attachment; filename=\"{}.docx\"", doc.doc_uid),
                )
                .header("x-nookrel-export-issues", exported.issues.len().to_string())
                .body(Body::from(exported.bytes))
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
            resp.headers_mut().insert(
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            );
            with_private_headers(resp)
        }
        Err(e) => map_doc_err(&e, rid),
    }
}

async fn preview_doc_pages(
    State(state): State<WebState>,
    Path(doc_uid): Path<String>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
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
    let doc = match services
        .documents
        .get_document(&doc_uid, active.user_id, now_ms())
        .await
    {
        Ok(d) => d,
        Err(e) => return map_doc_err(&e, rid),
    };
    let reader = doc_ref_viewer_from_session(&active, OperationMode::Read);
    let table_refs = services
        .doc_table_refs
        .list_refs_for_doc(&doc_uid, &reader)
        .await
        .unwrap_or_default();
    let doc_for_preview = append_table_refs_to_doc(&doc, &table_refs);
    let links = services
        .doc_org
        .list_doc_links(&doc_uid, active.user_id)
        .await
        .unwrap_or_default();
    match paginate_document(&doc_for_preview, &links, None) {
        Ok(layout) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "ok": true, "layout": layout })),
            )
                .into_response(),
        ),
        Err(e) => map_doc_err(&e, rid),
    }
}

async fn export_doc_pdf(
    State(state): State<WebState>,
    Path(doc_uid): Path<String>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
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
    // 1. Pre-read authorization & table-ref export preflight check
    let doc = match services
        .documents
        .get_document(&doc_uid, active.user_id, now_ms())
        .await
    {
        Ok(d) => d,
        Err(e) => return map_doc_err(&e, rid),
    };
    let exporter = doc_ref_viewer_from_session(&active, OperationMode::Export);
    let preflight = match services
        .doc_table_refs
        .preflight_export(&doc_uid, &exporter)
        .await
    {
        Ok(p) => p,
        Err(e) => return map_doc_err(&e, rid),
    };
    if !preflight.allowed {
        return export_blocked_response(&preflight, rid);
    }
    let table_refs = match services
        .doc_table_refs
        .list_refs_for_doc(&doc_uid, &exporter)
        .await
    {
        Ok(r) => r,
        Err(e) => return map_doc_err(&e, rid),
    };
    let doc_for_export = append_table_refs_to_doc(&doc, &table_refs);
    let links = services
        .doc_org
        .list_doc_links(&doc_uid, active.user_id)
        .await
        .unwrap_or_default();

    let cancel = std::sync::atomic::AtomicBool::new(false);
    let rendered = match services
        .typeset
        .render_pdf(&doc_for_export, &links, &cancel)
        .await
    {
        Ok(r) => r,
        Err(e) => return map_doc_err(&e, rid),
    };

    // 2. Pre-publish authorization & table-ref preflight re-check (revocation mid-job blocks delivery)
    if let Err(e) = services
        .documents
        .get_document(&doc_uid, active.user_id, now_ms())
        .await
    {
        return map_doc_err(&e, rid);
    }
    match services
        .doc_table_refs
        .preflight_export(&doc_uid, &exporter)
        .await
    {
        Ok(post_preflight) if !post_preflight.allowed => {
            return export_blocked_response(&post_preflight, rid);
        }
        Err(e) => return map_doc_err(&e, rid),
        Ok(_) => {}
    }

    let mut resp = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/pdf")
        .header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{}.pdf\"", doc.doc_uid),
        )
        .header(
            "x-nookrel-pdf-pages",
            rendered.layout.page_count.to_string(),
        )
        .header(
            "x-nookrel-font-subset-glyphs",
            rendered.layout.font_subset.unique_glyph_count.to_string(),
        )
        .header(
            "x-nookrel-export-issues",
            rendered.layout.issues.len().to_string(),
        )
        .body(Body::from(rendered.pdf_bytes))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    resp.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    with_private_headers(resp)
}

pub fn doc_routes() -> Router<WebState> {
    Router::new()
        .route(
            "/api/v1/projects/{project_uid}/docs",
            get(list_project_docs).post(create_project_doc),
        )
        .route(
            "/api/v1/projects/{project_uid}/docs/import/preview",
            post(preview_import_doc),
        )
        .route(
            "/api/v1/projects/{project_uid}/docs/import/commit",
            post(commit_import_doc),
        )
        .route(
            "/api/v1/projects/{project_uid}/doc-folders",
            get(list_doc_folders).post(create_doc_folder),
        )
        .route("/api/v1/docs/favorites", get(list_doc_favorites))
        .route("/api/v1/docs/backlinks", get(list_backlinks))
        .route("/api/v1/docs/{doc_uid}", get(get_doc))
        .route(
            "/api/v1/docs/{doc_uid}/preview-pages",
            get(preview_doc_pages),
        )
        .route(
            "/api/v1/docs/{doc_uid}/export/markdown",
            get(export_doc_markdown),
        )
        .route("/api/v1/docs/{doc_uid}/export/docx", get(export_doc_docx))
        .route("/api/v1/docs/{doc_uid}/export/pdf", get(export_doc_pdf))
        .route("/api/v1/docs/{doc_uid}/meta", post(update_doc_meta))
        .route("/api/v1/docs/{doc_uid}/copy", post(copy_doc))
        .route("/api/v1/docs/{doc_uid}/delete", post(delete_doc))
        .route("/api/v1/docs/{doc_uid}/favorite", post(set_doc_favorite))
        .route(
            "/api/v1/docs/{doc_uid}/links",
            get(list_doc_links).post(create_doc_link),
        )
        .route(
            "/api/v1/docs/{doc_uid}/table-refs",
            get(list_doc_table_refs).post(create_doc_table_ref),
        )
        .route(
            "/api/v1/docs/{doc_uid}/table-refs/export-preflight",
            get(preflight_doc_table_refs_export),
        )
        .route(
            "/api/v1/docs/{doc_uid}/table-refs/{ref_uid}",
            delete(delete_doc_table_ref),
        )
        .route(
            "/api/v1/docs/{doc_uid}/table-refs/{ref_uid}/refresh",
            post(refresh_doc_table_ref),
        )
        .route(
            "/api/v1/docs/{doc_uid}/comments",
            get(list_block_comments).post(add_block_comment),
        )
        .route(
            "/api/v1/doc-comments/{comment_uid}/status",
            post(set_block_comment_status),
        )
        .route(
            "/api/v1/tasks/{task_uid}/rich-description",
            get(get_task_rich_desc).post(set_task_rich_desc),
        )
        .route("/api/v1/docs/{doc_uid}/lease/acquire", post(acquire_lease))
        .route("/api/v1/docs/{doc_uid}/lease/renew", post(renew_lease))
        .route("/api/v1/docs/{doc_uid}/lease/release", post(release_lease))
        .route(
            "/api/v1/docs/{doc_uid}/lease/takeover",
            post(takeover_lease),
        )
        .route("/api/v1/docs/{doc_uid}/save", post(save_doc))
        .route("/api/v1/docs/{doc_uid}/versions", get(list_versions))
        .route(
            "/api/v1/docs/{doc_uid}/versions/{version_no}",
            get(replay_version),
        )
        .route("/api/v1/docs/{doc_uid}/diff", get(diff_versions))
        .route("/api/v1/docs/{doc_uid}/restore", post(restore_version))
}

//! Online Workbooks HTTP API (T082+).

use crate::auth_api::{
    AppServices, api_err, now_ms, request_id, require_active_session, require_services,
};
use crate::{WebState, with_private_headers};
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{Extensions, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post, put};
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use nookrel_adapters::edit_lock::EditLockError;
use nookrel_adapters::workbook_csv::{self, CsvEncoding};
use nookrel_adapters::workbook_ops::{WorkbookEditOp, apply_edit_op, undo_or_redo};
use nookrel_adapters::workbook_print;
use nookrel_adapters::workbooks::{
    CellPatchInput, PivotValueFieldDef, WorkbookChartDef, WorkbookError, WorkbookImageDef,
    WorkbookPivotDef, workbook_resource_key,
};
use nookrel_domain::workbook_calc::{CalcTableDef, DateSystem};
use serde::Deserialize;
use serde_json::json;

const DEFAULT_WB_LEASE_TTL_MS: i64 = 120_000;

pub fn workbook_routes() -> Router<WebState> {
    Router::new()
        .route(
            "/api/v1/projects/{project_uid}/workbooks",
            get(list_workbooks).post(create_workbook),
        )
        .route(
            "/api/v1/projects/{project_uid}/workbooks/{workbook_uid}",
            get(get_workbook)
                .patch(rename_workbook)
                .delete(delete_workbook),
        )
        .route(
            "/api/v1/projects/{project_uid}/workbooks/{workbook_uid}/chunks",
            get(get_workbook_chunks),
        )
        .route(
            "/api/v1/projects/{project_uid}/workbooks/{workbook_uid}/lease",
            post(acquire_workbook_lease).delete(release_workbook_lease),
        )
        .route(
            "/api/v1/projects/{project_uid}/workbooks/{workbook_uid}/lease/renew",
            post(renew_workbook_lease),
        )
        .route(
            "/api/v1/projects/{project_uid}/workbooks/{workbook_uid}/lease/takeover",
            post(takeover_workbook_lease),
        )
        .route(
            "/api/v1/projects/{project_uid}/workbooks/{workbook_uid}/cells",
            post(patch_workbook_cells).layer(DefaultBodyLimit::max(5 * 1024 * 1024)),
        )
        .route(
            "/api/v1/projects/{project_uid}/workbooks/{workbook_uid}/versions",
            get(list_workbook_versions),
        )
        .route(
            "/api/v1/projects/{project_uid}/workbooks/{workbook_uid}/versions/{version}/restore",
            post(restore_workbook_version),
        )
        .route(
            "/api/v1/projects/{project_uid}/workbooks/{workbook_uid}/sheets",
            post(add_workbook_sheet),
        )
        .route(
            "/api/v1/projects/{project_uid}/workbooks/{workbook_uid}/sheets/reorder",
            post(reorder_workbook_sheets),
        )
        .route(
            "/api/v1/projects/{project_uid}/workbooks/{workbook_uid}/sheets/{sheet_uid}",
            patch(update_workbook_sheet).delete(delete_workbook_sheet),
        )
        .route(
            "/api/v1/projects/{project_uid}/workbooks/{workbook_uid}/sheets/{sheet_uid}/duplicate",
            post(duplicate_workbook_sheet),
        )
        .route(
            "/api/v1/projects/{project_uid}/workbooks/{workbook_uid}/sheets/{sheet_uid}/delete-preview",
            get(preview_delete_workbook_sheet),
        )
        .route(
            "/api/v1/projects/{project_uid}/workbooks/{workbook_uid}/sheets/{sheet_uid}/meta",
            put(update_workbook_sheet_meta),
        )
        .route(
            "/api/v1/projects/{project_uid}/workbooks/{workbook_uid}/ops",
            post(run_workbook_edit_op),
        )
        .route(
            "/api/v1/projects/{project_uid}/workbooks/{workbook_uid}/undo",
            post(undo_workbook_op),
        )
        .route(
            "/api/v1/projects/{project_uid}/workbooks/{workbook_uid}/redo",
            post(redo_workbook_op),
        )
        .route(
            "/api/v1/projects/{project_uid}/workbooks/{workbook_uid}/named-ranges",
            get(list_named_ranges)
                .put(upsert_named_range)
                .delete(delete_named_range),
        )
        .route(
            "/api/v1/projects/{project_uid}/workbooks/{workbook_uid}/tables",
            put(set_structured_tables),
        )
        .route(
            "/api/v1/projects/{project_uid}/workbooks/{workbook_uid}/trace",
            get(trace_workbook_cell),
        )
        .route(
            "/api/v1/projects/{project_uid}/workbooks/{workbook_uid}/charts",
            get(list_workbook_charts).put(upsert_workbook_chart),
        )
        .route(
            "/api/v1/projects/{project_uid}/workbooks/{workbook_uid}/charts/{chart_uid}",
            axum::routing::delete(delete_workbook_chart),
        )
        .route(
            "/api/v1/projects/{project_uid}/workbooks/{workbook_uid}/images",
            get(list_workbook_images).put(upsert_workbook_image),
        )
        .route(
            "/api/v1/projects/{project_uid}/workbooks/{workbook_uid}/images/{image_uid}",
            axum::routing::delete(delete_workbook_image),
        )
        .route(
            "/api/v1/projects/{project_uid}/workbooks/{workbook_uid}/pivots",
            get(list_workbook_pivots).put(upsert_workbook_pivot),
        )
        .route(
            "/api/v1/projects/{project_uid}/workbooks/{workbook_uid}/pivots/{pivot_uid}",
            axum::routing::delete(delete_workbook_pivot),
        )
        .route(
            "/api/v1/projects/{project_uid}/workbooks/{workbook_uid}/print-preview",
            get(workbook_print_preview),
        )
        .route(
            "/api/v1/projects/{project_uid}/workbooks/{workbook_uid}/export/pdf",
            get(workbook_export_pdf),
        )
        .route(
            "/api/v1/projects/{project_uid}/workbooks/{workbook_uid}/task-links",
            get(list_workbook_task_links).post(add_workbook_task_link),
        )
        .route(
            "/api/v1/projects/{project_uid}/workbooks/{workbook_uid}/doc-refs",
            get(list_workbook_doc_refs).post(create_workbook_doc_ref),
        )
        .route(
            "/api/v1/projects/{project_uid}/workbooks/{workbook_uid}/range-comments",
            get(list_workbook_range_comments).post(add_workbook_range_comment),
        )
        .route(
            "/api/v1/projects/{project_uid}/workbooks/{workbook_uid}/csv/preview",
            post(preview_workbook_csv),
        )
        .route(
            "/api/v1/projects/{project_uid}/workbooks/{workbook_uid}/csv/import",
            post(import_workbook_csv),
        )
        .route(
            "/api/v1/projects/{project_uid}/workbooks/{workbook_uid}/export/csv",
            get(export_workbook_csv),
        )
        .route(
            "/api/v1/projects/{project_uid}/workbooks/xlsx/inspect",
            post(inspect_workbook_xlsx).layer(DefaultBodyLimit::max(28 * 1024 * 1024)),
        )
        .route(
            "/api/v1/projects/{project_uid}/workbooks/import/xlsx",
            post(import_workbook_xlsx).layer(DefaultBodyLimit::max(28 * 1024 * 1024)),
        )
        .route(
            "/api/v1/projects/{project_uid}/workbooks/{workbook_uid}/export/xlsx",
            get(export_workbook_xlsx),
        )
        .route(
            "/api/v1/projects/{project_uid}/workbooks/{workbook_uid}/jobs",
            post(enqueue_workbook_job),
        )
        .route(
            "/api/v1/projects/{project_uid}/workbooks/{workbook_uid}/jobs/{job_id}",
            get(get_workbook_job),
        )
        .route(
            "/api/v1/projects/{project_uid}/workbooks/{workbook_uid}/jobs/{job_id}/artifact",
            get(download_workbook_job_artifact),
        )
}

async fn require_project_access(
    services: &AppServices,
    project_uid: &str,
    user_id: i64,
    user_uid: &str,
    write: bool,
    rid: &str,
) -> Result<(), Response> {
    let (can_read, can_write, is_active) = services
        .tables
        .check_project_access(project_uid, user_id, user_uid)
        .await
        .map_err(|_| {
            api_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "DB_ERROR",
                "system.error.internal",
                "database error",
                rid.to_owned(),
            )
        })?;
    if !can_read {
        return Err(api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            "forbidden",
            rid.to_owned(),
        ));
    }
    if write && !can_write {
        return Err(api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            "write forbidden",
            rid.to_owned(),
        ));
    }
    if write && !is_active {
        return Err(api_err(
            StatusCode::CONFLICT,
            "PROJECT_READONLY",
            "project.lifecycle.archived_notice",
            "project is archived",
            rid.to_owned(),
        ));
    }
    Ok(())
}

async fn require_workbook_derivation_access(
    services: &AppServices,
    actor_uid: &str,
    is_root_admin: bool,
    project_uid: &str,
    workbook_uid: &str,
    rid: &str,
) -> Result<(), Response> {
    if is_root_admin {
        return Ok(());
    }
    if let Err(e) = services
        .data_exchange
        .check_derivation_access(actor_uid, project_uid, "workbook_copy", workbook_uid)
        .await
    {
        return Err(api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "exchange.error.forbidden",
            e.to_string(),
            rid.to_owned(),
        ));
    }
    if let Err(e) = services
        .data_exchange
        .check_derivation_access(actor_uid, project_uid, "view_workbook", workbook_uid)
        .await
    {
        return Err(api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "exchange.error.forbidden",
            e.to_string(),
            rid.to_owned(),
        ));
    }
    Ok(())
}

fn map_wb_err(err: WorkbookError, rid: &str) -> Response {
    match err {
        WorkbookError::NotFound(what) => api_err(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "common.error.not_found",
            format!("{what} not found"),
            rid.to_owned(),
        ),
        WorkbookError::Validation(msg)
            if msg.starts_with("CONCURRENCY_LIMIT:") || msg.starts_with("QUEUE_FULL:") =>
        {
            let code = if msg.starts_with("QUEUE_FULL:") {
                "QUEUE_FULL"
            } else {
                "CONCURRENCY_LIMIT"
            };
            api_err(
                StatusCode::TOO_MANY_REQUESTS,
                code,
                "system.error.throttled",
                &msg,
                rid.to_owned(),
            )
        }
        WorkbookError::Validation(msg)
            if msg.starts_with("MEMORY_PRESSURE_PAUSED:")
                || msg.starts_with("COMPUTE_DEGRADED_STORAGE_PROTECTED:")
                || msg.starts_with("STORAGE_INSUFFICIENT_HEADROOM:")
                || msg.starts_with("STORAGE_SAFE_READ_ONLY:")
                || msg.starts_with("TEMP_SPACE_EXCEEDED:") =>
        {
            let code: &'static str = match msg.split(':').next() {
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
                &msg,
                rid.to_owned(),
            )
        }
        WorkbookError::Validation(msg) => {
            let msg_id = if msg == "table.name.invalid" {
                "table.name.invalid"
            } else {
                "common.validation.invalid"
            };
            api_err(
                StatusCode::BAD_REQUEST,
                "VALIDATION_ERROR",
                msg_id,
                &msg,
                rid.to_owned(),
            )
        }
        WorkbookError::VersionConflict { expected, current } => api_err(
            StatusCode::CONFLICT,
            "VERSION_CONFLICT",
            "common.error.version_conflict",
            format!("expected version {expected}, current is {current}"),
            rid.to_owned(),
        ),
        WorkbookError::LeaseRequired => api_err(
            StatusCode::LOCKED,
            "EDIT_LEASE_REQUIRED",
            "workbooks.error.lease_required",
            "active single-workbook edit lease required",
            rid.to_owned(),
        ),
        WorkbookError::LastVisibleSheet => api_err(
            StatusCode::UNPROCESSABLE_ENTITY,
            "LAST_VISIBLE_SHEET",
            "workbooks.error.last_visible_sheet",
            "cannot hide or delete the last visible sheet",
            rid.to_owned(),
        ),
        WorkbookError::ProtectedRange(reason) => api_err(
            StatusCode::FORBIDDEN,
            "PROTECTED_RANGE_DENIED",
            "workbooks.error.protected_range",
            reason,
            rid.to_owned(),
        ),
        WorkbookError::Db(e) => {
            tracing::warn!(request_id = %rid, error = %e, "workbook db error");
            api_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "DB_ERROR",
                "system.error.internal",
                "internal database error",
                rid.to_owned(),
            )
        }
        WorkbookError::Sqlite(e) => {
            tracing::warn!(request_id = %rid, error = %e, "workbook sqlite error");
            api_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "DB_ERROR",
                "system.error.internal",
                "internal database error",
                rid.to_owned(),
            )
        }
    }
}

fn map_lease_err(err: EditLockError, rid: &str) -> Response {
    match err {
        EditLockError::AlreadyLocked {
            holder_uid,
            expires_at_ms,
        } => with_private_headers(
            (
                StatusCode::LOCKED,
                Json(json!({
                    "error": {
                        "code": "ALREADY_LOCKED",
                        "message_id": "workbooks.error.already_locked",
                        "message": "workbook is locked by another editor",
                        "holder_uid": holder_uid,
                        "expires_at_ms": expires_at_ms,
                        "request_id": rid
                    }
                })),
            )
                .into_response(),
        ),
        EditLockError::LeaseInvalidOrExpired => api_err(
            StatusCode::LOCKED,
            "LEASE_EXPIRED",
            "workbooks.error.lease_required",
            "edit lease invalid or expired",
            rid.to_owned(),
        ),
        EditLockError::TakeoverReasonRequired => api_err(
            StatusCode::BAD_REQUEST,
            "VALIDATION_ERROR",
            "common.validation.required",
            "takeover reason required",
            rid.to_owned(),
        ),
        other => {
            tracing::warn!(request_id = %rid, error = %other, "workbook lease error");
            api_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "LEASE_ERROR",
                "system.error.internal",
                "edit lease operation failed",
                rid.to_owned(),
            )
        }
    }
}

#[derive(Debug, Deserialize)]
struct CreateWorkbookReq {
    name: String,
    #[serde(default)]
    date_system: DateSystem,
}

#[derive(Debug, Deserialize)]
struct RenameWorkbookReq {
    name: String,
}

#[derive(Debug, Deserialize)]
struct ChunkQuery {
    sheet_uid: Option<String>,
}

#[derive(Debug, Deserialize)]
struct LeaseTokenReq {
    lease_token: String,
}

#[derive(Debug, Deserialize)]
struct TakeoverReq {
    reason: String,
}

#[derive(Debug, Deserialize)]
struct PatchCellsReq {
    expected_version: i64,
    #[serde(default)]
    lease_token: Option<String>,
    #[serde(default)]
    label: Option<String>,
    patches: Vec<CellPatchInput>,
}

#[derive(Debug, Deserialize)]
struct RestoreVersionReq {
    #[serde(default)]
    lease_token: Option<String>,
}

async fn list_workbooks(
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
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        false,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    match services.workbooks.list_workbooks(project_uid.clone()).await {
        Ok(items) => {
            let visible = if is_root_admin {
                items
            } else {
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    let allowed_copy = services
                        .data_exchange
                        .check_derivation_access(
                            &sess.user_uid,
                            &project_uid,
                            "workbook_copy",
                            &item.workbook_uid,
                        )
                        .await
                        .is_ok();
                    let allowed_view = allowed_copy
                        && services
                            .data_exchange
                            .check_derivation_access(
                                &sess.user_uid,
                                &project_uid,
                                "view_workbook",
                                &item.workbook_uid,
                            )
                            .await
                            .is_ok();
                    if allowed_view {
                        out.push(item);
                    }
                }
                out
            };
            with_private_headers(
                (StatusCode::OK, Json(json!({ "workbooks": visible }))).into_response(),
            )
        }
        Err(e) => map_wb_err(e, &rid),
    }
}

async fn create_workbook(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<CreateWorkbookReq>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        true,
        &rid,
    )
    .await
    {
        return r;
    }
    let now = now_ms();
    match services
        .workbooks
        .create_workbook(project_uid, body.name, body.date_system, sess.user_uid, now)
        .await
    {
        Ok(wb) => with_private_headers(
            (StatusCode::CREATED, Json(json!({ "workbook": wb }))).into_response(),
        ),
        Err(e) => map_wb_err(e, &rid),
    }
}

async fn get_workbook(
    State(state): State<WebState>,
    Path((project_uid, workbook_uid)): Path<(String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        false,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    let now = now_ms();
    let res_key = workbook_resource_key(&workbook_uid);
    let lease = services
        .edit_lock
        .inspect_lease(&res_key, now)
        .await
        .ok()
        .flatten();
    match services
        .workbooks
        .get_workbook(project_uid, workbook_uid)
        .await
    {
        Ok(wb) => {
            let lease_json = lease.map(|l| {
                json!({
                    "holder_uid": l.holder_uid,
                    "holder_kind": l.holder_kind,
                    "expires_at_ms": l.expires_at_ms,
                    "is_self": l.holder_uid == sess.user_uid
                })
            });
            with_private_headers(
                (
                    StatusCode::OK,
                    Json(json!({ "workbook": wb, "lease": lease_json })),
                )
                    .into_response(),
            )
        }
        Err(e) => map_wb_err(e, &rid),
    }
}

async fn rename_workbook(
    State(state): State<WebState>,
    Path((project_uid, workbook_uid)): Path<(String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<RenameWorkbookReq>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        true,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    let now = now_ms();
    let res_key = workbook_resource_key(&workbook_uid);
    if let Ok(Some(l)) = services.edit_lock.inspect_lease(&res_key, now).await
        && l.holder_uid != sess.user_uid
    {
        return api_err(
            StatusCode::LOCKED,
            "ALREADY_LOCKED",
            "workbooks.error.already_locked",
            format!("locked by {}", l.holder_uid),
            rid.to_owned(),
        );
    }
    match services
        .workbooks
        .rename_workbook(project_uid, workbook_uid, body.name, now)
        .await
    {
        Ok(wb) => with_private_headers(
            (StatusCode::OK, Json(json!({ "ok": true, "workbook": wb }))).into_response(),
        ),
        Err(e) => map_wb_err(e, &rid),
    }
}

async fn delete_workbook(
    State(state): State<WebState>,
    Path((project_uid, workbook_uid)): Path<(String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        true,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    let now = now_ms();
    let res_key = workbook_resource_key(&workbook_uid);
    if let Ok(Some(l)) = services.edit_lock.inspect_lease(&res_key, now).await
        && l.holder_uid != sess.user_uid
    {
        return api_err(
            StatusCode::LOCKED,
            "ALREADY_LOCKED",
            "workbooks.error.already_locked",
            format!("locked by {}", l.holder_uid),
            rid,
        );
    }
    match services
        .workbooks
        .delete_workbook(project_uid, workbook_uid, sess.user_uid, now)
        .await
    {
        Ok(()) => with_private_headers(
            (StatusCode::OK, Json(json!({ "ok": true, "deleted": true }))).into_response(),
        ),
        Err(e) => map_wb_err(e, &rid),
    }
}

async fn get_workbook_chunks(
    State(state): State<WebState>,
    Path((project_uid, workbook_uid)): Path<(String, String)>,
    Query(q): Query<ChunkQuery>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        false,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    match services
        .workbooks
        .get_chunks(project_uid, workbook_uid, q.sheet_uid)
        .await
    {
        Ok(chunks) => with_private_headers(
            (StatusCode::OK, Json(json!({ "chunks": chunks }))).into_response(),
        ),
        Err(e) => map_wb_err(e, &rid),
    }
}

async fn acquire_workbook_lease(
    State(state): State<WebState>,
    Path((project_uid, workbook_uid)): Path<(String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        true,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    if let Err(e) = services
        .workbooks
        .get_workbook(project_uid, workbook_uid.clone())
        .await
    {
        return map_wb_err(e, &rid);
    }
    let res_key = workbook_resource_key(&workbook_uid);
    let now = now_ms();
    if let Ok(Some(existing)) = services.edit_lock.inspect_lease(&res_key, now).await
        && existing.holder_uid == sess.user_uid
        && let Ok(new_exp) = services
            .edit_lock
            .renew_lease(
                &res_key,
                &existing.lease_token,
                DEFAULT_WB_LEASE_TTL_MS,
                now,
            )
            .await
    {
        return with_private_headers(
            (
                StatusCode::OK,
                Json(json!({
                    "lease": {
                        "resource_key": existing.resource_key,
                        "holder_uid": existing.holder_uid,
                        "lease_token": existing.lease_token,
                        "expires_at_ms": new_exp
                    }
                })),
            )
                .into_response(),
        );
    }
    let holder_kind = if sess.account_kind == "agent" {
        "agent"
    } else {
        "human"
    };
    match services
        .edit_lock
        .acquire_lease(
            &res_key,
            &sess.user_uid,
            holder_kind,
            DEFAULT_WB_LEASE_TTL_MS,
            now,
        )
        .await
    {
        Ok(lease) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({
                    "lease": {
                        "resource_key": lease.resource_key,
                        "holder_uid": lease.holder_uid,
                        "lease_token": lease.lease_token,
                        "expires_at_ms": lease.expires_at_ms
                    }
                })),
            )
                .into_response(),
        ),
        Err(e) => map_lease_err(e, &rid),
    }
}

async fn renew_workbook_lease(
    State(state): State<WebState>,
    Path((project_uid, workbook_uid)): Path<(String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<LeaseTokenReq>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        true,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    if let Err(e) = services
        .workbooks
        .get_workbook(project_uid, workbook_uid.clone())
        .await
    {
        return map_wb_err(e, &rid);
    }
    let res_key = workbook_resource_key(&workbook_uid);
    match services
        .edit_lock
        .renew_lease(
            &res_key,
            &body.lease_token,
            DEFAULT_WB_LEASE_TTL_MS,
            now_ms(),
        )
        .await
    {
        Ok(expires_at_ms) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({ "expires_at_ms": expires_at_ms })),
            )
                .into_response(),
        ),
        Err(e) => map_lease_err(e, &rid),
    }
}

async fn release_workbook_lease(
    State(state): State<WebState>,
    Path((project_uid, workbook_uid)): Path<(String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<LeaseTokenReq>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        true,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    if let Err(e) = services
        .workbooks
        .get_workbook(project_uid, workbook_uid.clone())
        .await
    {
        return map_wb_err(e, &rid);
    }
    let res_key = workbook_resource_key(&workbook_uid);
    match services
        .edit_lock
        .release_lease(&res_key, &body.lease_token)
        .await
    {
        Ok(()) => with_private_headers(
            (StatusCode::OK, Json(json!({ "released": true }))).into_response(),
        ),
        Err(e) => map_lease_err(e, &rid),
    }
}

async fn takeover_workbook_lease(
    State(state): State<WebState>,
    Path((project_uid, workbook_uid)): Path<(String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<TakeoverReq>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        true,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_admin = services
        .tables
        .is_project_admin(&project_uid, sess.user_id, &sess.user_uid)
        .await
        .unwrap_or(false);
    if !is_admin {
        return api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            "project admin required for takeover",
            rid,
        );
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    if let Err(e) = services
        .workbooks
        .get_workbook(project_uid, workbook_uid.clone())
        .await
    {
        return map_wb_err(e, &rid);
    }
    let res_key = workbook_resource_key(&workbook_uid);
    let holder_kind = if sess.account_kind == "agent" {
        "agent"
    } else {
        "human"
    };
    match services
        .edit_lock
        .admin_takeover(
            &res_key,
            &sess.user_uid,
            &sess.user_uid,
            holder_kind,
            &body.reason,
            DEFAULT_WB_LEASE_TTL_MS,
            now_ms(),
        )
        .await
    {
        Ok(receipt) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({
                    "previous_holder_uid": receipt.previous_holder_uid,
                    "lease": {
                        "resource_key": receipt.new_lease.resource_key,
                        "holder_uid": receipt.new_lease.holder_uid,
                        "lease_token": receipt.new_lease.lease_token,
                        "expires_at_ms": receipt.new_lease.expires_at_ms
                    }
                })),
            )
                .into_response(),
        ),
        Err(e) => map_lease_err(e, &rid),
    }
}

async fn patch_workbook_cells(
    State(state): State<WebState>,
    Path((project_uid, workbook_uid)): Path<(String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<PatchCellsReq>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        true,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    match services
        .workbooks
        .patch_cells(
            &services.edit_lock,
            project_uid,
            workbook_uid,
            sess.user_uid,
            body.lease_token,
            body.expected_version,
            body.patches,
            body.label,
            now_ms(),
        )
        .await
    {
        Ok(res) => {
            with_private_headers((StatusCode::OK, Json(json!({ "result": res }))).into_response())
        }
        Err(e) => map_wb_err(e, &rid),
    }
}

async fn list_workbook_versions(
    State(state): State<WebState>,
    Path((project_uid, workbook_uid)): Path<(String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        false,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    match services
        .workbooks
        .list_versions(project_uid, workbook_uid)
        .await
    {
        Ok(versions) => with_private_headers(
            (StatusCode::OK, Json(json!({ "versions": versions }))).into_response(),
        ),
        Err(e) => map_wb_err(e, &rid),
    }
}

async fn restore_workbook_version(
    State(state): State<WebState>,
    Path((project_uid, workbook_uid, version)): Path<(String, String, i64)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<RestoreVersionReq>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        true,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    match services
        .workbooks
        .restore_version(
            &services.edit_lock,
            project_uid,
            workbook_uid,
            version,
            sess.user_uid,
            body.lease_token,
            now_ms(),
        )
        .await
    {
        Ok(wb) => {
            with_private_headers((StatusCode::OK, Json(json!({ "workbook": wb }))).into_response())
        }
        Err(e) => map_wb_err(e, &rid),
    }
}

#[derive(Debug, Deserialize)]
struct AddSheetReq {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    tab_color: Option<String>,
    #[serde(default)]
    lease_token: Option<String>,
}

#[derive(Debug, Deserialize)]
struct DuplicateSheetReq {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    lease_token: Option<String>,
}

#[derive(Debug, Deserialize)]
struct UpdateSheetReq {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    hidden: Option<bool>,
    #[serde(default)]
    tab_color: Option<Option<String>>,
    #[serde(default)]
    lease_token: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ReorderSheetsReq {
    sheet_uids: Vec<String>,
    #[serde(default)]
    lease_token: Option<String>,
}

#[derive(Debug, Deserialize)]
struct DeleteSheetReq {
    #[serde(default)]
    lease_token: Option<String>,
}

async fn add_workbook_sheet(
    State(state): State<WebState>,
    Path((project_uid, workbook_uid)): Path<(String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<AddSheetReq>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        true,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    match services
        .workbooks
        .add_sheet(
            &services.edit_lock,
            project_uid,
            workbook_uid,
            body.name,
            body.tab_color,
            sess.user_uid,
            body.lease_token,
            now_ms(),
        )
        .await
    {
        Ok((wb, sheet)) => with_private_headers(
            (
                StatusCode::CREATED,
                Json(json!({ "workbook": wb, "sheet": sheet })),
            )
                .into_response(),
        ),
        Err(e) => map_wb_err(e, &rid),
    }
}

async fn duplicate_workbook_sheet(
    State(state): State<WebState>,
    Path((project_uid, workbook_uid, sheet_uid)): Path<(String, String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<DuplicateSheetReq>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        true,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    match services
        .workbooks
        .duplicate_sheet(
            &services.edit_lock,
            project_uid,
            workbook_uid,
            sheet_uid,
            body.name,
            sess.user_uid,
            body.lease_token,
            now_ms(),
        )
        .await
    {
        Ok((wb, sheet)) => with_private_headers(
            (
                StatusCode::CREATED,
                Json(json!({ "workbook": wb, "sheet": sheet })),
            )
                .into_response(),
        ),
        Err(e) => map_wb_err(e, &rid),
    }
}

async fn update_workbook_sheet(
    State(state): State<WebState>,
    Path((project_uid, workbook_uid, sheet_uid)): Path<(String, String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<UpdateSheetReq>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        true,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    match services
        .workbooks
        .update_sheet(
            &services.edit_lock,
            project_uid,
            workbook_uid,
            sheet_uid,
            body.name,
            body.hidden,
            body.tab_color,
            sess.user_uid,
            body.lease_token,
            now_ms(),
        )
        .await
    {
        Ok(wb) => {
            with_private_headers((StatusCode::OK, Json(json!({ "workbook": wb }))).into_response())
        }
        Err(e) => map_wb_err(e, &rid),
    }
}

async fn reorder_workbook_sheets(
    State(state): State<WebState>,
    Path((project_uid, workbook_uid)): Path<(String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<ReorderSheetsReq>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        true,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    match services
        .workbooks
        .reorder_sheets(
            &services.edit_lock,
            project_uid,
            workbook_uid,
            body.sheet_uids,
            sess.user_uid,
            body.lease_token,
            now_ms(),
        )
        .await
    {
        Ok(wb) => {
            with_private_headers((StatusCode::OK, Json(json!({ "workbook": wb }))).into_response())
        }
        Err(e) => map_wb_err(e, &rid),
    }
}

async fn preview_delete_workbook_sheet(
    State(state): State<WebState>,
    Path((project_uid, workbook_uid, sheet_uid)): Path<(String, String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        false,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    match services
        .workbooks
        .preview_delete_sheet(project_uid, workbook_uid, sheet_uid)
        .await
    {
        Ok(preview) => with_private_headers(
            (StatusCode::OK, Json(json!({ "preview": preview }))).into_response(),
        ),
        Err(e) => map_wb_err(e, &rid),
    }
}

async fn delete_workbook_sheet(
    State(state): State<WebState>,
    Path((project_uid, workbook_uid, sheet_uid)): Path<(String, String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<DeleteSheetReq>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        true,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    match services
        .workbooks
        .delete_sheet(
            &services.edit_lock,
            project_uid,
            workbook_uid,
            sheet_uid,
            sess.user_uid,
            body.lease_token,
            now_ms(),
        )
        .await
    {
        Ok(wb) => {
            with_private_headers((StatusCode::OK, Json(json!({ "workbook": wb }))).into_response())
        }
        Err(e) => map_wb_err(e, &rid),
    }
}

#[derive(Debug, Deserialize)]
struct EditOpReq {
    #[serde(default)]
    lease_token: Option<String>,
    #[serde(flatten)]
    op: WorkbookEditOp,
}

#[derive(Debug, Deserialize)]
struct UndoRedoReq {
    #[serde(default)]
    lease_token: Option<String>,
}

async fn run_workbook_edit_op(
    State(state): State<WebState>,
    Path((project_uid, workbook_uid)): Path<(String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<EditOpReq>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        true,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    match apply_edit_op(
        &services.pool,
        &services.workbooks,
        &services.edit_lock,
        project_uid,
        workbook_uid,
        sess.user_uid,
        body.lease_token,
        body.op,
        now_ms(),
    )
    .await
    {
        Ok(res) => {
            with_private_headers((StatusCode::OK, Json(json!({ "result": res }))).into_response())
        }
        Err(e) => map_wb_err(e, &rid),
    }
}

async fn undo_workbook_op(
    State(state): State<WebState>,
    Path((project_uid, workbook_uid)): Path<(String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<UndoRedoReq>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        true,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    match undo_or_redo(
        &services.pool,
        &services.workbooks,
        &services.edit_lock,
        project_uid,
        workbook_uid,
        sess.user_uid,
        body.lease_token,
        false,
        now_ms(),
    )
    .await
    {
        Ok(res) => {
            with_private_headers((StatusCode::OK, Json(json!({ "result": res }))).into_response())
        }
        Err(e) => map_wb_err(e, &rid),
    }
}

async fn redo_workbook_op(
    State(state): State<WebState>,
    Path((project_uid, workbook_uid)): Path<(String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<UndoRedoReq>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        true,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    match undo_or_redo(
        &services.pool,
        &services.workbooks,
        &services.edit_lock,
        project_uid,
        workbook_uid,
        sess.user_uid,
        body.lease_token,
        true,
        now_ms(),
    )
    .await
    {
        Ok(res) => {
            with_private_headers((StatusCode::OK, Json(json!({ "result": res }))).into_response())
        }
        Err(e) => map_wb_err(e, &rid),
    }
}

#[derive(Debug, Deserialize)]
struct UpdateSheetMetaReq {
    #[serde(default)]
    frozen_rows: Option<i64>,
    #[serde(default)]
    frozen_cols: Option<i64>,
    #[serde(default)]
    grid_meta: Option<serde_json::Value>,
    #[serde(default)]
    lease_token: Option<String>,
}

async fn update_workbook_sheet_meta(
    State(state): State<WebState>,
    Path((project_uid, workbook_uid, sheet_uid)): Path<(String, String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<UpdateSheetMetaReq>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        true,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    match services
        .workbooks
        .update_sheet_meta(
            &services.edit_lock,
            project_uid,
            workbook_uid,
            sheet_uid,
            body.frozen_rows,
            body.frozen_cols,
            body.grid_meta,
            sess.user_uid,
            body.lease_token,
            now_ms(),
        )
        .await
    {
        Ok(wb) => {
            with_private_headers((StatusCode::OK, Json(json!({ "workbook": wb }))).into_response())
        }
        Err(e) => map_wb_err(e, &rid),
    }
}

#[derive(Debug, Deserialize)]
struct UpsertNamedRangeBody {
    name: String,
    #[serde(default)]
    scope_sheet_uid: Option<String>,
    ref_expr: String,
    #[serde(default)]
    rename_from: Option<String>,
    #[serde(default)]
    lease_token: Option<String>,
}

#[derive(Debug, Deserialize)]
struct DeleteNamedRangeBody {
    name: String,
    #[serde(default)]
    scope_sheet_uid: Option<String>,
    #[serde(default)]
    lease_token: Option<String>,
}

#[derive(Debug, Deserialize)]
struct SetStructuredTablesBody {
    tables: Vec<CalcTableDef>,
    #[serde(default)]
    lease_token: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TraceCellQuery {
    sheet_uid: String,
    row: u32,
    col: u32,
}

async fn list_named_ranges(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, workbook_uid)): Path<(String, String)>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        false,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    match services
        .workbooks
        .list_named_ranges(project_uid, workbook_uid)
        .await
    {
        Ok(ranges) => with_private_headers(
            (StatusCode::OK, Json(json!({ "named_ranges": ranges }))).into_response(),
        ),
        Err(e) => map_wb_err(e, &rid),
    }
}

async fn upsert_named_range(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, workbook_uid)): Path<(String, String)>,
    Json(body): Json<UpsertNamedRangeBody>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        true,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    match services
        .workbooks
        .upsert_named_range(
            &services.edit_lock,
            project_uid,
            workbook_uid,
            body.name,
            body.scope_sheet_uid,
            body.ref_expr,
            body.rename_from,
            sess.user_uid,
            body.lease_token,
            now_ms(),
        )
        .await
    {
        Ok((wb, ranges)) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({ "workbook": wb, "named_ranges": ranges })),
            )
                .into_response(),
        ),
        Err(e) => map_wb_err(e, &rid),
    }
}

async fn delete_named_range(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, workbook_uid)): Path<(String, String)>,
    Json(body): Json<DeleteNamedRangeBody>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        true,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    match services
        .workbooks
        .delete_named_range(
            &services.edit_lock,
            project_uid,
            workbook_uid,
            body.name,
            body.scope_sheet_uid,
            sess.user_uid,
            body.lease_token,
            now_ms(),
        )
        .await
    {
        Ok((wb, ranges)) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({ "workbook": wb, "named_ranges": ranges })),
            )
                .into_response(),
        ),
        Err(e) => map_wb_err(e, &rid),
    }
}

async fn set_structured_tables(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, workbook_uid)): Path<(String, String)>,
    Json(body): Json<SetStructuredTablesBody>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        true,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    match services
        .workbooks
        .set_structured_tables(
            &services.edit_lock,
            project_uid,
            workbook_uid,
            body.tables,
            sess.user_uid,
            body.lease_token,
            now_ms(),
        )
        .await
    {
        Ok(wb) => {
            with_private_headers((StatusCode::OK, Json(json!({ "workbook": wb }))).into_response())
        }
        Err(e) => map_wb_err(e, &rid),
    }
}

async fn trace_workbook_cell(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, workbook_uid)): Path<(String, String)>,
    Query(q): Query<TraceCellQuery>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        false,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    match services
        .workbooks
        .trace_cell(project_uid, workbook_uid, q.sheet_uid, q.row, q.col)
        .await
    {
        Ok(trace) => with_private_headers((StatusCode::OK, Json(trace)).into_response()),
        Err(e) => map_wb_err(e, &rid),
    }
}

#[derive(Debug, Deserialize)]
struct UpsertChartBody {
    #[serde(default)]
    chart_uid: String,
    sheet_uid: String,
    chart_type: String,
    title: String,
    source_sheet_uid: String,
    category_range: String,
    value_range: String,
    #[serde(default)]
    lease_token: Option<String>,
}

#[derive(Debug, Deserialize)]
struct LeaseOnlyBody {
    #[serde(default)]
    lease_token: Option<String>,
}

#[derive(Debug, Deserialize)]
struct UpsertImageBody {
    #[serde(default)]
    image_uid: String,
    sheet_uid: String,
    anchor_cell: String,
    alt_text: String,
    #[serde(default)]
    file_uid: Option<String>,
    #[serde(default)]
    data_url: Option<String>,
    #[serde(default)]
    width: Option<u32>,
    #[serde(default)]
    height: Option<u32>,
    #[serde(default)]
    lease_token: Option<String>,
}

async fn list_workbook_charts(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, workbook_uid)): Path<(String, String)>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        false,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    match services
        .workbooks
        .list_charts(project_uid, workbook_uid)
        .await
    {
        Ok(charts) => with_private_headers(
            (StatusCode::OK, Json(json!({ "charts": charts }))).into_response(),
        ),
        Err(e) => map_wb_err(e, &rid),
    }
}

async fn upsert_workbook_chart(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, workbook_uid)): Path<(String, String)>,
    Json(body): Json<UpsertChartBody>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        true,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    let def = WorkbookChartDef {
        chart_uid: body.chart_uid,
        sheet_uid: body.sheet_uid,
        chart_type: body.chart_type,
        title: body.title,
        source_sheet_uid: body.source_sheet_uid,
        category_range: body.category_range,
        value_range: body.value_range,
    };
    match services
        .workbooks
        .upsert_chart(
            &services.edit_lock,
            project_uid,
            workbook_uid,
            def,
            sess.user_uid,
            body.lease_token,
            now_ms(),
        )
        .await
    {
        Ok((wb, charts)) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({ "workbook": wb, "charts": charts })),
            )
                .into_response(),
        ),
        Err(e) => map_wb_err(e, &rid),
    }
}

async fn delete_workbook_chart(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, workbook_uid, chart_uid)): Path<(String, String, String)>,
    body: Option<Json<LeaseOnlyBody>>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        true,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    let lease_token = body.and_then(|Json(b)| b.lease_token);
    match services
        .workbooks
        .delete_chart(
            &services.edit_lock,
            project_uid,
            workbook_uid,
            chart_uid,
            sess.user_uid,
            lease_token,
            now_ms(),
        )
        .await
    {
        Ok((wb, charts)) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({ "workbook": wb, "charts": charts })),
            )
                .into_response(),
        ),
        Err(e) => map_wb_err(e, &rid),
    }
}

async fn list_workbook_images(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, workbook_uid)): Path<(String, String)>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        false,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    match services
        .workbooks
        .list_images(project_uid, workbook_uid)
        .await
    {
        Ok(images) => with_private_headers(
            (StatusCode::OK, Json(json!({ "images": images }))).into_response(),
        ),
        Err(e) => map_wb_err(e, &rid),
    }
}

async fn upsert_workbook_image(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, workbook_uid)): Path<(String, String)>,
    Json(body): Json<UpsertImageBody>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        true,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    let img = WorkbookImageDef {
        image_uid: body.image_uid,
        sheet_uid: body.sheet_uid,
        anchor_cell: body.anchor_cell,
        alt_text: body.alt_text,
        file_uid: body.file_uid,
        data_url: body.data_url,
        width: body.width.unwrap_or(120).clamp(16, 1200),
        height: body.height.unwrap_or(120).clamp(16, 1200),
    };
    match services
        .workbooks
        .upsert_image(
            &services.edit_lock,
            project_uid,
            workbook_uid,
            img,
            sess.user_uid,
            body.lease_token,
            now_ms(),
        )
        .await
    {
        Ok((wb, images)) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({ "workbook": wb, "images": images })),
            )
                .into_response(),
        ),
        Err(e) => map_wb_err(e, &rid),
    }
}

async fn delete_workbook_image(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, workbook_uid, image_uid)): Path<(String, String, String)>,
    body: Option<Json<LeaseOnlyBody>>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        true,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    let lease_token = body.and_then(|Json(b)| b.lease_token);
    match services
        .workbooks
        .delete_image(
            &services.edit_lock,
            project_uid,
            workbook_uid,
            image_uid,
            sess.user_uid,
            lease_token,
            now_ms(),
        )
        .await
    {
        Ok((wb, images)) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({ "workbook": wb, "images": images })),
            )
                .into_response(),
        ),
        Err(e) => map_wb_err(e, &rid),
    }
}

#[derive(Debug, Deserialize)]
struct UpsertPivotBody {
    #[serde(default)]
    pivot_uid: String,
    sheet_uid: String,
    name: String,
    source_sheet_uid: String,
    source_range: String,
    row_field: String,
    value_fields: Vec<PivotValueFieldDef>,
    #[serde(default)]
    lease_token: Option<String>,
}

async fn list_workbook_pivots(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, workbook_uid)): Path<(String, String)>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        false,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    match services
        .workbooks
        .list_pivots(project_uid, workbook_uid)
        .await
    {
        Ok(pivots) => with_private_headers(
            (StatusCode::OK, Json(json!({ "pivots": pivots }))).into_response(),
        ),
        Err(e) => map_wb_err(e, &rid),
    }
}

async fn upsert_workbook_pivot(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, workbook_uid)): Path<(String, String)>,
    Json(body): Json<UpsertPivotBody>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        true,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    let def = WorkbookPivotDef {
        pivot_uid: body.pivot_uid,
        sheet_uid: body.sheet_uid,
        name: body.name,
        source_sheet_uid: body.source_sheet_uid,
        source_range: body.source_range,
        row_field: body.row_field,
        value_fields: body.value_fields,
    };
    match services
        .workbooks
        .upsert_pivot(
            &services.edit_lock,
            project_uid,
            workbook_uid,
            def,
            sess.user_uid,
            body.lease_token,
            now_ms(),
        )
        .await
    {
        Ok((wb, pivots)) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({ "workbook": wb, "pivots": pivots })),
            )
                .into_response(),
        ),
        Err(e) => map_wb_err(e, &rid),
    }
}

async fn delete_workbook_pivot(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, workbook_uid, pivot_uid)): Path<(String, String, String)>,
    body: Option<Json<LeaseOnlyBody>>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        true,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    let lease_token = body.and_then(|Json(b)| b.lease_token);
    match services
        .workbooks
        .delete_pivot(
            &services.edit_lock,
            project_uid,
            workbook_uid,
            pivot_uid,
            sess.user_uid,
            lease_token,
            now_ms(),
        )
        .await
    {
        Ok((wb, pivots)) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({ "workbook": wb, "pivots": pivots })),
            )
                .into_response(),
        ),
        Err(e) => map_wb_err(e, &rid),
    }
}

#[derive(Debug, Deserialize)]
struct PrintQuery {
    #[serde(default)]
    sheet_uid: Option<String>,
    #[serde(default)]
    print_area: Option<String>,
    #[serde(default)]
    rows_per_page: Option<usize>,
    #[serde(default)]
    locale: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AddTaskLinkBody {
    task_uid: String,
    #[serde(default)]
    sheet_uid: Option<String>,
    #[serde(default)]
    range_a1: Option<String>,
    #[serde(default)]
    lease_token: Option<String>,
}

#[derive(Debug, Deserialize)]
struct CreateDocRefBody {
    doc_uid: String,
    sheet_uid: String,
    range_a1: String,
    #[serde(default = "default_live_mode")]
    mode: String,
    #[serde(default)]
    lease_token: Option<String>,
}

fn default_live_mode() -> String {
    "live".to_owned()
}

#[derive(Debug, Deserialize)]
struct RangeCommentsQuery {
    sheet_uid: String,
}

#[derive(Debug, Deserialize)]
struct AddRangeCommentBody {
    sheet_uid: String,
    range_a1: String,
    body: String,
    #[serde(default)]
    lease_token: Option<String>,
}

async fn workbook_print_preview(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, workbook_uid)): Path<(String, String)>,
    Query(q): Query<PrintQuery>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        false,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    match workbook_print::build_print_preview(
        &services.pool,
        project_uid,
        workbook_uid,
        q.sheet_uid,
        q.print_area,
        q.rows_per_page,
        q.locale,
    )
    .await
    {
        Ok(preview) => with_private_headers((StatusCode::OK, Json(preview)).into_response()),
        Err(e) => map_wb_err(e, &rid),
    }
}

async fn workbook_export_pdf(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, workbook_uid)): Path<(String, String)>,
    Query(q): Query<PrintQuery>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        false,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    match workbook_print::export_workbook_pdf(
        &services.pool,
        project_uid,
        workbook_uid.clone(),
        q.sheet_uid,
        q.print_area,
        q.rows_per_page,
        q.locale,
    )
    .await
    {
        Ok((preview, bytes)) => {
            let resp = (
                StatusCode::OK,
                [
                    (
                        axum::http::header::CONTENT_TYPE,
                        "application/pdf".to_owned(),
                    ),
                    (
                        axum::http::header::CONTENT_DISPOSITION,
                        format!("attachment; filename=\"{workbook_uid}.pdf\""),
                    ),
                    (
                        axum::http::HeaderName::from_static("x-nookrel-page-count"),
                        preview.page_count.to_string(),
                    ),
                    (
                        axum::http::HeaderName::from_static("x-nookrel-locale"),
                        preview.locale,
                    ),
                ],
                bytes,
            )
                .into_response();
            with_private_headers(resp)
        }
        Err(e) => map_wb_err(e, &rid),
    }
}

async fn list_workbook_task_links(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, workbook_uid)): Path<(String, String)>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        false,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    match workbook_print::list_task_links(&services.pool, project_uid, workbook_uid).await {
        Ok(links) => with_private_headers(
            (StatusCode::OK, Json(json!({ "task_links": links }))).into_response(),
        ),
        Err(e) => map_wb_err(e, &rid),
    }
}

async fn add_workbook_task_link(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, workbook_uid)): Path<(String, String)>,
    Json(body): Json<AddTaskLinkBody>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        true,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    match workbook_print::add_task_link(
        &services.pool,
        &services.edit_lock,
        project_uid,
        workbook_uid,
        body.task_uid,
        body.sheet_uid,
        body.range_a1,
        sess.user_uid,
        body.lease_token,
        now_ms(),
    )
    .await
    {
        Ok(links) => with_private_headers(
            (StatusCode::CREATED, Json(json!({ "task_links": links }))).into_response(),
        ),
        Err(e) => map_wb_err(e, &rid),
    }
}

async fn list_workbook_doc_refs(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, workbook_uid)): Path<(String, String)>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    let (can_read, _, is_active) = services
        .tables
        .check_project_access(&project_uid, sess.user_id, &sess.user_uid)
        .await
        .unwrap_or((false, false, false));
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    let derivation_ok = if can_read && is_active {
        require_workbook_derivation_access(
            &services,
            &sess.user_uid,
            is_root_admin,
            &project_uid,
            &workbook_uid,
            &rid,
        )
        .await
        .is_ok()
    } else {
        false
    };
    let viewer_allowed = can_read && is_active && derivation_ok;
    match workbook_print::list_doc_range_refs(
        &services.pool,
        project_uid,
        workbook_uid,
        viewer_allowed,
    )
    .await
    {
        Ok(refs) => {
            let export_blocked = refs.iter().any(|r| r.blocked);
            with_private_headers(
                (
                    StatusCode::OK,
                    Json(json!({ "doc_refs": refs, "export_blocked": export_blocked })),
                )
                    .into_response(),
            )
        }
        Err(e) => map_wb_err(e, &rid),
    }
}

async fn create_workbook_doc_ref(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, workbook_uid)): Path<(String, String)>,
    Json(body): Json<CreateDocRefBody>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        true,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    match workbook_print::create_doc_range_ref(
        &services.pool,
        &services.edit_lock,
        project_uid,
        workbook_uid,
        body.doc_uid,
        body.sheet_uid,
        body.range_a1,
        body.mode,
        sess.user_uid,
        body.lease_token,
        now_ms(),
    )
    .await
    {
        Ok(rec) => with_private_headers(
            (StatusCode::CREATED, Json(json!({ "doc_ref": rec }))).into_response(),
        ),
        Err(e) => map_wb_err(e, &rid),
    }
}

async fn list_workbook_range_comments(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, workbook_uid)): Path<(String, String)>,
    Query(q): Query<RangeCommentsQuery>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        false,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    match workbook_print::list_range_comments(
        &services.pool,
        project_uid,
        workbook_uid,
        q.sheet_uid,
    )
    .await
    {
        Ok(comments) => with_private_headers(
            (StatusCode::OK, Json(json!({ "range_comments": comments }))).into_response(),
        ),
        Err(e) => map_wb_err(e, &rid),
    }
}

async fn add_workbook_range_comment(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, workbook_uid)): Path<(String, String)>,
    Json(body): Json<AddRangeCommentBody>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        true,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    match workbook_print::add_range_comment(
        &services.pool,
        &services.edit_lock,
        project_uid,
        workbook_uid,
        body.sheet_uid,
        body.range_a1,
        body.body,
        sess.user_uid,
        body.lease_token,
        now_ms(),
    )
    .await
    {
        Ok(comments) => with_private_headers(
            (
                StatusCode::CREATED,
                Json(json!({ "range_comments": comments })),
            )
                .into_response(),
        ),
        Err(e) => map_wb_err(e, &rid),
    }
}

#[derive(Debug, Deserialize)]
struct CsvPayloadBody {
    #[serde(default)]
    sheet_uid: Option<String>,
    /// Either raw UTF-8 text (`csv_text`) or base64-encoded bytes (`csv_base64`, used for GB18030 / UTF-8-BOM).
    #[serde(default)]
    csv_text: Option<String>,
    #[serde(default)]
    csv_base64: Option<String>,
    #[serde(default)]
    encoding: Option<String>,
    #[serde(default)]
    delimiter: Option<String>,
    #[serde(default)]
    lease_token: Option<String>,
}

#[derive(Debug, Deserialize)]
struct CsvExportQuery {
    #[serde(default)]
    sheet_uid: Option<String>,
    #[serde(default)]
    encoding: Option<String>,
    #[serde(default)]
    delimiter: Option<String>,
    #[serde(default)]
    safe_formulas: Option<bool>,
}

fn decode_csv_body_bytes(body: &CsvPayloadBody) -> Result<Vec<u8>, String> {
    if let Some(b64) = body.csv_base64.as_deref().filter(|s| !s.is_empty()) {
        use base64::Engine;
        base64::engine::general_purpose::STANDARD
            .decode(b64)
            .map_err(|e| format!("invalid base64: {e}"))
    } else if let Some(txt) = body.csv_text.as_deref() {
        Ok(txt.as_bytes().to_vec())
    } else {
        Err("csv_text or csv_base64 is required".to_owned())
    }
}

fn parse_delim_opt(s: Option<&str>) -> Option<u8> {
    match s {
        Some("tab" | "\\t" | "\t") => Some(b'\t'),
        Some(";") => Some(b';'),
        Some(",") => Some(b','),
        _ => None,
    }
}

async fn preview_workbook_csv(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, workbook_uid)): Path<(String, String)>,
    Json(body): Json<CsvPayloadBody>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        false,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    let bytes = match decode_csv_body_bytes(&body) {
        Ok(b) => b,
        Err(m) => return map_wb_err(WorkbookError::Validation(m), &rid),
    };
    let enc = CsvEncoding::parse_opt(body.encoding.as_deref());
    let delim = parse_delim_opt(body.delimiter.as_deref());
    match workbook_csv::preview_csv_bytes(&bytes, enc, delim, 25) {
        Ok(preview) => with_private_headers((StatusCode::OK, Json(preview)).into_response()),
        Err(e) => map_wb_err(e, &rid),
    }
}

async fn import_workbook_csv(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, workbook_uid)): Path<(String, String)>,
    Json(body): Json<CsvPayloadBody>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        true,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    let Some(sheet_uid) = body.sheet_uid.clone().filter(|s| !s.trim().is_empty()) else {
        return map_wb_err(
            WorkbookError::Validation("sheet_uid required".to_owned()),
            &rid,
        );
    };
    let bytes = match decode_csv_body_bytes(&body) {
        Ok(b) => b,
        Err(m) => return map_wb_err(WorkbookError::Validation(m), &rid),
    };
    let enc = CsvEncoding::parse_opt(body.encoding.as_deref());
    let delim = parse_delim_opt(body.delimiter.as_deref());
    match workbook_csv::import_csv_to_sheet(
        &services.pool,
        &services.workbooks,
        &services.edit_lock,
        project_uid,
        workbook_uid,
        sheet_uid,
        bytes,
        enc,
        delim,
        sess.user_uid,
        body.lease_token,
        now_ms(),
    )
    .await
    {
        Ok((wb, summary)) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({ "workbook": wb, "summary": summary })),
            )
                .into_response(),
        ),
        Err(e) => map_wb_err(e, &rid),
    }
}

async fn export_workbook_csv(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, workbook_uid)): Path<(String, String)>,
    Query(q): Query<CsvExportQuery>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        false,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    let enc = CsvEncoding::parse_opt(q.encoding.as_deref()).unwrap_or(CsvEncoding::Utf8Bom);
    let delim = parse_delim_opt(q.delimiter.as_deref()).unwrap_or(b',');
    let safe_formulas = q.safe_formulas.unwrap_or(true);
    match workbook_csv::export_sheet_csv(
        &services.pool,
        project_uid,
        workbook_uid.clone(),
        q.sheet_uid,
        enc,
        delim,
        safe_formulas,
    )
    .await
    {
        Ok((_sname, bytes)) => {
            let ct = match enc {
                CsvEncoding::Gb18030 => "text/csv; charset=gb18030",
                _ => "text/csv; charset=utf-8",
            };
            let resp = (
                StatusCode::OK,
                [
                    (axum::http::header::CONTENT_TYPE, ct.to_owned()),
                    (
                        axum::http::header::CONTENT_DISPOSITION,
                        format!("attachment; filename=\"{workbook_uid}.csv\""),
                    ),
                    (
                        axum::http::HeaderName::from_static("x-nookrel-csv-encoding"),
                        enc.as_str().to_owned(),
                    ),
                ],
                bytes,
            )
                .into_response();
            with_private_headers(resp)
        }
        Err(e) => map_wb_err(e, &rid),
    }
}

#[derive(Deserialize)]
struct XlsxInspectBody {
    xlsx_base64: String,
    #[serde(default)]
    max_entries: Option<usize>,
    #[serde(default)]
    max_xml_depth: Option<usize>,
}

async fn inspect_workbook_xlsx(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(project_uid): Path<String>,
    Json(body): Json<XlsxInspectBody>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        false,
        &rid,
    )
    .await
    {
        return r;
    }
    let mut limits = nookrel_adapters::workbook_xlsx_inspect::XlsxInspectLimits::default();
    if let Some(m) = body.max_entries {
        limits.max_entries = m.min(limits.max_entries);
    }
    if let Some(d) = body.max_xml_depth {
        limits.max_xml_depth = d.min(limits.max_xml_depth);
    }
    let b64_raw = body.xlsx_base64;
    let inspect_res = tokio::task::spawn_blocking(move || -> Result<_, WorkbookError> {
        use base64::Engine;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(b64_raw.trim())
            .map_err(|e| WorkbookError::Validation(format!("invalid xlsx_base64: {e}")))?;
        nookrel_adapters::workbook_xlsx_inspect::inspect_xlsx_bytes(&bytes, limits)
    })
    .await;
    match inspect_res {
        Ok(Ok(report)) => with_private_headers(
            (StatusCode::OK, Json(json!({ "report": report }))).into_response(),
        ),
        Ok(Err(e)) => map_wb_err(e, &rid),
        Err(e) => map_wb_err(
            WorkbookError::Validation(format!("xlsx inspect worker join failed: {e}")),
            &rid,
        ),
    }
}

#[derive(Deserialize)]
struct XlsxImportBody {
    #[serde(default)]
    name: Option<String>,
    xlsx_base64: String,
}

async fn import_workbook_xlsx(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(project_uid): Path<String>,
    Json(body): Json<XlsxImportBody>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        true,
        &rid,
    )
    .await
    {
        return r;
    }
    let b64_raw = body.xlsx_base64;
    let decoded = tokio::task::spawn_blocking(move || {
        use base64::Engine;
        base64::engine::general_purpose::STANDARD.decode(b64_raw.trim())
    })
    .await;
    let bytes = match decoded {
        Ok(Ok(b)) => b,
        Ok(Err(e)) => {
            return map_wb_err(
                WorkbookError::Validation(format!("invalid xlsx_base64: {e}")),
                &rid,
            );
        }
        Err(e) => {
            return map_wb_err(
                WorkbookError::Validation(format!("xlsx decode worker join failed: {e}")),
                &rid,
            );
        }
    };
    let wb_name = body
        .name
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Imported XLSX".to_owned());
    match nookrel_adapters::workbook_xlsx_io::import_xlsx_workbook(
        &services.pool,
        &services.workbooks,
        project_uid,
        wb_name,
        bytes,
        sess.user_uid,
        now_ms(),
    )
    .await
    {
        Ok(res) => with_private_headers((StatusCode::CREATED, Json(res)).into_response()),
        Err(e) => map_wb_err(e, &rid),
    }
}

async fn export_workbook_xlsx(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, workbook_uid)): Path<(String, String)>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        false,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    match nookrel_adapters::workbook_xlsx_io::export_workbook_xlsx(
        &services.pool,
        project_uid,
        workbook_uid.clone(),
    )
    .await
    {
        Ok((_name, bytes)) => {
            let resp = (
                StatusCode::OK,
                [
                    (
                        axum::http::header::CONTENT_TYPE,
                        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
                            .to_owned(),
                    ),
                    (
                        axum::http::header::CONTENT_DISPOSITION,
                        format!("attachment; filename=\"{workbook_uid}.xlsx\""),
                    ),
                ],
                bytes,
            )
                .into_response();
            with_private_headers(resp)
        }
        Err(e) => map_wb_err(e, &rid),
    }
}

#[derive(Deserialize)]
struct EnqueueWorkbookJobBody {
    job_kind: String,
    #[serde(default)]
    source_version: Option<i64>,
    #[serde(default)]
    lease_token: Option<String>,
    #[serde(default)]
    sheet_uid: Option<String>,
    #[serde(default)]
    print_area: Option<String>,
    #[serde(default)]
    locale: Option<String>,
    #[serde(default)]
    idempotency_key: Option<String>,
    #[serde(default)]
    delay_ms: Option<i64>,
}

async fn enqueue_workbook_job(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, workbook_uid)): Path<(String, String)>,
    Json(body): Json<EnqueueWorkbookJobBody>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    let needs_write = body.job_kind == "recalc";
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        needs_write,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    let payload = nookrel_adapters::workbook_jobs::WorkbookJobPayload {
        project_uid,
        workbook_uid,
        job_kind: body.job_kind,
        source_version: body.source_version.unwrap_or(0),
        actor_uid: sess.user_uid,
        lease_token: body.lease_token,
        sheet_uid: body.sheet_uid,
        print_area: body.print_area,
        locale: body.locale,
        idempotency_key: body.idempotency_key,
    };
    match services
        .workbook_jobs
        .enqueue_job(payload, body.delay_ms.unwrap_or(0))
        .await
    {
        Ok(job) => with_private_headers(
            (StatusCode::ACCEPTED, Json(json!({ "job": job }))).into_response(),
        ),
        Err(e) => map_wb_err(e, &rid),
    }
}

async fn get_workbook_job(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, workbook_uid, job_id)): Path<(String, String, String)>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        false,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    match services
        .workbook_jobs
        .get_job_status(&workbook_uid, &job_id)
        .await
    {
        Ok(job) => {
            with_private_headers((StatusCode::OK, Json(json!({ "job": job }))).into_response())
        }
        Err(e) => map_wb_err(e, &rid),
    }
}

async fn download_workbook_job_artifact(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path((project_uid, workbook_uid, job_id)): Path<(String, String, String)>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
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
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = require_project_access(
        &services,
        &project_uid,
        sess.user_id,
        &sess.user_uid,
        false,
        &rid,
    )
    .await
    {
        return r;
    }
    let is_root_admin = services
        .search_index
        .is_root_admin(&sess.user_uid)
        .await
        .unwrap_or(false);
    if let Err(r) = require_workbook_derivation_access(
        &services,
        &sess.user_uid,
        is_root_admin,
        &project_uid,
        &workbook_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    match services
        .workbook_jobs
        .read_job_artifact(&workbook_uid, &job_id)
        .await
    {
        Ok((ext, bytes)) => {
            let ct = if ext == "pdf" {
                "application/pdf"
            } else {
                "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
            };
            let resp = (
                StatusCode::OK,
                [
                    (axum::http::header::CONTENT_TYPE, ct.to_owned()),
                    (
                        axum::http::header::CONTENT_DISPOSITION,
                        format!("attachment; filename=\"{workbook_uid}-{job_id}.{ext}\""),
                    ),
                ],
                bytes,
            )
                .into_response();
            with_private_headers(resp)
        }
        Err(e) => map_wb_err(e, &rid),
    }
}

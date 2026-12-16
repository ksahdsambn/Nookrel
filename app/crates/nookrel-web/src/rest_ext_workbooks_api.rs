//! External Agent REST API v1 — Headless Workbook Operations Routes (T133, PRD §8.2 & §11.2#9a).
//!
//! 100% headless (ZERO browser/web session required) and delegates to the shared
//! channel-agnostic `ExternalOpsService` so T138 Remote MCP reuses the exact same
//! `workbooks` category grant, approval/preauth write governance, optimistic version
//! conflict checks, `WorkbookJobService` recalculation, readback verification, and
//! OOXML/calamine-verified XLSX/PDF export.

use crate::WebState;
use crate::rest_ext_api::{
    RawCursorQuery, ext_error_response, ext_json_response, header_opt, parse_optional_limit,
    require_rest_agent,
};
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::{get, post};
use nookrel_adapters::external_ops::{
    ExtAppendRowsInput, ExtCreateSheetInput, ExtCreateWorkbookInput, ExtExportWorkbookInput,
    ExtFormatRangeInput, ExtReadRangeInput, ExtRecalcWorkbookInput, ExtSaveVersionInput,
    ExtSetFormulasInput, ExtVerifyWorkbookInput, ExtWriteRangeInput, ExternalOpsError,
};
use serde_json::json;

pub fn rest_ext_workbooks_routes() -> Router<WebState> {
    Router::new()
        .route(
            "/api/v1/ext/projects/{project_uid}/workbooks",
            get(ext_list_workbooks).post(ext_create_workbook),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/workbooks/{wb_uid}/sheets",
            get(ext_list_workbook_sheets).post(ext_create_workbook_sheet),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/workbooks/{wb_uid}/ranges/read",
            post(ext_read_workbook_range),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/workbooks/{wb_uid}/ranges/write",
            post(ext_write_workbook_range),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/workbooks/{wb_uid}/ranges/append",
            post(ext_append_workbook_rows),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/workbooks/{wb_uid}/ranges/format",
            post(ext_format_workbook_range),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/workbooks/{wb_uid}/ranges/formula",
            post(ext_set_workbook_formulas),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/workbooks/{wb_uid}/recalc",
            post(ext_recalc_workbook),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/workbooks/{wb_uid}/verify",
            post(ext_verify_workbook_readback),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/workbooks/{wb_uid}/versions",
            get(ext_list_workbook_versions).post(ext_save_workbook_version),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/workbooks/{wb_uid}/export",
            post(ext_export_workbook),
        )
}

async fn ext_list_workbooks(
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
        .list_workbooks(&auth.caller, &project_uid, query.cursor.as_deref(), limit)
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

async fn ext_create_workbook(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path(project_uid): Path<String>,
    body_bytes: Bytes,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let mut input: ExtCreateWorkbookInput = match serde_json::from_slice(&body_bytes) {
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
        .create_workbook(&auth.caller, &auth.request_id, &project_uid, input, None)
        .await
    {
        Ok(workbook) => {
            ext_json_response(StatusCode::CREATED, &json!({ "workbook": workbook }), &auth)
        }
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_list_workbook_sheets(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, wb_uid)): Path<(String, String)>,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    match services
        .external_ops
        .list_workbook_sheets(&auth.caller, &project_uid, &wb_uid)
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

async fn ext_create_workbook_sheet(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, wb_uid)): Path<(String, String)>,
    body_bytes: Bytes,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let mut input: ExtCreateSheetInput = if body_bytes.is_empty() {
        ExtCreateSheetInput::default()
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
    if input.approval_uid.is_none() {
        input.approval_uid = header_opt(&headers, "x-nookrel-approval-uid");
    }
    if input.preauth_uid.is_none() {
        input.preauth_uid = header_opt(&headers, "x-nookrel-preauth-uid");
    }
    match services
        .external_ops
        .create_workbook_sheet(
            &auth.caller,
            &auth.request_id,
            &project_uid,
            &wb_uid,
            input,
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

async fn ext_read_workbook_range(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, wb_uid)): Path<(String, String)>,
    body_bytes: Bytes,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let input: ExtReadRangeInput = match serde_json::from_slice(&body_bytes) {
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
        .read_workbook_range(&auth.caller, &project_uid, &wb_uid, input)
        .await
    {
        Ok(range) => ext_json_response(StatusCode::OK, &json!({ "range": range }), &auth),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_write_workbook_range(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, wb_uid)): Path<(String, String)>,
    body_bytes: Bytes,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let mut input: ExtWriteRangeInput = match serde_json::from_slice(&body_bytes) {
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
        .write_workbook_range(
            &auth.caller,
            &auth.request_id,
            &project_uid,
            &wb_uid,
            input,
            None,
        )
        .await
    {
        Ok(mutation) => ext_json_response(StatusCode::OK, &json!({ "mutation": mutation }), &auth),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_append_workbook_rows(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, wb_uid)): Path<(String, String)>,
    body_bytes: Bytes,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let mut input: ExtAppendRowsInput = match serde_json::from_slice(&body_bytes) {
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
        .append_workbook_rows(
            &auth.caller,
            &auth.request_id,
            &project_uid,
            &wb_uid,
            input,
            None,
        )
        .await
    {
        Ok(append) => ext_json_response(StatusCode::OK, &json!({ "append": append }), &auth),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_format_workbook_range(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, wb_uid)): Path<(String, String)>,
    body_bytes: Bytes,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let mut input: ExtFormatRangeInput = match serde_json::from_slice(&body_bytes) {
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
        .format_workbook_range(
            &auth.caller,
            &auth.request_id,
            &project_uid,
            &wb_uid,
            input,
            None,
        )
        .await
    {
        Ok(mutation) => ext_json_response(StatusCode::OK, &json!({ "mutation": mutation }), &auth),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_set_workbook_formulas(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, wb_uid)): Path<(String, String)>,
    body_bytes: Bytes,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let mut input: ExtSetFormulasInput = match serde_json::from_slice(&body_bytes) {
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
        .set_workbook_formulas(
            &auth.caller,
            &auth.request_id,
            &project_uid,
            &wb_uid,
            input,
            None,
        )
        .await
    {
        Ok(mutation) => ext_json_response(StatusCode::OK, &json!({ "mutation": mutation }), &auth),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_recalc_workbook(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, wb_uid)): Path<(String, String)>,
    body_bytes: Bytes,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let mut input: ExtRecalcWorkbookInput = if body_bytes.is_empty() {
        ExtRecalcWorkbookInput::default()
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
    if input.approval_uid.is_none() {
        input.approval_uid = header_opt(&headers, "x-nookrel-approval-uid");
    }
    if input.preauth_uid.is_none() {
        input.preauth_uid = header_opt(&headers, "x-nookrel-preauth-uid");
    }
    match services
        .external_ops
        .recalc_workbook(
            &auth.caller,
            &auth.request_id,
            &project_uid,
            &wb_uid,
            input,
            None,
        )
        .await
    {
        Ok(recalc) => ext_json_response(StatusCode::OK, &json!({ "recalc": recalc }), &auth),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_verify_workbook_readback(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, wb_uid)): Path<(String, String)>,
    body_bytes: Bytes,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let input: ExtVerifyWorkbookInput = if body_bytes.is_empty() {
        ExtVerifyWorkbookInput::default()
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
        .verify_workbook_readback(&auth.caller, &project_uid, &wb_uid, input)
        .await
    {
        Ok(verification) => ext_json_response(
            StatusCode::OK,
            &json!({ "verification": verification }),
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

async fn ext_list_workbook_versions(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, wb_uid)): Path<(String, String)>,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    match services
        .external_ops
        .list_workbook_versions(&auth.caller, &project_uid, &wb_uid)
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

async fn ext_save_workbook_version(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, wb_uid)): Path<(String, String)>,
    body_bytes: Bytes,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let mut input: ExtSaveVersionInput = if body_bytes.is_empty() {
        ExtSaveVersionInput::default()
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
    if input.approval_uid.is_none() {
        input.approval_uid = header_opt(&headers, "x-nookrel-approval-uid");
    }
    if input.preauth_uid.is_none() {
        input.preauth_uid = header_opt(&headers, "x-nookrel-preauth-uid");
    }
    match services
        .external_ops
        .save_workbook_version(
            &auth.caller,
            &auth.request_id,
            &project_uid,
            &wb_uid,
            input,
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

async fn ext_export_workbook(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, wb_uid)): Path<(String, String)>,
    body_bytes: Bytes,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let input: ExtExportWorkbookInput = if body_bytes.is_empty() {
        ExtExportWorkbookInput {
            format: "xlsx".to_owned(),
            sheet_uid: None,
            print_area: None,
            locale: None,
        }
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
        .export_workbook(
            &auth.caller,
            &auth.request_id,
            &project_uid,
            &wb_uid,
            input,
            None,
        )
        .await
    {
        Ok(export) => ext_json_response(StatusCode::OK, &json!({ "export": export }), &auth),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

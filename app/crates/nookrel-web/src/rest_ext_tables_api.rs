//! External Agent REST API v1 — Structured Tables Routes (T132, PRD §7.1 & §11.2#8a).
//!
//! Delegates 100% to the shared channel-agnostic `ExternalOpsService` so REST and
//! Remote MCP share identical category grants (`table_schema` / `table_records` /
//! `allow_export`), `FieldAccessChannel::Agent` sensitive-column redaction parity,
//! approval/preauth write governance, stable-ID record mutations, and formula validation.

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
use axum::routing::{get, patch, post, put};
use nookrel_adapters::external_ops::{
    ExtAggregateRecordsInput, ExtBatchMutateRecordsInput, ExtCreateRelationInput,
    ExtCreateTableFieldInput, ExtCreateTableInput, ExtCreateTableViewInput,
    ExtFormulaValidateInput, ExtQueryRecordsInput, ExtRunAutofillInput, ExtSetFieldFormulaInput,
    ExtUpdateTableFieldInput, ExternalOpsError,
};
use serde::Deserialize;
use serde_json::json;

pub fn rest_ext_tables_routes() -> Router<WebState> {
    Router::new()
        .route(
            "/api/v1/ext/projects/{project_uid}/tables",
            get(ext_list_tables).post(ext_create_table),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/tables/{table_uid}",
            get(ext_get_table_schema),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/fields",
            post(ext_create_table_field),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/fields/{field_uid}",
            patch(ext_update_table_field),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/relations",
            post(ext_create_table_relation),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/formulas/validate",
            post(ext_validate_table_formula),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/fields/{field_uid}/formula",
            put(ext_set_table_field_formula),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/views",
            get(ext_list_table_views).post(ext_create_table_view),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/records/query",
            post(ext_query_table_records),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/records/aggregate",
            post(ext_aggregate_table_records),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/records/batch",
            post(ext_batch_mutate_table_records),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/fields/{field_uid}/autofill/run",
            post(ext_run_table_autofill),
        )
        .route(
            "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/export",
            get(ext_export_table),
        )
}

#[derive(Debug, Default, Deserialize)]
struct RawExportQuery {
    #[serde(default)]
    format: Option<String>,
}

async fn ext_list_tables(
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
        .list_tables(&auth.caller, &project_uid, query.cursor.as_deref(), limit)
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

async fn ext_create_table(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path(project_uid): Path<String>,
    body_bytes: Bytes,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let mut input: ExtCreateTableInput = match serde_json::from_slice(&body_bytes) {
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
        .create_table(&auth.caller, &auth.request_id, &project_uid, input, None)
        .await
    {
        Ok(table) => ext_json_response(StatusCode::CREATED, &json!({ "table": table }), &auth),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_get_table_schema(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, table_uid)): Path<(String, String)>,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    match services
        .external_ops
        .get_table_schema(&auth.caller, &project_uid, &table_uid)
        .await
    {
        Ok(table) => ext_json_response(StatusCode::OK, &json!({ "table": table }), &auth),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_create_table_field(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, table_uid)): Path<(String, String)>,
    body_bytes: Bytes,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let mut input: ExtCreateTableFieldInput = match serde_json::from_slice(&body_bytes) {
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
        .create_table_field(
            &auth.caller,
            &auth.request_id,
            &project_uid,
            &table_uid,
            input,
            None,
        )
        .await
    {
        Ok((field, schema_version)) => ext_json_response(
            StatusCode::CREATED,
            &json!({ "field": field, "schema_version": schema_version }),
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

async fn ext_update_table_field(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, table_uid, field_uid)): Path<(String, String, String)>,
    body_bytes: Bytes,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let mut input: ExtUpdateTableFieldInput = match serde_json::from_slice(&body_bytes) {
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
        .update_table_field(
            &auth.caller,
            &auth.request_id,
            &project_uid,
            &table_uid,
            &field_uid,
            input,
            None,
        )
        .await
    {
        Ok((field, schema_version)) => ext_json_response(
            StatusCode::OK,
            &json!({ "field": field, "schema_version": schema_version }),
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

async fn ext_create_table_relation(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, table_uid)): Path<(String, String)>,
    body_bytes: Bytes,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let mut input: ExtCreateRelationInput = match serde_json::from_slice(&body_bytes) {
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
        .create_table_relation(
            &auth.caller,
            &auth.request_id,
            &project_uid,
            &table_uid,
            input,
            None,
        )
        .await
    {
        Ok(relation) => {
            ext_json_response(StatusCode::CREATED, &json!({ "relation": relation }), &auth)
        }
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_validate_table_formula(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, table_uid)): Path<(String, String)>,
    body_bytes: Bytes,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let input: ExtFormulaValidateInput = match serde_json::from_slice(&body_bytes) {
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
        .validate_table_formula(&auth.caller, &project_uid, &table_uid, input)
        .await
    {
        Ok(validation) => {
            ext_json_response(StatusCode::OK, &json!({ "validation": validation }), &auth)
        }
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_set_table_field_formula(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, table_uid, field_uid)): Path<(String, String, String)>,
    body_bytes: Bytes,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let mut input: ExtSetFieldFormulaInput = match serde_json::from_slice(&body_bytes) {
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
        .set_table_field_formula(
            &auth.caller,
            &auth.request_id,
            &project_uid,
            &table_uid,
            &field_uid,
            input,
            None,
        )
        .await
    {
        Ok(validation) => {
            ext_json_response(StatusCode::OK, &json!({ "validation": validation }), &auth)
        }
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_list_table_views(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, table_uid)): Path<(String, String)>,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    match services
        .external_ops
        .list_table_views(&auth.caller, &project_uid, &table_uid)
        .await
    {
        Ok(views) => ext_json_response(StatusCode::OK, &json!({ "views": views }), &auth),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_create_table_view(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, table_uid)): Path<(String, String)>,
    body_bytes: Bytes,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let mut input: ExtCreateTableViewInput = match serde_json::from_slice(&body_bytes) {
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
        .create_table_view(
            &auth.caller,
            &auth.request_id,
            &project_uid,
            &table_uid,
            input,
            None,
        )
        .await
    {
        Ok(view) => ext_json_response(StatusCode::CREATED, &json!({ "view": view }), &auth),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_query_table_records(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, table_uid)): Path<(String, String)>,
    body_bytes: Bytes,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let input: ExtQueryRecordsInput = if body_bytes.is_empty() {
        ExtQueryRecordsInput::default()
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
        .query_table_records(&auth.caller, &project_uid, &table_uid, input)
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

async fn ext_aggregate_table_records(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, table_uid)): Path<(String, String)>,
    body_bytes: Bytes,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let input: ExtAggregateRecordsInput = if body_bytes.is_empty() {
        ExtAggregateRecordsInput::default()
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
        .aggregate_table_records(&auth.caller, &project_uid, &table_uid, input)
        .await
    {
        Ok(aggregate) => {
            ext_json_response(StatusCode::OK, &json!({ "aggregate": aggregate }), &auth)
        }
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_batch_mutate_table_records(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, table_uid)): Path<(String, String)>,
    body_bytes: Bytes,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let mut input: ExtBatchMutateRecordsInput = match serde_json::from_slice(&body_bytes) {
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
        .batch_mutate_table_records(
            &auth.caller,
            &auth.request_id,
            &project_uid,
            &table_uid,
            input,
            None,
        )
        .await
    {
        Ok(batch) => ext_json_response(StatusCode::OK, &json!({ "batch": batch }), &auth),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_run_table_autofill(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, table_uid, field_uid)): Path<(String, String, String)>,
    body_bytes: Bytes,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let mut input: ExtRunAutofillInput = if body_bytes.is_empty() {
        ExtRunAutofillInput::default()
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
    // External REST v1 NEVER allows caller-supplied mock autofill outputs.
    input.mock_outputs.clear();
    match services
        .external_ops
        .run_table_autofill(
            &auth.caller,
            &auth.request_id,
            &project_uid,
            &table_uid,
            &field_uid,
            input,
            None,
        )
        .await
    {
        Ok(autofill) => ext_json_response(StatusCode::OK, &json!({ "autofill": autofill }), &auth),
        Err(e) => ext_error_response(
            e,
            auth.caller.effective_locale,
            &auth.request_id,
            Some(auth.rate_limit),
        ),
    }
}

async fn ext_export_table(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((project_uid, table_uid)): Path<(String, String)>,
    Query(query): Query<RawExportQuery>,
) -> Response {
    let (services, auth) = match require_rest_agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let format = query
        .format
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("csv");
    match services
        .external_ops
        .export_table(
            &auth.caller,
            &auth.request_id,
            &project_uid,
            &table_uid,
            format,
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

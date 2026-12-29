//! Structured Data Tables HTTP API (T059–T060+).

use crate::auth_api::{
    AppServices, api_err, now_ms, request_id, require_active_session, require_services,
};
use crate::{WebState, with_private_headers};
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{Extensions, HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post};
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use nookrel_adapters::edit_lock::EditLockError;
use nookrel_adapters::scope_guard::OperationMode;
use nookrel_adapters::table_fields::{
    ConversionFailureMode, FieldAccessChannel, SubjectKind, can_access_field,
    extract_sensitive_policy,
};
use nookrel_adapters::table_formula::{FormulaError, FormulaService, FormulaUnprocessableError};
use nookrel_adapters::table_relations::{CreateRelationFieldInput, RelationError};
use nookrel_adapters::table_views::{
    ActorContext, BatchPreviewRequest, CalendarQueryInput, CalendarRescheduleInput,
    CreateViewInput, FilterGroup, MoveKanbanCardInput, RecordQueryInput, RetryFailedBatchInput,
    SubmitFormInput, TableViewError, UpdateViewInput,
};
use nookrel_adapters::tables::{
    BatchRecordOp, CreateFieldInput, TableError, UpdateFieldInput, table_record_resource_key,
    table_schema_resource_key,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};

const DEFAULT_TABLE_LEASE_TTL_MS: i64 = 120_000;

pub fn table_routes() -> Router<WebState> {
    Router::new()
        .route(
            "/api/v1/projects/{project_uid}/tables",
            get(list_tables).post(create_table),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}",
            get(get_table).patch(rename_table).delete(delete_table),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/duplicate-structure",
            post(duplicate_structure),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/stats",
            get(storage_stats),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/grid-layout",
            get(get_grid_layout).put(put_grid_layout),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/views",
            get(list_views).post(create_view),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/views/kanban/query",
            post(query_kanban_view),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/views/kanban/move",
            post(move_kanban_card),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/views/calendar/query",
            post(query_calendar_view),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/views/calendar/reschedule",
            post(reschedule_calendar_record),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/views/gallery",
            get(query_gallery_view),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/views/{view_uid}",
            patch(update_view).delete(delete_view),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/views/{view_uid}/form",
            get(get_form_view_schema),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/views/{view_uid}/form/submit",
            post(submit_form_view),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/views/{view_uid}/duplicate",
            post(duplicate_view),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/views/{view_uid}/default",
            post(set_default_view),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/views/{view_uid}/favorite",
            post(toggle_favorite_view),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/reference-candidates",
            get(list_reference_candidates),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/leases",
            get(list_leases),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/schema-lease",
            post(acquire_schema_lease),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/schema-lease/renew",
            post(renew_schema_lease),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/schema-lease/release",
            post(release_schema_lease),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/schema-lease/takeover",
            post(takeover_schema_lease),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/relations",
            post(create_relation_field),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/formulas/catalog",
            get(get_formula_catalog),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/formulas/validate",
            post(validate_formula),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/formulas/recalc",
            post(recalc_formulas),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/fields/{field_uid}/formula",
            get(get_field_formula).put(put_field_formula),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/fields",
            post(add_field),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/fields/reorder",
            post(reorder_fields),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/fields/{field_uid}",
            patch(update_field).delete(delete_field),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/fields/{field_uid}/set-primary",
            post(set_primary_field),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/fields/{field_uid}/convert-preview",
            post(preview_field_type_conversion),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/fields/{field_uid}/convert",
            post(commit_field_type_conversion),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/fields/{field_uid}/dependencies",
            get(list_field_dependencies).post(register_field_dependency),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/fields/{field_uid}/delete-preview",
            get(preview_delete_field),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/fields/{field_uid}/aggregate",
            get(aggregate_currency_field),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/fields/{field_uid}/options/{option_id}",
            patch(rename_select_option),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/fields/{field_uid}/options/{option_id}/impact",
            get(preview_select_option_impact),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/fields/{field_uid}/options/{option_id}/delete",
            post(delete_or_merge_select_option),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/records",
            get(list_records).post(create_record),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/records/channel-view",
            get(list_records_channel_view),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/records/query",
            post(query_records),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/records/batch",
            post(batch_records).layer(DefaultBodyLimit::max(5 * 1024 * 1024)),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/batch-jobs/preview",
            post(preview_batch_update),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/batch-jobs/{job_uid}",
            get(get_batch_job),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/batch-jobs/{job_uid}/commit",
            post(commit_batch_update),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/batch-jobs/{job_uid}/errors.csv",
            get(export_batch_errors_csv),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/batch-jobs/{job_uid}/retry-failed",
            post(retry_failed_batch_items),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/records/reorder",
            post(reorder_records),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/records/{record_uid}",
            get(get_record_detail)
                .patch(update_record)
                .delete(delete_record),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/records/{record_uid}/restore",
            post(restore_record),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/records/{record_uid}/computed-state",
            get(get_record_computed_state),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/records/{record_uid}/relations/{field_uid}",
            get(list_record_relations)
                .put(set_record_relations)
                .delete(unlink_record_relations),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/records/{record_uid}/comments",
            post(add_record_comment),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/records/{record_uid}/attachments",
            post(attach_file_to_record),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/records/{record_uid}/task-links",
            post(link_task_to_record),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/records/{record_uid}/task-links/{task_uid}",
            delete(unlink_task_from_record),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/records/{record_uid}/lease",
            post(acquire_record_lease),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/records/{record_uid}/lease/renew",
            post(renew_record_lease),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/records/{record_uid}/lease/release",
            post(release_record_lease),
        )
        .route(
            "/api/v1/projects/{project_uid}/tables/{table_uid}/records/{record_uid}/lease/takeover",
            post(takeover_record_lease),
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

#[allow(clippy::too_many_arguments)]
async fn require_field_view_access(
    services: &AppServices,
    project_uid: &str,
    table_uid: &str,
    field_uid: &str,
    user_id: i64,
    user_uid: &str,
    account_kind: &str,
    rid: &str,
) -> Result<(), Response> {
    let table = services
        .tables
        .get_table(project_uid, table_uid)
        .await
        .map_err(|e| map_table_err(e, rid))?;
    if let Some(field) = table.fields.iter().find(|f| f.field_uid == field_uid) {
        let is_agent = account_kind == "agent";
        let view_ctx = services
            .tables
            .resolve_field_access_context(
                project_uid,
                user_id,
                user_uid,
                if is_agent {
                    SubjectKind::Agent
                } else {
                    SubjectKind::Human
                },
                if is_agent {
                    FieldAccessChannel::Agent
                } else {
                    FieldAccessChannel::View
                },
            )
            .await
            .map_err(|e| map_table_err(e, rid))?;
        if !can_access_field(field, &view_ctx) {
            return Err(map_table_err(
                TableError::Forbidden("tables.sensitive.forbidden".to_owned()),
                rid,
            ));
        }
    }
    Ok(())
}

async fn require_sensitive_field_admin(
    services: &AppServices,
    project_uid: &str,
    table_uid: &str,
    field_uid: &str,
    user_id: i64,
    user_uid: &str,
    rid: &str,
) -> Result<(), Response> {
    let table = services
        .tables
        .get_table(project_uid, table_uid)
        .await
        .map_err(|e| map_table_err(e, rid))?;
    if let Some(field) = table.fields.iter().find(|f| f.field_uid == field_uid)
        && extract_sensitive_policy(field).enabled
    {
        let is_adm = services
            .tables
            .is_project_admin(project_uid, user_id, user_uid)
            .await
            .unwrap_or(false);
        if !is_adm {
            return Err(map_table_err(
                TableError::Forbidden("tables.sensitive.policy_admin_only".to_owned()),
                rid,
            ));
        }
    }
    Ok(())
}

fn map_table_err(err: TableError, rid: &str) -> Response {
    match err {
        TableError::NotFound(msg) => api_err(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "ui.state.not_found",
            msg,
            rid.to_owned(),
        ),
        TableError::Validation(msg) => {
            let base = msg.split(':').next().unwrap_or(msg.as_str());
            let msg_id = match base {
                "table.name.invalid" => "table.name.invalid",
                "table.description.invalid" => "table.description.invalid",
                "table.field.name_invalid" => "table.field.name_invalid",
                "table.field.invalid_type" => "table.field.invalid_type",
                "table.cursor.invalid" => "table.cursor.invalid",
                "table.batch.empty" => "table.batch.empty",
                "table.field.required" => "table.field.required",
                "table.field.system_readonly" => "table.field.system_readonly",
                "table.field.unknown" => "table.field.unknown",
                "table.field.option_not_found" | "table.field.option_invalid" => {
                    "table.field.option_not_found"
                }
                "table.field.multi_select_invalid" => "table.field.multi_select_invalid",
                "table.field.reference_unauthorized" => "table.field.reference_unauthorized",
                "table.field.reference_invalid" => "table.field.reference_invalid",
                "table.field.integer_invalid" => "table.field.integer_invalid",
                "table.field.number_invalid" | "table.field.number_overflow" => {
                    "table.field.number_invalid"
                }
                "table.field.checkbox_invalid" => "table.field.checkbox_invalid",
                "table.field.date_invalid" | "table.field.datetime_invalid" => {
                    "table.field.date_invalid"
                }
                "table.field.duration_invalid" => "table.field.duration_invalid",
                "table.field.email_invalid" => "table.field.email_invalid",
                "table.field.phone_invalid" => "table.field.phone_invalid",
                "table.field.url_invalid" => "table.field.url_invalid",
                "table.field.text_invalid" => "table.field.text_invalid",
                "table.field.select_options_invalid" => "table.field.select_options_invalid",
                "table.field.default_invalid" => "table.field.default_invalid",
                "table.field.cannot_delete_primary" => "table.field.cannot_delete_primary",
                "table.field.cannot_delete_last" => "table.field.cannot_delete_last",
                "table.field.delete_confirmation_required" => {
                    "table.field.delete_confirmation_required"
                }
                "table.field.reorder_invalid" => "table.field.reorder_invalid",
                "table.field.edit_forbidden" => "tables.sensitive.forbidden",
                "table.currency.invalid" | "table.currency.amount_required" => {
                    "table.field.number_invalid"
                }
                _ => "system.error.internal",
            };
            api_err(
                StatusCode::BAD_REQUEST,
                "VALIDATION_ERROR",
                msg_id,
                msg,
                rid.to_owned(),
            )
        }
        TableError::Forbidden(msg) => {
            let msg_id = if msg == "tables.sensitive.policy_admin_only"
                || msg == "tables.sensitive.forbidden"
                || msg.starts_with("table.field.edit_forbidden")
            {
                "tables.sensitive.forbidden"
            } else {
                "auth.error.forbidden"
            };
            api_err(
                StatusCode::FORBIDDEN,
                "FORBIDDEN",
                msg_id,
                msg,
                rid.to_owned(),
            )
        }
        TableError::Conflict(msg) => {
            let base = msg.split(':').next().unwrap_or(msg.as_str());
            let msg_id = match base {
                "table.field.unique_violation" => "table.field.unique_violation",
                "table.field.unique_violation_existing" => "table.field.unique_violation_existing",
                "table.field.has_dependencies" => "table.field.has_dependencies",
                "table.field.cannot_delete_primary" => "table.field.cannot_delete_primary",
                _ => "system.error.internal",
            };
            api_err(
                StatusCode::CONFLICT,
                "CONFLICT",
                msg_id,
                msg,
                rid.to_owned(),
            )
        }
        TableError::Locked {
            holder_uid,
            expires_at_ms,
        } => {
            let body = json!({
                "ok": false,
                "code": "ALREADY_LOCKED",
                "message_id": "tables.lease.locked",
                "detail": format!("locked by {holder_uid}"),
                "holder_uid": holder_uid,
                "expires_at_ms": expires_at_ms,
                "request_id": rid,
            });
            with_private_headers((StatusCode::LOCKED, Json(body)).into_response())
        }
        TableError::LeaseInvalidOrExpired => api_err(
            StatusCode::LOCKED,
            "LEASE_INVALID_OR_EXPIRED",
            "tables.lease.expired",
            "edit lease invalid, expired, or taken over",
            rid.to_owned(),
        ),
        TableError::TakeoverReasonRequired => api_err(
            StatusCode::BAD_REQUEST,
            "TAKEOVER_REASON_REQUIRED",
            "tables.lease.takeover_reason_required",
            "takeover requires a non-empty reason",
            rid.to_owned(),
        ),
        TableError::SchemaVersionConflict { expected, current } => {
            let body = json!({
                "ok": false,
                "code": "SCHEMA_VERSION_CONFLICT",
                "message_id": "tables.schema.conflict",
                "detail": format!("schema expected v{expected}, current v{current}"),
                "expected_schema_version": expected,
                "current_schema_version": current,
                "request_id": rid,
            });
            with_private_headers((StatusCode::CONFLICT, Json(body)).into_response())
        }
        TableError::RecordVersionConflict {
            record_uid,
            expected,
            current,
        } => {
            let body = json!({
                "ok": false,
                "code": "RECORD_VERSION_CONFLICT",
                "message_id": "tables.record.conflict",
                "detail": format!("record {record_uid} expected v{expected}, current v{current}"),
                "record_uid": record_uid,
                "expected_version": expected,
                "current_version": current,
                "request_id": rid,
            });
            with_private_headers((StatusCode::CONFLICT, Json(body)).into_response())
        }
        TableError::FormulaInvalid(err) => map_formula_unprocessable(*err, rid),
        TableError::Db(_) | TableError::Sql(_) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "system.error.internal",
            "database error",
            rid.to_owned(),
        ),
    }
}

pub(crate) fn map_table_view_err(err: TableViewError, rid: &str) -> Response {
    match err {
        TableViewError::NotFound(msg) => {
            let msg_id = match msg.as_str() {
                "table.view.not_found" => "table.view.not_found",
                "table.field.not_found" => "table.field.not_found",
                "table.record.not_found" => "table.record.not_found",
                _ => "ui.state.not_found",
            };
            api_err(
                StatusCode::NOT_FOUND,
                "NOT_FOUND",
                msg_id,
                msg,
                rid.to_owned(),
            )
        }
        TableViewError::Forbidden(msg) => {
            let msg_id = if msg == "tables.sensitive.forbidden"
                || msg.starts_with("table.field.edit_forbidden")
            {
                "tables.sensitive.forbidden"
            } else if msg == "table.view.shared_forbidden" {
                "table.view.shared_forbidden"
            } else if msg == "table.view.edit_forbidden" {
                "table.view.edit_forbidden"
            } else if msg == "table.kanban.forbidden" {
                "table.kanban.forbidden"
            } else {
                "auth.error.forbidden"
            };
            api_err(
                StatusCode::FORBIDDEN,
                "FORBIDDEN",
                msg_id,
                msg,
                rid.to_owned(),
            )
        }
        TableViewError::ArchivedReadOnly => api_err(
            StatusCode::CONFLICT,
            "PROJECT_READONLY",
            "project.lifecycle.archived_notice",
            "project is archived",
            rid.to_owned(),
        ),
        TableViewError::Validation(msg) => {
            let base = msg.split(':').next().unwrap_or(msg.as_str());
            let msg_id = match base {
                "table.view.invalid_type" => "table.view.invalid_type",
                "table.view.invalid_scope" => "table.view.invalid_scope",
                "table.view.name_invalid" => "table.view.name_invalid",
                "table.kanban.no_group_field" => "table.kanban.no_group_field",
                "table.kanban.invalid_group_field" => "table.kanban.invalid_group_field",
                "table.kanban.invalid_option" => "table.kanban.invalid_option",
                "table.calendar.no_date_field" => "table.calendar.no_date_field",
                "table.calendar.invalid_date_field" => "table.calendar.invalid_date_field",
                "table.calendar.invalid_mode" => "table.calendar.invalid_mode",
                "table.calendar.invalid_date" => "table.calendar.invalid_date",
                "table.calendar.end_before_start" => "table.calendar.end_before_start",
                "table.form.not_form_view" => "table.form.not_form_view",
                "table.form.idempotency_key_invalid" => "table.form.idempotency_key_invalid",
                "table.form.field_required" => "table.form.field_required",
                "table.field.required" => "table.field.required",
                "table.field.system_readonly" => "table.field.system_readonly",
                "table.field.unknown" => "table.field.unknown",
                "table.cursor.invalid" => "table.cursor.invalid",
                _ => "system.error.internal",
            };
            api_err(
                StatusCode::BAD_REQUEST,
                "VALIDATION_ERROR",
                msg_id,
                msg,
                rid.to_owned(),
            )
        }
        TableViewError::Conflict(msg) => {
            let base = msg.split(':').next().unwrap_or(msg.as_str());
            let msg_id = match base {
                "table.field.unique_violation" => "table.field.unique_violation",
                _ => "system.error.internal",
            };
            api_err(
                StatusCode::CONFLICT,
                "CONFLICT",
                msg_id,
                msg,
                rid.to_owned(),
            )
        }
        TableViewError::SchemaVersionConflict { expected, current } => {
            map_table_err(TableError::SchemaVersionConflict { expected, current }, rid)
        }
        TableViewError::RecordVersionConflict {
            record_uid,
            expected,
            current,
        } => map_table_err(
            TableError::RecordVersionConflict {
                record_uid,
                expected,
                current,
            },
            rid,
        ),
        TableViewError::Locked {
            holder_uid,
            expires_at_ms,
        } => map_table_err(
            TableError::Locked {
                holder_uid,
                expires_at_ms,
            },
            rid,
        ),
        TableViewError::LeaseInvalidOrExpired => {
            map_table_err(TableError::LeaseInvalidOrExpired, rid)
        }
        TableViewError::Db(_) | TableViewError::Sql(_) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "system.error.internal",
            "database error",
            rid.to_owned(),
        ),
    }
}

fn map_lock_err(err: EditLockError, rid: &str) -> Response {
    match err {
        EditLockError::AlreadyLocked {
            holder_uid,
            expires_at_ms,
        } => map_table_err(
            TableError::Locked {
                holder_uid,
                expires_at_ms,
            },
            rid,
        ),
        EditLockError::LeaseInvalidOrExpired => {
            map_table_err(TableError::LeaseInvalidOrExpired, rid)
        }
        EditLockError::TakeoverReasonRequired => {
            map_table_err(TableError::TakeoverReasonRequired, rid)
        }
        EditLockError::ResourceNotFound(m) => map_table_err(TableError::NotFound(m), rid),
        EditLockError::VersionConflict { expected, current } => {
            map_table_err(TableError::SchemaVersionConflict { expected, current }, rid)
        }
        EditLockError::Db(_) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "system.error.internal",
            "database error",
            rid.to_owned(),
        ),
    }
}

#[derive(Debug, Deserialize)]
struct CreateTableReq {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    fields: Option<Vec<CreateFieldInput>>,
}

#[derive(Debug, Deserialize)]
struct RenameTableReq {
    name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    schema_lease_token: Option<String>,
    #[serde(default)]
    expected_schema_version: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct DuplicateTableReq {
    name: String,
}

#[derive(Debug, Deserialize)]
struct AddFieldReq {
    #[serde(flatten)]
    field: CreateFieldInput,
    #[serde(default)]
    schema_lease_token: Option<String>,
    #[serde(default)]
    expected_schema_version: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct UpdateFieldReq {
    #[serde(flatten)]
    field: UpdateFieldInput,
    #[serde(default)]
    schema_lease_token: Option<String>,
    #[serde(default)]
    expected_schema_version: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct ReorderFieldsReq {
    field_uids: Vec<String>,
    #[serde(default)]
    schema_lease_token: Option<String>,
    #[serde(default)]
    expected_schema_version: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct CurrencyAggregateQuery {
    #[serde(default)]
    target_currency: Option<String>,
    #[serde(default)]
    require_single_total: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct RenameSelectOptionReq {
    label: String,
    #[serde(default)]
    color: Option<String>,
    #[serde(default)]
    schema_lease_token: Option<String>,
    #[serde(default)]
    expected_schema_version: Option<i64>,
}

#[derive(Debug, Deserialize, Default)]
struct DeleteSelectOptionReq {
    #[serde(default)]
    merge_into_option_id: Option<String>,
    #[serde(default)]
    schema_lease_token: Option<String>,
    #[serde(default)]
    expected_schema_version: Option<i64>,
}

#[derive(Debug, Deserialize, Default)]
struct SetPrimaryFieldReq {
    #[serde(default)]
    schema_lease_token: Option<String>,
    #[serde(default)]
    expected_schema_version: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct ConvertPreviewReq {
    to_type: String,
    #[serde(default)]
    to_config: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct ConvertFieldReq {
    to_type: String,
    #[serde(default)]
    to_config: Option<Value>,
    #[serde(default)]
    failure_mode: ConversionFailureMode,
    #[serde(default)]
    schema_lease_token: Option<String>,
    #[serde(default)]
    expected_schema_version: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct RegisterFieldDependencyReq {
    consumer_kind: String,
    consumer_uid: String,
    #[serde(default, alias = "consumer_label")]
    consumer_name: String,
    #[serde(default)]
    detail: Option<Value>,
}

#[derive(Debug, Deserialize, Default)]
struct DeleteFieldReq {
    #[serde(default)]
    confirm: bool,
    #[serde(default)]
    replacement_field_uid: Option<String>,
    #[serde(default)]
    schema_lease_token: Option<String>,
    #[serde(default)]
    expected_schema_version: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct ChannelViewQuery {
    #[serde(default)]
    channel: Option<String>,
    #[serde(default)]
    subject_kind: Option<String>,
    #[serde(default)]
    subject_uid: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ListRecordsQuery {
    #[serde(default)]
    fields: Option<String>,
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
struct ReferenceCandidatesQuery {
    kind: String,
}

#[derive(Debug, Deserialize)]
struct CreateRecordReq {
    #[serde(default)]
    values: Map<String, Value>,
    #[serde(default)]
    expected_schema_version: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct UpdateRecordReq {
    #[serde(default)]
    values: Map<String, Value>,
    #[serde(default)]
    expected_version: Option<i64>,
    #[serde(default)]
    expected_schema_version: Option<i64>,
    #[serde(default)]
    lease_token: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
struct DeleteRecordReq {
    #[serde(default)]
    expected_version: Option<i64>,
    #[serde(default)]
    expected_schema_version: Option<i64>,
    #[serde(default)]
    lease_token: Option<String>,
}

#[derive(Debug, Deserialize)]
struct BatchRecordsReq {
    expected_schema_version: i64,
    items: Vec<BatchRecordOp>,
}

#[derive(Debug, Deserialize)]
struct ReorderRecordsReq {
    record_uids: Vec<String>,
    #[serde(default)]
    expected_schema_version: Option<i64>,
}

#[derive(Debug, Deserialize, Default)]
struct LeaseAcquireReq {
    ttl_ms: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct LeaseTokenReq {
    lease_token: String,
    ttl_ms: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct LeaseTakeoverReq {
    reason: String,
    ttl_ms: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct AddRecordCommentReq {
    body: String,
    #[serde(default)]
    parent_comment_uid: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AttachRecordFileReq {
    file_uid: String,
    #[serde(default)]
    field_uid: Option<String>,
}

#[derive(Debug, Deserialize)]
struct LinkRecordTaskReq {
    task_uid: String,
}

#[derive(Debug, Deserialize, Default)]
struct DuplicateViewReq {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    scope: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
struct SetDefaultViewReq {
    #[serde(default)]
    shared_default: Option<bool>,
}

#[derive(Debug, Deserialize, Default)]
struct ToggleFavoriteViewReq {
    #[serde(default)]
    is_favorite: Option<bool>,
}

#[derive(Debug, Deserialize, Default)]
struct KanbanQueryReq {
    #[serde(default)]
    view_uid: Option<String>,
    #[serde(default)]
    group_by_field_uid: Option<String>,
    #[serde(default)]
    filter: Option<FilterGroup>,
}

#[derive(Debug, Deserialize, Default)]
struct GalleryQuery {
    #[serde(default)]
    view_uid: Option<String>,
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

async fn list_tables(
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
    match services.tables.list_tables(&project_uid).await {
        Ok(tables) => with_private_headers(
            (StatusCode::OK, Json(json!({ "tables": tables }))).into_response(),
        ),
        Err(e) => map_table_err(e, &rid),
    }
}

async fn create_table(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(req): Json<CreateTableReq>,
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
    match services
        .tables
        .create_table(
            &project_uid,
            &req.name,
            &req.description,
            req.fields,
            &sess.user_uid,
        )
        .await
    {
        Ok(table) => with_private_headers(
            (StatusCode::CREATED, Json(json!({ "table": table }))).into_response(),
        ),
        Err(e) => map_table_err(e, &rid),
    }
}

async fn get_table(
    State(state): State<WebState>,
    Path((project_uid, table_uid)): Path<(String, String)>,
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
    match services.tables.get_table(&project_uid, &table_uid).await {
        Ok(table) => {
            with_private_headers((StatusCode::OK, Json(json!({ "table": table }))).into_response())
        }
        Err(e) => map_table_err(e, &rid),
    }
}

async fn rename_table(
    State(state): State<WebState>,
    Path((project_uid, table_uid)): Path<(String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(req): Json<RenameTableReq>,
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
    match services
        .tables
        .rename_table(
            &project_uid,
            &table_uid,
            &req.name,
            req.description.as_deref(),
            req.schema_lease_token,
            req.expected_schema_version,
            &sess.user_uid,
        )
        .await
    {
        Ok(table) => {
            with_private_headers((StatusCode::OK, Json(json!({ "table": table }))).into_response())
        }
        Err(e) => map_table_err(e, &rid),
    }
}

async fn delete_table(
    State(state): State<WebState>,
    Path((project_uid, table_uid)): Path<(String, String)>,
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
    match services
        .tables
        .delete_table(&project_uid, &table_uid, &sess.user_uid)
        .await
    {
        Ok(()) => {
            with_private_headers((StatusCode::OK, Json(json!({ "ok": true }))).into_response())
        }
        Err(e) => map_table_err(e, &rid),
    }
}

async fn duplicate_structure(
    State(state): State<WebState>,
    Path((project_uid, table_uid)): Path<(String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(req): Json<DuplicateTableReq>,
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
    match services
        .tables
        .duplicate_table_structure(&project_uid, &table_uid, &req.name, &sess.user_uid)
        .await
    {
        Ok(table) => with_private_headers(
            (StatusCode::CREATED, Json(json!({ "table": table }))).into_response(),
        ),
        Err(e) => map_table_err(e, &rid),
    }
}

async fn storage_stats(
    State(state): State<WebState>,
    Path((project_uid, table_uid)): Path<(String, String)>,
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
    match services
        .tables
        .storage_stats(&project_uid, &table_uid)
        .await
    {
        Ok(stats) => {
            with_private_headers((StatusCode::OK, Json(json!({ "stats": stats }))).into_response())
        }
        Err(e) => map_table_err(e, &rid),
    }
}

async fn list_leases(
    State(state): State<WebState>,
    Path((project_uid, table_uid)): Path<(String, String)>,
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
    match services
        .tables
        .list_table_leases(&project_uid, &table_uid)
        .await
    {
        Ok(leases) => with_private_headers(
            (StatusCode::OK, Json(json!({ "leases": leases }))).into_response(),
        ),
        Err(e) => map_table_err(e, &rid),
    }
}

async fn acquire_schema_lease(
    State(state): State<WebState>,
    Path((project_uid, table_uid)): Path<(String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    body: Option<Json<LeaseAcquireReq>>,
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
    if let Err(e) = services.tables.get_table(&project_uid, &table_uid).await {
        return map_table_err(e, &rid);
    }
    let ttl = body
        .and_then(|b| b.0.ttl_ms)
        .unwrap_or(DEFAULT_TABLE_LEASE_TTL_MS);
    let rkey = table_schema_resource_key(&table_uid);
    match services
        .edit_lock
        .acquire_lease(&rkey, &sess.user_uid, "user", ttl, now_ms())
        .await
    {
        Ok(lease) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({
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
        Err(e) => map_lock_err(e, &rid),
    }
}

async fn renew_schema_lease(
    State(state): State<WebState>,
    Path((project_uid, table_uid)): Path<(String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(req): Json<LeaseTokenReq>,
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
    let ttl = req.ttl_ms.unwrap_or(DEFAULT_TABLE_LEASE_TTL_MS);
    let rkey = table_schema_resource_key(&table_uid);
    match services
        .edit_lock
        .renew_lease(&rkey, &req.lease_token, ttl, now_ms())
        .await
    {
        Ok(exp) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({ "ok": true, "expires_at_ms": exp })),
            )
                .into_response(),
        ),
        Err(e) => map_lock_err(e, &rid),
    }
}

async fn release_schema_lease(
    State(state): State<WebState>,
    Path((project_uid, table_uid)): Path<(String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(req): Json<LeaseTokenReq>,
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
    let rkey = table_schema_resource_key(&table_uid);
    match services
        .edit_lock
        .release_lease(&rkey, &req.lease_token)
        .await
    {
        Ok(()) => {
            with_private_headers((StatusCode::OK, Json(json!({ "ok": true }))).into_response())
        }
        Err(e) => map_lock_err(e, &rid),
    }
}

async fn takeover_schema_lease(
    State(state): State<WebState>,
    Path((project_uid, table_uid)): Path<(String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(req): Json<LeaseTakeoverReq>,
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
    let is_adm = services
        .tables
        .is_project_admin(&project_uid, sess.user_id, &sess.user_uid)
        .await
        .unwrap_or(false);
    if !is_adm {
        return api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            "admin required for lease takeover",
            rid,
        );
    }
    if let Err(e) = services.tables.get_table(&project_uid, &table_uid).await {
        return map_table_err(e, &rid);
    }
    let ttl = req.ttl_ms.unwrap_or(DEFAULT_TABLE_LEASE_TTL_MS);
    let rkey = table_schema_resource_key(&table_uid);
    match services
        .edit_lock
        .admin_takeover(
            &rkey,
            &sess.user_uid,
            &sess.user_uid,
            "user",
            &req.reason,
            ttl,
            now_ms(),
        )
        .await
    {
        Ok(receipt) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({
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
        Err(e) => map_lock_err(e, &rid),
    }
}

async fn acquire_record_lease(
    State(state): State<WebState>,
    Path((project_uid, table_uid, record_uid)): Path<(String, String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    body: Option<Json<LeaseAcquireReq>>,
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
    match services
        .tables
        .record_exists(&project_uid, &table_uid, &record_uid)
        .await
    {
        Ok(true) => {}
        Ok(false) => {
            return map_table_err(
                TableError::NotFound("table.record.not_found".to_owned()),
                &rid,
            );
        }
        Err(e) => return map_table_err(e, &rid),
    }
    let ttl = body
        .and_then(|b| b.0.ttl_ms)
        .unwrap_or(DEFAULT_TABLE_LEASE_TTL_MS);
    let rkey = table_record_resource_key(&table_uid, &record_uid);
    match services
        .edit_lock
        .acquire_lease(&rkey, &sess.user_uid, "user", ttl, now_ms())
        .await
    {
        Ok(lease) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({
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
        Err(e) => map_lock_err(e, &rid),
    }
}

async fn renew_record_lease(
    State(state): State<WebState>,
    Path((project_uid, table_uid, record_uid)): Path<(String, String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(req): Json<LeaseTokenReq>,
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
    let ttl = req.ttl_ms.unwrap_or(DEFAULT_TABLE_LEASE_TTL_MS);
    let rkey = table_record_resource_key(&table_uid, &record_uid);
    match services
        .edit_lock
        .renew_lease(&rkey, &req.lease_token, ttl, now_ms())
        .await
    {
        Ok(exp) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({ "ok": true, "expires_at_ms": exp })),
            )
                .into_response(),
        ),
        Err(e) => map_lock_err(e, &rid),
    }
}

async fn release_record_lease(
    State(state): State<WebState>,
    Path((project_uid, table_uid, record_uid)): Path<(String, String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(req): Json<LeaseTokenReq>,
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
    let rkey = table_record_resource_key(&table_uid, &record_uid);
    match services
        .edit_lock
        .release_lease(&rkey, &req.lease_token)
        .await
    {
        Ok(()) => {
            with_private_headers((StatusCode::OK, Json(json!({ "ok": true }))).into_response())
        }
        Err(e) => map_lock_err(e, &rid),
    }
}

async fn takeover_record_lease(
    State(state): State<WebState>,
    Path((project_uid, table_uid, record_uid)): Path<(String, String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(req): Json<LeaseTakeoverReq>,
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
    let is_adm = services
        .tables
        .is_project_admin(&project_uid, sess.user_id, &sess.user_uid)
        .await
        .unwrap_or(false);
    if !is_adm {
        return api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            "admin required for lease takeover",
            rid,
        );
    }
    match services
        .tables
        .record_exists(&project_uid, &table_uid, &record_uid)
        .await
    {
        Ok(true) => {}
        Ok(false) => {
            return map_table_err(
                TableError::NotFound("table.record.not_found".to_owned()),
                &rid,
            );
        }
        Err(e) => return map_table_err(e, &rid),
    }
    let ttl = req.ttl_ms.unwrap_or(DEFAULT_TABLE_LEASE_TTL_MS);
    let rkey = table_record_resource_key(&table_uid, &record_uid);
    match services
        .edit_lock
        .admin_takeover(
            &rkey,
            &sess.user_uid,
            &sess.user_uid,
            "user",
            &req.reason,
            ttl,
            now_ms(),
        )
        .await
    {
        Ok(receipt) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({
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
        Err(e) => map_lock_err(e, &rid),
    }
}

async fn add_field(
    State(state): State<WebState>,
    Path((project_uid, table_uid)): Path<(String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(req): Json<AddFieldReq>,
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
    if req
        .field
        .config
        .as_ref()
        .and_then(|c| c.get("sensitive_policy"))
        .is_some()
    {
        let is_adm = services
            .tables
            .is_project_admin(&project_uid, sess.user_id, &sess.user_uid)
            .await
            .unwrap_or(false);
        if !is_adm {
            return map_table_err(
                TableError::Forbidden("tables.sensitive.policy_admin_only".to_owned()),
                &rid,
            );
        }
    }
    match services
        .tables
        .add_field(
            &project_uid,
            &table_uid,
            req.field,
            req.schema_lease_token,
            req.expected_schema_version,
            &sess.user_uid,
        )
        .await
    {
        Ok((field, schema_version)) => with_private_headers(
            (
                StatusCode::CREATED,
                Json(json!({ "field": field, "schema_version": schema_version })),
            )
                .into_response(),
        ),
        Err(e) => map_table_err(e, &rid),
    }
}

async fn update_field(
    State(state): State<WebState>,
    Path((project_uid, table_uid, field_uid)): Path<(String, String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(req): Json<UpdateFieldReq>,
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
    let mut sensitive_policy_changed = false;
    if let Some(ref next_cfg) = req.field.config {
        let cur_table = match services.tables.get_table(&project_uid, &table_uid).await {
            Ok(t) => t,
            Err(e) => return map_table_err(e, &rid),
        };
        let cur_policy = cur_table
            .fields
            .iter()
            .find(|f| f.field_uid == field_uid)
            .and_then(|f| f.config.get("sensitive_policy"));
        let next_policy = next_cfg.get("sensitive_policy");
        if cur_policy != next_policy {
            let is_adm = services
                .tables
                .is_project_admin(&project_uid, sess.user_id, &sess.user_uid)
                .await
                .unwrap_or(false);
            if !is_adm {
                return map_table_err(
                    TableError::Forbidden("tables.sensitive.policy_admin_only".to_owned()),
                    &rid,
                );
            }
            sensitive_policy_changed = true;
        }
    }
    match services
        .tables
        .update_field(
            &project_uid,
            &table_uid,
            &field_uid,
            req.field,
            req.schema_lease_token,
            req.expected_schema_version,
            &sess.user_uid,
        )
        .await
    {
        Ok((field, schema_version)) => {
            if sensitive_policy_changed {
                if extract_sensitive_policy(&field).enabled {
                    let _ = services
                        .data_exchange
                        .reevaluate_sensitive_derivations(
                            &sess.user_uid,
                            &project_uid,
                            &table_uid,
                            &field_uid,
                            now_ms(),
                        )
                        .await;
                }
                let _ = services
                    .pool
                    .write(move |conn| {
                        let _ = conn.execute(
                            "DELETE FROM search_embedding_chunks
                             WHERE project_uid = ?1 AND resource_type = 'record'",
                            [project_uid],
                        );
                        Ok(())
                    })
                    .await;
            }
            with_private_headers(
                (
                    StatusCode::OK,
                    Json(json!({ "field": field, "schema_version": schema_version })),
                )
                    .into_response(),
            )
        }
        Err(e) => map_table_err(e, &rid),
    }
}

async fn aggregate_currency_field(
    State(state): State<WebState>,
    Path((project_uid, table_uid, field_uid)): Path<(String, String, String)>,
    Query(q): Query<CurrencyAggregateQuery>,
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
    if let Err(r) = require_field_view_access(
        &services,
        &project_uid,
        &table_uid,
        &field_uid,
        sess.user_id,
        &sess.user_uid,
        &sess.account_kind,
        &rid,
    )
    .await
    {
        return r;
    }
    match services
        .tables
        .aggregate_currency_field(
            &project_uid,
            &table_uid,
            &field_uid,
            q.target_currency,
            q.require_single_total.unwrap_or(false),
        )
        .await
    {
        Ok(aggregate) => with_private_headers(
            (StatusCode::OK, Json(json!({ "aggregate": aggregate }))).into_response(),
        ),
        Err(e) => map_table_err(e, &rid),
    }
}

async fn rename_select_option(
    State(state): State<WebState>,
    Path((project_uid, table_uid, field_uid, option_id)): Path<(String, String, String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(req): Json<RenameSelectOptionReq>,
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
    match services
        .tables
        .rename_select_option(
            &project_uid,
            &table_uid,
            &field_uid,
            &option_id,
            &req.label,
            req.color,
            req.schema_lease_token,
            req.expected_schema_version,
            &sess.user_uid,
        )
        .await
    {
        Ok(res) => {
            with_private_headers((StatusCode::OK, Json(json!({ "result": res }))).into_response())
        }
        Err(e) => map_table_err(e, &rid),
    }
}

async fn preview_select_option_impact(
    State(state): State<WebState>,
    Path((project_uid, table_uid, field_uid, option_id)): Path<(String, String, String, String)>,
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
    if let Err(r) = require_field_view_access(
        &services,
        &project_uid,
        &table_uid,
        &field_uid,
        sess.user_id,
        &sess.user_uid,
        &sess.account_kind,
        &rid,
    )
    .await
    {
        return r;
    }
    match services
        .tables
        .preview_select_option_impact(&project_uid, &table_uid, &field_uid, &option_id)
        .await
    {
        Ok(preview) => with_private_headers(
            (StatusCode::OK, Json(json!({ "impact": preview }))).into_response(),
        ),
        Err(e) => map_table_err(e, &rid),
    }
}

async fn delete_or_merge_select_option(
    State(state): State<WebState>,
    Path((project_uid, table_uid, field_uid, option_id)): Path<(String, String, String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    body: Option<Json<DeleteSelectOptionReq>>,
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
    if let Err(r) = require_sensitive_field_admin(
        &services,
        &project_uid,
        &table_uid,
        &field_uid,
        sess.user_id,
        &sess.user_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    let req = body.map(|b| b.0).unwrap_or_default();
    match services
        .tables
        .delete_or_merge_select_option(
            &project_uid,
            &table_uid,
            &field_uid,
            &option_id,
            req.merge_into_option_id,
            req.schema_lease_token,
            req.expected_schema_version,
            &sess.user_uid,
        )
        .await
    {
        Ok(res) => {
            with_private_headers((StatusCode::OK, Json(json!({ "result": res }))).into_response())
        }
        Err(e) => map_table_err(e, &rid),
    }
}

async fn reorder_fields(
    State(state): State<WebState>,
    Path((project_uid, table_uid)): Path<(String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(req): Json<ReorderFieldsReq>,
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
    match services
        .tables
        .reorder_fields(
            &project_uid,
            &table_uid,
            req.field_uids,
            req.schema_lease_token,
            req.expected_schema_version,
            &sess.user_uid,
        )
        .await
    {
        Ok(table) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({
                    "table": table,
                    "fields": table.fields,
                    "schema_version": table.schema_version,
                })),
            )
                .into_response(),
        ),
        Err(e) => map_table_err(e, &rid),
    }
}

async fn list_reference_candidates(
    State(state): State<WebState>,
    Path((project_uid, table_uid)): Path<(String, String)>,
    Query(q): Query<ReferenceCandidatesQuery>,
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
    if let Err(e) = services.tables.get_table(&project_uid, &table_uid).await {
        return map_table_err(e, &rid);
    }
    match services
        .tables
        .list_reference_candidates(&project_uid, &q.kind)
        .await
    {
        Ok(candidates) => with_private_headers(
            (StatusCode::OK, Json(json!({ "candidates": candidates }))).into_response(),
        ),
        Err(e) => map_table_err(e, &rid),
    }
}

async fn list_records(
    State(state): State<WebState>,
    Path((project_uid, table_uid)): Path<(String, String)>,
    Query(q): Query<ListRecordsQuery>,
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
    let projection = q.fields.map(|s| {
        s.split(',')
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>()
    });
    match services
        .tables
        .list_records(
            &project_uid,
            &table_uid,
            projection,
            q.cursor,
            q.limit,
            &sess.user_uid,
        )
        .await
    {
        Ok(page) => with_private_headers((StatusCode::OK, Json(page)).into_response()),
        Err(e) => map_table_err(e, &rid),
    }
}

async fn list_records_channel_view(
    State(state): State<WebState>,
    Path((project_uid, table_uid)): Path<(String, String)>,
    Query(q): Query<ChannelViewQuery>,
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
    let channel = match q.channel.as_deref().unwrap_or("view") {
        "view" => FieldAccessChannel::View,
        "export" => FieldAccessChannel::Export,
        "outbound" => FieldAccessChannel::Outbound,
        "model" => FieldAccessChannel::Model,
        "agent" => FieldAccessChannel::Agent,
        _ => {
            return map_table_err(
                TableError::Validation("table.channel.invalid".to_owned()),
                &rid,
            );
        }
    };
    let requested_subject_kind = match q.subject_kind.as_deref() {
        Some("human") => SubjectKind::Human,
        Some("agent") => SubjectKind::Agent,
        Some("model") => SubjectKind::Model,
        Some(_) => {
            return map_table_err(
                TableError::Validation("table.subject_kind.invalid".to_owned()),
                &rid,
            );
        }
        None => match channel {
            FieldAccessChannel::Agent => SubjectKind::Agent,
            FieldAccessChannel::Model => SubjectKind::Model,
            _ => SubjectKind::Human,
        },
    };
    let is_adm = services
        .tables
        .is_project_admin(&project_uid, sess.user_id, &sess.user_uid)
        .await
        .unwrap_or(false);
    // Non-admin callers may never elevate subject_kind to bypass view policy;
    // Browser Agents MUST always remain SubjectKind::Agent.
    let subject_kind = if sess.account_kind == "agent" {
        SubjectKind::Agent
    } else if is_adm {
        requested_subject_kind
    } else {
        SubjectKind::Human
    };
    let effective_uid = if is_adm
        && subject_kind == SubjectKind::Agent
        && let Some(ref suid) = q.subject_uid
        && !suid.trim().is_empty()
    {
        suid.trim().to_owned()
    } else {
        sess.user_uid.clone()
    };

    match services
        .tables
        .list_records_for_channel(
            &project_uid,
            &table_uid,
            &effective_uid,
            subject_kind,
            channel,
        )
        .await
    {
        Ok(records) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({
                    "table_uid": table_uid,
                    "channel": channel,
                    "subject_kind": subject_kind,
                    "records": records
                })),
            )
                .into_response(),
        ),
        Err(e) => map_table_err(e, &rid),
    }
}

async fn set_primary_field(
    State(state): State<WebState>,
    Path((project_uid, table_uid, field_uid)): Path<(String, String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    body: Option<Json<SetPrimaryFieldReq>>,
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
    let req = body.map(|b| b.0).unwrap_or_default();
    match services
        .tables
        .set_primary_field(
            &project_uid,
            &table_uid,
            &field_uid,
            req.schema_lease_token,
            req.expected_schema_version,
            &sess.user_uid,
        )
        .await
    {
        Ok(table) => {
            with_private_headers((StatusCode::OK, Json(json!({ "table": table }))).into_response())
        }
        Err(e) => map_table_err(e, &rid),
    }
}

async fn preview_field_type_conversion(
    State(state): State<WebState>,
    Path((project_uid, table_uid, field_uid)): Path<(String, String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(req): Json<ConvertPreviewReq>,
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
    let table = match services.tables.get_table(&project_uid, &table_uid).await {
        Ok(t) => t,
        Err(e) => return map_table_err(e, &rid),
    };
    if let Some(field) = table.fields.iter().find(|f| f.field_uid == field_uid)
        && extract_sensitive_policy(field).enabled
    {
        let is_agent_sess = sess.account_kind == "agent";
        let view_ctx = match services
            .tables
            .resolve_field_access_context(
                &project_uid,
                sess.user_id,
                &sess.user_uid,
                if is_agent_sess {
                    SubjectKind::Agent
                } else {
                    SubjectKind::Human
                },
                if is_agent_sess {
                    FieldAccessChannel::Agent
                } else {
                    FieldAccessChannel::View
                },
            )
            .await
        {
            Ok(c) => c,
            Err(e) => return map_table_err(e, &rid),
        };
        let is_adm = services
            .tables
            .is_project_admin(&project_uid, sess.user_id, &sess.user_uid)
            .await
            .unwrap_or(false);
        if !can_access_field(field, &view_ctx) || !is_adm {
            return map_table_err(
                TableError::Forbidden("tables.sensitive.forbidden".to_owned()),
                &rid,
            );
        }
    }
    match services
        .tables
        .preview_field_type_conversion(
            &project_uid,
            &table_uid,
            &field_uid,
            &req.to_type,
            req.to_config,
        )
        .await
    {
        Ok(preview) => with_private_headers(
            (StatusCode::OK, Json(json!({ "preview": preview }))).into_response(),
        ),
        Err(e) => map_table_err(e, &rid),
    }
}

async fn commit_field_type_conversion(
    State(state): State<WebState>,
    Path((project_uid, table_uid, field_uid)): Path<(String, String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(req): Json<ConvertFieldReq>,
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
    if let Err(r) = require_sensitive_field_admin(
        &services,
        &project_uid,
        &table_uid,
        &field_uid,
        sess.user_id,
        &sess.user_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    match services
        .tables
        .commit_field_type_conversion(
            &project_uid,
            &table_uid,
            &field_uid,
            &req.to_type,
            req.to_config,
            req.failure_mode,
            req.schema_lease_token,
            req.expected_schema_version,
            &sess.user_uid,
        )
        .await
    {
        Ok(result) => with_private_headers(
            (StatusCode::OK, Json(json!({ "result": result }))).into_response(),
        ),
        Err(e) => map_table_err(e, &rid),
    }
}

async fn list_field_dependencies(
    State(state): State<WebState>,
    Path((project_uid, table_uid, field_uid)): Path<(String, String, String)>,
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
    match services
        .tables
        .list_field_dependencies(&project_uid, &table_uid, &field_uid)
        .await
    {
        Ok(dependencies) => with_private_headers(
            (
                StatusCode::OK,
                Json(json!({ "dependencies": dependencies })),
            )
                .into_response(),
        ),
        Err(e) => map_table_err(e, &rid),
    }
}

async fn register_field_dependency(
    State(state): State<WebState>,
    Path((project_uid, table_uid, field_uid)): Path<(String, String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(req): Json<RegisterFieldDependencyReq>,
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
    match services
        .tables
        .register_field_dependency(
            &project_uid,
            &table_uid,
            &field_uid,
            &req.consumer_kind,
            &req.consumer_uid,
            &req.consumer_name,
            req.detail,
        )
        .await
    {
        Ok(dependency) => with_private_headers(
            (
                StatusCode::CREATED,
                Json(json!({ "dependency": dependency })),
            )
                .into_response(),
        ),
        Err(e) => map_table_err(e, &rid),
    }
}

async fn preview_delete_field(
    State(state): State<WebState>,
    Path((project_uid, table_uid, field_uid)): Path<(String, String, String)>,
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
    match services
        .tables
        .preview_delete_field(&project_uid, &table_uid, &field_uid)
        .await
    {
        Ok(preview) => with_private_headers(
            (StatusCode::OK, Json(json!({ "preview": preview }))).into_response(),
        ),
        Err(e) => map_table_err(e, &rid),
    }
}

async fn delete_field(
    State(state): State<WebState>,
    Path((project_uid, table_uid, field_uid)): Path<(String, String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    body: Option<Json<DeleteFieldReq>>,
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
    if let Err(r) = require_sensitive_field_admin(
        &services,
        &project_uid,
        &table_uid,
        &field_uid,
        sess.user_id,
        &sess.user_uid,
        &rid,
    )
    .await
    {
        return r;
    }
    let req = body.map(|b| b.0).unwrap_or_default();
    match services
        .tables
        .delete_field(
            &project_uid,
            &table_uid,
            &field_uid,
            req.confirm,
            req.replacement_field_uid,
            req.schema_lease_token,
            req.expected_schema_version,
            &sess.user_uid,
        )
        .await
    {
        Ok(result) => with_private_headers(
            (StatusCode::OK, Json(json!({ "result": result }))).into_response(),
        ),
        Err(e) => map_table_err(e, &rid),
    }
}

async fn create_record(
    State(state): State<WebState>,
    Path((project_uid, table_uid)): Path<(String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(req): Json<CreateRecordReq>,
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
    match services
        .tables
        .create_record(
            &project_uid,
            &table_uid,
            req.values,
            req.expected_schema_version,
            &sess.user_uid,
        )
        .await
    {
        Ok(record) => with_private_headers(
            (StatusCode::CREATED, Json(json!({ "record": record }))).into_response(),
        ),
        Err(e) => map_table_err(e, &rid),
    }
}

async fn batch_records(
    State(state): State<WebState>,
    Path((project_uid, table_uid)): Path<(String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(req): Json<BatchRecordsReq>,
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
    match services
        .tables
        .batch_mutate_records(
            &project_uid,
            &table_uid,
            req.expected_schema_version,
            req.items,
            &sess.user_uid,
        )
        .await
    {
        Ok(result) => {
            with_private_headers((StatusCode::OK, Json(json!({ "batch": result }))).into_response())
        }
        Err(e) => map_table_err(e, &rid),
    }
}

async fn update_record(
    State(state): State<WebState>,
    Path((project_uid, table_uid, record_uid)): Path<(String, String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(req): Json<UpdateRecordReq>,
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
    match services
        .tables
        .update_record(
            &project_uid,
            &table_uid,
            &record_uid,
            req.values,
            req.expected_version,
            req.expected_schema_version,
            req.lease_token,
            &sess.user_uid,
        )
        .await
    {
        Ok(record) => with_private_headers(
            (StatusCode::OK, Json(json!({ "record": record }))).into_response(),
        ),
        Err(e) => map_table_err(e, &rid),
    }
}

async fn delete_record(
    State(state): State<WebState>,
    Path((project_uid, table_uid, record_uid)): Path<(String, String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    body: Option<Json<DeleteRecordReq>>,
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
    let req = body.map(|b| b.0).unwrap_or_default();
    match services
        .tables
        .delete_record(
            &project_uid,
            &table_uid,
            &record_uid,
            req.expected_version,
            req.expected_schema_version,
            req.lease_token,
            &sess.user_uid,
        )
        .await
    {
        Ok(()) => {
            with_private_headers((StatusCode::OK, Json(json!({ "ok": true }))).into_response())
        }
        Err(e) => map_table_err(e, &rid),
    }
}

async fn reorder_records(
    State(state): State<WebState>,
    Path((project_uid, table_uid)): Path<(String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(req): Json<ReorderRecordsReq>,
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
    match services
        .tables
        .reorder_records(
            &project_uid,
            &table_uid,
            req.record_uids,
            req.expected_schema_version,
        )
        .await
    {
        Ok(count) => with_private_headers(
            (StatusCode::OK, Json(json!({ "reordered": count }))).into_response(),
        ),
        Err(e) => map_table_err(e, &rid),
    }
}

async fn get_grid_layout(
    State(state): State<WebState>,
    Path((project_uid, table_uid)): Path<(String, String)>,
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
    match services
        .tables
        .get_grid_layout(&project_uid, &table_uid, sess.user_id)
        .await
    {
        Ok(layout) => with_private_headers(
            (StatusCode::OK, Json(json!({ "layout": layout }))).into_response(),
        ),
        Err(e) => map_table_err(e, &rid),
    }
}

async fn put_grid_layout(
    State(state): State<WebState>,
    Path((project_uid, table_uid)): Path<(String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<Value>,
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
    let layout = match body {
        Value::Object(ref map) if map.len() == 1 && map.contains_key("layout") => {
            map.get("layout").cloned().unwrap_or(Value::Null)
        }
        other => other,
    };
    match services
        .tables
        .put_grid_layout(&project_uid, &table_uid, sess.user_id, layout)
        .await
    {
        Ok(saved) => {
            with_private_headers((StatusCode::OK, Json(json!({ "layout": saved }))).into_response())
        }
        Err(e) => map_table_err(e, &rid),
    }
}

async fn query_records(
    State(state): State<WebState>,
    Path((project_uid, table_uid)): Path<(String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(req): Json<RecordQueryInput>,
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
    let actor = ActorContext {
        user_id: sess.user_id,
        actor_uid: sess.user_uid,
        actor_kind: if sess.account_kind == "agent" {
            "agent".to_owned()
        } else {
            "human".to_owned()
        },
    };
    match services
        .table_views
        .query_records(&project_uid, &table_uid, req, &actor)
        .await
    {
        Ok(result) => with_private_headers((StatusCode::OK, Json(result)).into_response()),
        Err(e) => map_table_view_err(e, &rid),
    }
}

async fn get_record_detail(
    State(state): State<WebState>,
    Path((project_uid, table_uid, record_uid)): Path<(String, String, String)>,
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
    let actor = ActorContext {
        user_id: sess.user_id,
        actor_uid: sess.user_uid,
        actor_kind: if sess.account_kind == "agent" {
            "agent".to_owned()
        } else {
            "human".to_owned()
        },
    };
    match services
        .table_views
        .get_record_detail(&project_uid, &table_uid, &record_uid, &actor)
        .await
    {
        Ok(detail) => with_private_headers((StatusCode::OK, Json(detail)).into_response()),
        Err(e) => map_table_view_err(e, &rid),
    }
}

async fn add_record_comment(
    State(state): State<WebState>,
    Path((project_uid, table_uid, record_uid)): Path<(String, String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(req): Json<AddRecordCommentReq>,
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
    let actor = ActorContext {
        user_id: sess.user_id,
        actor_uid: sess.user_uid,
        actor_kind: if sess.account_kind == "agent" {
            "agent".to_owned()
        } else {
            "human".to_owned()
        },
    };
    match services
        .table_views
        .add_record_comment(
            &project_uid,
            &table_uid,
            &record_uid,
            &req.body,
            req.parent_comment_uid,
            &actor,
        )
        .await
    {
        Ok(comment) => with_private_headers(
            (StatusCode::CREATED, Json(json!({ "comment": comment }))).into_response(),
        ),
        Err(e) => map_table_view_err(e, &rid),
    }
}

async fn attach_file_to_record(
    State(state): State<WebState>,
    Path((project_uid, table_uid, record_uid)): Path<(String, String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(req): Json<AttachRecordFileReq>,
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
    let actor = ActorContext {
        user_id: sess.user_id,
        actor_uid: sess.user_uid,
        actor_kind: if sess.account_kind == "agent" {
            "agent".to_owned()
        } else {
            "human".to_owned()
        },
    };
    match services
        .table_views
        .attach_file_to_record(
            &project_uid,
            &table_uid,
            &record_uid,
            &req.file_uid,
            req.field_uid,
            &actor,
        )
        .await
    {
        Ok(attachment) => with_private_headers(
            (
                StatusCode::CREATED,
                Json(json!({ "attachment": attachment })),
            )
                .into_response(),
        ),
        Err(e) => map_table_view_err(e, &rid),
    }
}

async fn link_task_to_record(
    State(state): State<WebState>,
    Path((project_uid, table_uid, record_uid)): Path<(String, String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(req): Json<LinkRecordTaskReq>,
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
    let actor = ActorContext {
        user_id: sess.user_id,
        actor_uid: sess.user_uid,
        actor_kind: if sess.account_kind == "agent" {
            "agent".to_owned()
        } else {
            "human".to_owned()
        },
    };
    match services
        .table_views
        .link_task_to_record(&project_uid, &table_uid, &record_uid, &req.task_uid, &actor)
        .await
    {
        Ok(link) => with_private_headers(
            (StatusCode::CREATED, Json(json!({ "link": link }))).into_response(),
        ),
        Err(e) => map_table_view_err(e, &rid),
    }
}

async fn unlink_task_from_record(
    State(state): State<WebState>,
    Path((project_uid, table_uid, record_uid, task_uid)): Path<(String, String, String, String)>,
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
    let actor = ActorContext {
        user_id: sess.user_id,
        actor_uid: sess.user_uid,
        actor_kind: if sess.account_kind == "agent" {
            "agent".to_owned()
        } else {
            "human".to_owned()
        },
    };
    match services
        .table_views
        .unlink_task_from_record(&project_uid, &table_uid, &record_uid, &task_uid, &actor)
        .await
    {
        Ok(()) => with_private_headers(
            (StatusCode::OK, Json(json!({ "unlinked": true }))).into_response(),
        ),
        Err(e) => map_table_view_err(e, &rid),
    }
}

async fn preview_batch_update(
    State(state): State<WebState>,
    Path((project_uid, table_uid)): Path<(String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(req): Json<BatchPreviewRequest>,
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
    let actor = ActorContext {
        user_id: sess.user_id,
        actor_uid: sess.user_uid,
        actor_kind: if sess.account_kind == "agent" {
            "agent".to_owned()
        } else {
            "human".to_owned()
        },
    };
    match services
        .table_views
        .preview_batch_update(&project_uid, &table_uid, req, &actor)
        .await
    {
        Ok(detail) => with_private_headers((StatusCode::CREATED, Json(detail)).into_response()),
        Err(e) => map_table_view_err(e, &rid),
    }
}

async fn get_batch_job(
    State(state): State<WebState>,
    Path((project_uid, table_uid, job_uid)): Path<(String, String, String)>,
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
    let actor = ActorContext {
        user_id: sess.user_id,
        actor_uid: sess.user_uid,
        actor_kind: if sess.account_kind == "agent" {
            "agent".to_owned()
        } else {
            "human".to_owned()
        },
    };
    match services
        .table_views
        .get_batch_job(&project_uid, &table_uid, &job_uid, &actor)
        .await
    {
        Ok(detail) => with_private_headers((StatusCode::OK, Json(detail)).into_response()),
        Err(e) => map_table_view_err(e, &rid),
    }
}

async fn commit_batch_update(
    State(state): State<WebState>,
    Path((project_uid, table_uid, job_uid)): Path<(String, String, String)>,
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
    let actor = ActorContext {
        user_id: sess.user_id,
        actor_uid: sess.user_uid,
        actor_kind: if sess.account_kind == "agent" {
            "agent".to_owned()
        } else {
            "human".to_owned()
        },
    };
    match services
        .table_views
        .commit_batch_update(&project_uid, &table_uid, &job_uid, &actor)
        .await
    {
        Ok(detail) => with_private_headers((StatusCode::OK, Json(detail)).into_response()),
        Err(e) => map_table_view_err(e, &rid),
    }
}

async fn export_batch_errors_csv(
    State(state): State<WebState>,
    Path((project_uid, table_uid, job_uid)): Path<(String, String, String)>,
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
    let actor = ActorContext {
        user_id: sess.user_id,
        actor_uid: sess.user_uid,
        actor_kind: if sess.account_kind == "agent" {
            "agent".to_owned()
        } else {
            "human".to_owned()
        },
    };
    match services
        .table_views
        .export_batch_errors_csv(&project_uid, &table_uid, &job_uid, &actor)
        .await
    {
        Ok(csv_body) => {
            let safe_uid: String = job_uid
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                .collect();
            let filename = if safe_uid.is_empty() {
                "batch-errors.csv".to_owned()
            } else {
                format!("batch-errors-{safe_uid}.csv")
            };
            let mut resp = (StatusCode::OK, csv_body).into_response();
            resp.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/csv; charset=utf-8"),
            );
            if let Ok(cd) = HeaderValue::from_str(&format!("attachment; filename=\"{filename}\"")) {
                resp.headers_mut().insert(header::CONTENT_DISPOSITION, cd);
            }
            resp.headers_mut().insert(
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            );
            with_private_headers(resp)
        }
        Err(e) => map_table_view_err(e, &rid),
    }
}

async fn retry_failed_batch_items(
    State(state): State<WebState>,
    Path((project_uid, table_uid, job_uid)): Path<(String, String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    body: Bytes,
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
    let input = if body.iter().all(|b| b.is_ascii_whitespace()) {
        RetryFailedBatchInput::default()
    } else {
        match serde_json::from_slice::<RetryFailedBatchInput>(&body) {
            Ok(v) => v,
            Err(e) => {
                return api_err(
                    StatusCode::BAD_REQUEST,
                    "VALIDATION_ERROR",
                    "system.error.internal",
                    format!("invalid retry payload: {e}"),
                    rid,
                );
            }
        }
    };
    let actor = ActorContext {
        user_id: sess.user_id,
        actor_uid: sess.user_uid,
        actor_kind: if sess.account_kind == "agent" {
            "agent".to_owned()
        } else {
            "human".to_owned()
        },
    };
    match services
        .table_views
        .retry_failed_batch_items(&project_uid, &table_uid, &job_uid, input, &actor)
        .await
    {
        Ok(detail) => with_private_headers((StatusCode::OK, Json(detail)).into_response()),
        Err(e) => map_table_view_err(e, &rid),
    }
}

// ============================================================================
// T071: Saved Views (Personal & Shared Views)
// ============================================================================

async fn list_views(
    State(state): State<WebState>,
    Path((project_uid, table_uid)): Path<(String, String)>,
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
    let actor = ActorContext {
        user_id: sess.user_id,
        actor_uid: sess.user_uid,
        actor_kind: if sess.account_kind == "agent" {
            "agent".to_owned()
        } else {
            "human".to_owned()
        },
    };
    match services
        .table_views
        .list_views(&project_uid, &table_uid, &actor)
        .await
    {
        Ok(views) => {
            with_private_headers((StatusCode::OK, Json(json!({ "views": views }))).into_response())
        }
        Err(e) => map_table_view_err(e, &rid),
    }
}

async fn create_view(
    State(state): State<WebState>,
    Path((project_uid, table_uid)): Path<(String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(req): Json<CreateViewInput>,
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
    let actor = ActorContext {
        user_id: sess.user_id,
        actor_uid: sess.user_uid,
        actor_kind: if sess.account_kind == "agent" {
            "agent".to_owned()
        } else {
            "human".to_owned()
        },
    };
    match services
        .table_views
        .create_view(&project_uid, &table_uid, req, &actor)
        .await
    {
        Ok(view) => with_private_headers(
            (StatusCode::CREATED, Json(json!({ "view": view }))).into_response(),
        ),
        Err(e) => map_table_view_err(e, &rid),
    }
}

async fn update_view(
    State(state): State<WebState>,
    Path((project_uid, table_uid, view_uid)): Path<(String, String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(req): Json<UpdateViewInput>,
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
    let actor = ActorContext {
        user_id: sess.user_id,
        actor_uid: sess.user_uid,
        actor_kind: if sess.account_kind == "agent" {
            "agent".to_owned()
        } else {
            "human".to_owned()
        },
    };
    match services
        .table_views
        .update_view(&project_uid, &table_uid, &view_uid, req, &actor)
        .await
    {
        Ok(view) => {
            with_private_headers((StatusCode::OK, Json(json!({ "view": view }))).into_response())
        }
        Err(e) => map_table_view_err(e, &rid),
    }
}

async fn delete_view(
    State(state): State<WebState>,
    Path((project_uid, table_uid, view_uid)): Path<(String, String, String)>,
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
    let actor = ActorContext {
        user_id: sess.user_id,
        actor_uid: sess.user_uid,
        actor_kind: if sess.account_kind == "agent" {
            "agent".to_owned()
        } else {
            "human".to_owned()
        },
    };
    match services
        .table_views
        .delete_view(&project_uid, &table_uid, &view_uid, &actor)
        .await
    {
        Ok(()) => {
            with_private_headers((StatusCode::OK, Json(json!({ "deleted": true }))).into_response())
        }
        Err(e) => map_table_view_err(e, &rid),
    }
}

async fn duplicate_view(
    State(state): State<WebState>,
    Path((project_uid, table_uid, view_uid)): Path<(String, String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    body: Bytes,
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
    let req = if body.iter().all(|b| b.is_ascii_whitespace()) {
        DuplicateViewReq::default()
    } else {
        match serde_json::from_slice::<DuplicateViewReq>(&body) {
            Ok(v) => v,
            Err(e) => {
                return api_err(
                    StatusCode::BAD_REQUEST,
                    "VALIDATION_ERROR",
                    "system.error.internal",
                    format!("invalid duplicate view payload: {e}"),
                    rid,
                );
            }
        }
    };
    let actor = ActorContext {
        user_id: sess.user_id,
        actor_uid: sess.user_uid,
        actor_kind: if sess.account_kind == "agent" {
            "agent".to_owned()
        } else {
            "human".to_owned()
        },
    };
    match services
        .table_views
        .duplicate_view(
            &project_uid,
            &table_uid,
            &view_uid,
            req.name.as_deref(),
            req.scope,
            &actor,
        )
        .await
    {
        Ok(view) => with_private_headers(
            (StatusCode::CREATED, Json(json!({ "view": view }))).into_response(),
        ),
        Err(e) => map_table_view_err(e, &rid),
    }
}

async fn set_default_view(
    State(state): State<WebState>,
    Path((project_uid, table_uid, view_uid)): Path<(String, String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    body: Bytes,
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
    let req = if body.iter().all(|b| b.is_ascii_whitespace()) {
        SetDefaultViewReq::default()
    } else {
        match serde_json::from_slice::<SetDefaultViewReq>(&body) {
            Ok(v) => v,
            Err(e) => {
                return api_err(
                    StatusCode::BAD_REQUEST,
                    "VALIDATION_ERROR",
                    "system.error.internal",
                    format!("invalid default view payload: {e}"),
                    rid,
                );
            }
        }
    };
    let actor = ActorContext {
        user_id: sess.user_id,
        actor_uid: sess.user_uid,
        actor_kind: if sess.account_kind == "agent" {
            "agent".to_owned()
        } else {
            "human".to_owned()
        },
    };
    match services
        .table_views
        .set_default_view(
            &project_uid,
            &table_uid,
            &view_uid,
            req.shared_default,
            &actor,
        )
        .await
    {
        Ok(view) => {
            with_private_headers((StatusCode::OK, Json(json!({ "view": view }))).into_response())
        }
        Err(e) => map_table_view_err(e, &rid),
    }
}

async fn toggle_favorite_view(
    State(state): State<WebState>,
    Path((project_uid, table_uid, view_uid)): Path<(String, String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    body: Bytes,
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
    let req = if body.iter().all(|b| b.is_ascii_whitespace()) {
        ToggleFavoriteViewReq::default()
    } else {
        match serde_json::from_slice::<ToggleFavoriteViewReq>(&body) {
            Ok(v) => v,
            Err(e) => {
                return api_err(
                    StatusCode::BAD_REQUEST,
                    "VALIDATION_ERROR",
                    "system.error.internal",
                    format!("invalid favorite view payload: {e}"),
                    rid,
                );
            }
        }
    };
    let actor = ActorContext {
        user_id: sess.user_id,
        actor_uid: sess.user_uid,
        actor_kind: if sess.account_kind == "agent" {
            "agent".to_owned()
        } else {
            "human".to_owned()
        },
    };
    match services
        .table_views
        .toggle_favorite_view(&project_uid, &table_uid, &view_uid, req.is_favorite, &actor)
        .await
    {
        Ok(view) => {
            with_private_headers((StatusCode::OK, Json(json!({ "view": view }))).into_response())
        }
        Err(e) => map_table_view_err(e, &rid),
    }
}

// ============================================================================
// T072: Kanban View (Query & Drag Write-Back)
// ============================================================================

async fn query_kanban_view(
    State(state): State<WebState>,
    Path((project_uid, table_uid)): Path<(String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    body: Bytes,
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
    let req = if body.iter().all(|b| b.is_ascii_whitespace()) {
        KanbanQueryReq::default()
    } else {
        match serde_json::from_slice::<KanbanQueryReq>(&body) {
            Ok(v) => v,
            Err(e) => {
                return api_err(
                    StatusCode::BAD_REQUEST,
                    "VALIDATION_ERROR",
                    "system.error.internal",
                    format!("invalid kanban query payload: {e}"),
                    rid,
                );
            }
        }
    };
    let actor = ActorContext {
        user_id: sess.user_id,
        actor_uid: sess.user_uid,
        actor_kind: if sess.account_kind == "agent" {
            "agent".to_owned()
        } else {
            "human".to_owned()
        },
    };
    match services
        .table_views
        .query_kanban_view(
            &project_uid,
            &table_uid,
            req.view_uid,
            req.group_by_field_uid,
            req.filter,
            &actor,
        )
        .await
    {
        Ok(board) => with_private_headers((StatusCode::OK, Json(board)).into_response()),
        Err(e) => map_table_view_err(e, &rid),
    }
}

async fn move_kanban_card(
    State(state): State<WebState>,
    Path((project_uid, table_uid)): Path<(String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(req): Json<MoveKanbanCardInput>,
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
    let actor = ActorContext {
        user_id: sess.user_id,
        actor_uid: sess.user_uid,
        actor_kind: if sess.account_kind == "agent" {
            "agent".to_owned()
        } else {
            "human".to_owned()
        },
    };
    match services
        .table_views
        .move_kanban_card(&project_uid, &table_uid, req, &actor)
        .await
    {
        Ok(record) => with_private_headers(
            (StatusCode::OK, Json(json!({ "record": record }))).into_response(),
        ),
        Err(e) => map_table_view_err(e, &rid),
    }
}

// ============================================================================
// T073: Calendar View (Month/Week, Unscheduled, Reschedule)
// ============================================================================

async fn query_calendar_view(
    State(state): State<WebState>,
    Path((project_uid, table_uid)): Path<(String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    body: Bytes,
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
    let req = if body.iter().all(|b| b.is_ascii_whitespace()) {
        CalendarQueryInput::default()
    } else {
        match serde_json::from_slice::<CalendarQueryInput>(&body) {
            Ok(v) => v,
            Err(e) => {
                return api_err(
                    StatusCode::BAD_REQUEST,
                    "VALIDATION_ERROR",
                    "system.error.internal",
                    format!("invalid calendar query payload: {e}"),
                    rid,
                );
            }
        }
    };
    let actor = ActorContext {
        user_id: sess.user_id,
        actor_uid: sess.user_uid,
        actor_kind: if sess.account_kind == "agent" {
            "agent".to_owned()
        } else {
            "human".to_owned()
        },
    };
    match services
        .table_views
        .query_calendar_view(&project_uid, &table_uid, req, &actor)
        .await
    {
        Ok(payload) => with_private_headers((StatusCode::OK, Json(payload)).into_response()),
        Err(e) => map_table_view_err(e, &rid),
    }
}

async fn reschedule_calendar_record(
    State(state): State<WebState>,
    Path((project_uid, table_uid)): Path<(String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(req): Json<CalendarRescheduleInput>,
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
    let actor = ActorContext {
        user_id: sess.user_id,
        actor_uid: sess.user_uid,
        actor_kind: if sess.account_kind == "agent" {
            "agent".to_owned()
        } else {
            "human".to_owned()
        },
    };
    match services
        .table_views
        .reschedule_calendar_record(&project_uid, &table_uid, req, &actor)
        .await
    {
        Ok(record) => with_private_headers(
            (StatusCode::OK, Json(json!({ "record": record }))).into_response(),
        ),
        Err(e) => map_table_view_err(e, &rid),
    }
}

// ============================================================================
// T074: Gallery View & In-Project Form View (with Idempotency Receipt)
// ============================================================================

async fn query_gallery_view(
    State(state): State<WebState>,
    Path((project_uid, table_uid)): Path<(String, String)>,
    Query(query): Query<GalleryQuery>,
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
    let actor = ActorContext {
        user_id: sess.user_id,
        actor_uid: sess.user_uid,
        actor_kind: if sess.account_kind == "agent" {
            "agent".to_owned()
        } else {
            "human".to_owned()
        },
    };
    match services
        .table_views
        .query_gallery_view(
            &project_uid,
            &table_uid,
            query.view_uid,
            query.cursor,
            query.limit,
            &actor,
        )
        .await
    {
        Ok(payload) => with_private_headers((StatusCode::OK, Json(payload)).into_response()),
        Err(e) => map_table_view_err(e, &rid),
    }
}

async fn get_form_view_schema(
    State(state): State<WebState>,
    Path((project_uid, table_uid, view_uid)): Path<(String, String, String)>,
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
    let actor = ActorContext {
        user_id: sess.user_id,
        actor_uid: sess.user_uid,
        actor_kind: if sess.account_kind == "agent" {
            "agent".to_owned()
        } else {
            "human".to_owned()
        },
    };
    match services
        .table_views
        .get_form_view_schema(&project_uid, &table_uid, &view_uid, &actor)
        .await
    {
        Ok(payload) => with_private_headers((StatusCode::OK, Json(payload)).into_response()),
        Err(e) => map_table_view_err(e, &rid),
    }
}

async fn submit_form_view(
    State(state): State<WebState>,
    Path((project_uid, table_uid, view_uid)): Path<(String, String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(req): Json<SubmitFormInput>,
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
    let actor = ActorContext {
        user_id: sess.user_id,
        actor_uid: sess.user_uid,
        actor_kind: if sess.account_kind == "agent" {
            "agent".to_owned()
        } else {
            "human".to_owned()
        },
    };
    match services
        .table_views
        .submit_form_view(&project_uid, &table_uid, &view_uid, req, &actor)
        .await
    {
        Ok(receipt) => {
            let status = if receipt.deduplicated {
                StatusCode::OK
            } else {
                StatusCode::CREATED
            };
            with_private_headers((status, Json(receipt)).into_response())
        }
        Err(e) => map_table_view_err(e, &rid),
    }
}

// ============================================================================
// T075: Cross-Table Relations & Soft-Delete Record Restore
// ============================================================================

#[derive(Debug, Deserialize)]
struct SetRecordRelationsReq {
    #[serde(default)]
    target_record_uids: Vec<String>,
    #[serde(default)]
    replace_existing: Option<bool>,
    #[serde(default)]
    allow_transfer: Option<bool>,
}

#[derive(Debug, Deserialize, Default)]
struct UnlinkRecordRelationsReq {
    #[serde(default)]
    target_record_uids: Vec<String>,
}

fn map_relation_err(err: RelationError, rid: &str) -> Response {
    match err {
        RelationError::CrossProjectForbidden(_) => api_err(
            StatusCode::FORBIDDEN,
            "CROSS_PROJECT_FORBIDDEN",
            "table.relation.cross_project_forbidden",
            "table.relation.cross_project_forbidden",
            rid.to_owned(),
        ),
        RelationError::CardinalityViolation(msg) => {
            let msg_id = match msg.as_str() {
                "table.relation.source_max_one" => "table.relation.source_max_one",
                "table.relation.source_already_linked" => "table.relation.source_already_linked",
                "table.relation.target_already_linked" => "table.relation.target_already_linked",
                _ => "table.relation.cardinality_violation",
            };
            api_err(
                StatusCode::CONFLICT,
                "CARDINALITY_VIOLATION",
                msg_id,
                msg,
                rid.to_owned(),
            )
        }
        RelationError::Validation(msg) => {
            let msg_id = match msg.as_str() {
                "table.relation.invalid_cardinality" => "table.relation.invalid_cardinality",
                "table.relation.target_table_mismatch" => "table.relation.target_table_mismatch",
                "table.relation.target_deleted" => "table.relation.target_deleted",
                "table.field.invalid_name" => "table.field.invalid_name",
                _ => "table.relation.validation_error",
            };
            api_err(
                StatusCode::BAD_REQUEST,
                "VALIDATION_ERROR",
                msg_id,
                msg,
                rid.to_owned(),
            )
        }
        RelationError::NotFound(msg) => api_err(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "ui.state.not_found",
            msg,
            rid.to_owned(),
        ),
        RelationError::Conflict(msg) => api_err(
            StatusCode::CONFLICT,
            "CONFLICT",
            "system.error.internal",
            msg,
            rid.to_owned(),
        ),
        RelationError::Db(_) | RelationError::Sql(_) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "system.error.internal",
            "database error",
            rid.to_owned(),
        ),
    }
}

async fn create_relation_field(
    State(state): State<WebState>,
    Path((project_uid, table_uid)): Path<(String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(req): Json<CreateRelationFieldInput>,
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
    match services
        .table_relations
        .create_relation_field(&project_uid, &table_uid, &req, &sess.user_uid)
        .await
    {
        Ok(rel) => {
            let source_field_uid = rel.relation_field_uid.clone();
            let reverse_field_uid = rel.inverse_field_uid.clone();
            with_private_headers(
                (
                    StatusCode::CREATED,
                    Json(json!({
                        "relation": rel,
                        "source_field_uid": source_field_uid,
                        "reverse_field_uid": reverse_field_uid,
                    })),
                )
                    .into_response(),
            )
        }
        Err(e) => map_relation_err(e, &rid),
    }
}

async fn list_record_relations(
    State(state): State<WebState>,
    Path((project_uid, table_uid, record_uid, field_uid)): Path<(String, String, String, String)>,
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
    let viewer = match services
        .table_relations
        .resolve_viewer_context(
            &project_uid,
            sess.user_id,
            &sess.user_uid,
            OperationMode::Read,
        )
        .await
    {
        Ok(v) => v,
        Err(e) => return map_relation_err(e, &rid),
    };
    match services
        .table_relations
        .list_record_links_for_table(&project_uid, &table_uid, &field_uid, &record_uid, &viewer)
        .await
    {
        Ok(links) => {
            with_private_headers((StatusCode::OK, Json(json!({ "links": links }))).into_response())
        }
        Err(e) => map_relation_err(e, &rid),
    }
}

async fn set_record_relations(
    State(state): State<WebState>,
    Path((project_uid, table_uid, record_uid, field_uid)): Path<(String, String, String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(req): Json<SetRecordRelationsReq>,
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
    let edit_viewer = match services
        .table_relations
        .resolve_viewer_context(
            &project_uid,
            sess.user_id,
            &sess.user_uid,
            OperationMode::Edit,
        )
        .await
    {
        Ok(v) => v,
        Err(e) => return map_relation_err(e, &rid),
    };
    match services
        .table_relations
        .can_edit_relation_field(&project_uid, &table_uid, &field_uid, &edit_viewer)
        .await
    {
        Ok(true) => {}
        Ok(false) => {
            return map_table_err(
                TableError::Forbidden("tables.sensitive.forbidden".to_owned()),
                &rid,
            );
        }
        Err(e) => return map_relation_err(e, &rid),
    }
    if let Err(e) = services
        .table_relations
        .set_record_links_for_table(
            &project_uid,
            &table_uid,
            &field_uid,
            &record_uid,
            &req.target_record_uids,
            req.replace_existing.unwrap_or(true),
            req.allow_transfer,
            &sess.user_uid,
        )
        .await
    {
        return map_relation_err(e, &rid);
    }
    let viewer = match services
        .table_relations
        .resolve_viewer_context(
            &project_uid,
            sess.user_id,
            &sess.user_uid,
            OperationMode::Read,
        )
        .await
    {
        Ok(v) => v,
        Err(e) => return map_relation_err(e, &rid),
    };
    match services
        .table_relations
        .list_record_links_for_table(&project_uid, &table_uid, &field_uid, &record_uid, &viewer)
        .await
    {
        Ok(links) => {
            with_private_headers((StatusCode::OK, Json(json!({ "links": links }))).into_response())
        }
        Err(e) => map_relation_err(e, &rid),
    }
}

async fn unlink_record_relations(
    State(state): State<WebState>,
    Path((project_uid, table_uid, record_uid, field_uid)): Path<(String, String, String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    body: Option<Json<UnlinkRecordRelationsReq>>,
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
    let edit_viewer = match services
        .table_relations
        .resolve_viewer_context(
            &project_uid,
            sess.user_id,
            &sess.user_uid,
            OperationMode::Edit,
        )
        .await
    {
        Ok(v) => v,
        Err(e) => return map_relation_err(e, &rid),
    };
    match services
        .table_relations
        .can_edit_relation_field(&project_uid, &table_uid, &field_uid, &edit_viewer)
        .await
    {
        Ok(true) => {}
        Ok(false) => {
            return map_table_err(
                TableError::Forbidden("tables.sensitive.forbidden".to_owned()),
                &rid,
            );
        }
        Err(e) => return map_relation_err(e, &rid),
    }
    let req = body.map(|b| b.0).unwrap_or_default();
    if let Err(e) = services
        .table_relations
        .unlink_records_for_table(
            &project_uid,
            &table_uid,
            &field_uid,
            &record_uid,
            &req.target_record_uids,
        )
        .await
    {
        return map_relation_err(e, &rid);
    }
    let viewer = match services
        .table_relations
        .resolve_viewer_context(
            &project_uid,
            sess.user_id,
            &sess.user_uid,
            OperationMode::Read,
        )
        .await
    {
        Ok(v) => v,
        Err(e) => return map_relation_err(e, &rid),
    };
    match services
        .table_relations
        .list_record_links_for_table(&project_uid, &table_uid, &field_uid, &record_uid, &viewer)
        .await
    {
        Ok(links) => {
            with_private_headers((StatusCode::OK, Json(json!({ "links": links }))).into_response())
        }
        Err(e) => map_relation_err(e, &rid),
    }
}

async fn restore_record(
    State(state): State<WebState>,
    Path((project_uid, table_uid, record_uid)): Path<(String, String, String)>,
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
    match services
        .tables
        .restore_record(&project_uid, &table_uid, &record_uid, &sess.user_uid)
        .await
    {
        Ok(record) => with_private_headers(
            (StatusCode::OK, Json(json!({ "record": record }))).into_response(),
        ),
        Err(e) => map_table_err(e, &rid),
    }
}

// ============================================================================
// T077: Formula Catalog, Validation, Cycle Detection & Persistence Routes
// ============================================================================

#[derive(Debug, Deserialize)]
struct ValidateFormulaReq {
    expression: String,
    #[serde(default, alias = "formula_field_uid")]
    field_uid: Option<String>,
}

#[derive(Debug, Deserialize)]
struct PutFieldFormulaReq {
    expression: String,
}

fn map_formula_unprocessable(err: FormulaUnprocessableError, rid: &str) -> Response {
    let body = json!({
        "code": err.code,
        "message": err.message,
        "error": err.error,
        "cycle_path": err.cycle_path,
        "cycle_path_display": err.cycle_path_display,
        "request_id": rid,
    });
    with_private_headers((StatusCode::UNPROCESSABLE_ENTITY, Json(body)).into_response())
}

fn map_formula_err(err: FormulaError, rid: &str) -> Response {
    match err {
        FormulaError::Unprocessable(unproc) => map_formula_unprocessable(*unproc, rid),
        FormulaError::NotFound(msg) => api_err(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "ui.state.not_found",
            msg,
            rid.to_owned(),
        ),
        FormulaError::Validation(msg) => api_err(
            StatusCode::BAD_REQUEST,
            "VALIDATION_ERROR",
            "system.error.internal",
            msg,
            rid.to_owned(),
        ),
        FormulaError::Db(_) | FormulaError::Sql(_) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "system.error.internal",
            "database error",
            rid.to_owned(),
        ),
    }
}

async fn get_formula_catalog(
    State(state): State<WebState>,
    Path((project_uid, table_uid)): Path<(String, String)>,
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
    if let Err(e) = services.tables.get_table(&project_uid, &table_uid).await {
        return map_table_err(e, &rid);
    }
    let functions = FormulaService::catalog();
    with_private_headers((StatusCode::OK, Json(json!({ "functions": functions }))).into_response())
}

async fn validate_formula(
    State(state): State<WebState>,
    Path((project_uid, table_uid)): Path<(String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(req): Json<ValidateFormulaReq>,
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
    let viewer = match services
        .table_relations
        .resolve_viewer_context(
            &project_uid,
            sess.user_id,
            &sess.user_uid,
            OperationMode::Read,
        )
        .await
    {
        Ok(v) => v,
        Err(e) => return map_relation_err(e, &rid),
    };
    match services
        .table_formula
        .validate_formula(
            &project_uid,
            &table_uid,
            &req.expression,
            req.field_uid.as_deref(),
            &viewer,
        )
        .await
    {
        Ok(res) => with_private_headers((StatusCode::OK, Json(res)).into_response()),
        Err(e) => map_formula_err(e, &rid),
    }
}

async fn get_field_formula(
    State(state): State<WebState>,
    Path((project_uid, table_uid, field_uid)): Path<(String, String, String)>,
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
    match services
        .table_formula
        .get_field_formula(&project_uid, &table_uid, &field_uid)
        .await
    {
        Ok(formula) => with_private_headers(
            (StatusCode::OK, Json(json!({ "formula": formula }))).into_response(),
        ),
        Err(e) => map_formula_err(e, &rid),
    }
}

async fn put_field_formula(
    State(state): State<WebState>,
    Path((project_uid, table_uid, field_uid)): Path<(String, String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(req): Json<PutFieldFormulaReq>,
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
    match services
        .table_formula
        .save_field_formula(
            &project_uid,
            &table_uid,
            &field_uid,
            &req.expression,
            &sess.user_uid,
        )
        .await
    {
        Ok(formula) => with_private_headers(
            (StatusCode::OK, Json(json!({ "formula": formula }))).into_response(),
        ),
        Err(e) => map_formula_err(e, &rid),
    }
}

// ============================================================================
// T079: Incremental Recalculation, Stale Markers & Computed Cell State Routes
// ============================================================================

fn default_recalc_mode() -> String {
    "recalc".to_owned()
}

#[derive(Debug, Deserialize)]
struct RecalcFormulasReq {
    #[serde(default)]
    changed_field_uids: Vec<String>,
    #[serde(default)]
    record_uids: Vec<String>,
    #[serde(default = "default_recalc_mode")]
    mode: String,
}

impl Default for RecalcFormulasReq {
    fn default() -> Self {
        Self {
            changed_field_uids: Vec::new(),
            record_uids: Vec::new(),
            mode: default_recalc_mode(),
        }
    }
}

async fn recalc_formulas(
    State(state): State<WebState>,
    Path((project_uid, table_uid)): Path<(String, String)>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    body: Option<Json<RecalcFormulasReq>>,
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
    let req = body.map(|b| b.0).unwrap_or_default();
    match services
        .table_formula
        .recalc_formulas(
            &project_uid,
            &table_uid,
            req.changed_field_uids,
            req.record_uids,
            &req.mode,
        )
        .await
    {
        Ok(res) => with_private_headers((StatusCode::OK, Json(res)).into_response()),
        Err(e) => map_formula_err(e, &rid),
    }
}

async fn get_record_computed_state(
    State(state): State<WebState>,
    Path((project_uid, table_uid, record_uid)): Path<(String, String, String)>,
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
    let viewer = match services
        .table_relations
        .resolve_viewer_context(
            &project_uid,
            sess.user_id,
            &sess.user_uid,
            OperationMode::Read,
        )
        .await
    {
        Ok(v) => v,
        Err(e) => return map_relation_err(e, &rid),
    };
    match services
        .table_formula
        .get_record_computed_state(&project_uid, &table_uid, &record_uid, &viewer)
        .await
    {
        Ok(res) => with_private_headers((StatusCode::OK, Json(res)).into_response()),
        Err(e) => map_formula_err(e, &rid),
    }
}

//! Tower Migration HTTP API (T107–T109):
//! - GET /api/v1/migrations/tower/scope-preview
//! - GET/POST /api/v1/migrations/tower/connections
//! - POST /api/v1/migrations/tower/connections/{connection_uid}/revoke
//! - POST /api/v1/migrations/tower/inventory/from-connection
//! - POST /api/v1/migrations/tower/inventory/from-file

use crate::auth_api::{api_err, request_id, require_active_session, require_services};
use crate::{WebState, with_private_headers};
use axum::extract::{Path, State};
use axum::http::{Extensions, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use nookrel_adapters::tower_migration::{
    CreateTowerConnectionInput, TowerCommitInput, TowerDryRunInput, TowerExportBundle,
    TowerMigrationError, TowerMigrationService, TowerResumeInput, TowerRollbackInput,
    TowerSupplementInput,
};
use serde::Deserialize;
use serde_json::json;

pub fn tower_migration_routes() -> Router<WebState> {
    Router::new()
        .route(
            "/api/v1/migrations/tower/scope-preview",
            get(get_scope_preview),
        )
        .route(
            "/api/v1/migrations/tower/connections",
            get(list_connections).post(create_connection),
        )
        .route(
            "/api/v1/migrations/tower/connections/{connection_uid}/revoke",
            post(revoke_connection),
        )
        .route(
            "/api/v1/migrations/tower/inventory/from-connection",
            post(inventory_from_connection),
        )
        .route(
            "/api/v1/migrations/tower/inventory/from-file",
            post(inventory_from_file),
        )
        .route(
            "/api/v1/migrations/tower/batches/{batch_uid}/dry-run",
            post(dry_run_batch),
        )
        .route(
            "/api/v1/migrations/tower/batches/{batch_uid}/commit",
            post(commit_batch),
        )
        .route(
            "/api/v1/migrations/tower/batches/{batch_uid}/resume",
            post(resume_batch),
        )
        .route(
            "/api/v1/migrations/tower/batches/{batch_uid}/supplement",
            post(supplement_batch),
        )
        .route(
            "/api/v1/migrations/tower/batches/{batch_uid}/rollback",
            post(rollback_batch),
        )
}

#[derive(Debug, Deserialize)]
struct InventoryFromConnReq {
    connection_uid: String,
}

#[derive(Debug, Deserialize)]
struct InventoryFromFileReq {
    bundle: TowerExportBundle,
}

fn map_tower_err(err: TowerMigrationError, rid: String) -> Response {
    match err {
        TowerMigrationError::NotFound(m) => api_err(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "ui.state.not_found",
            m,
            rid,
        ),
        TowerMigrationError::Forbidden(m) => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            m,
            rid,
        ),
        TowerMigrationError::ConnectionRevoked(m) => api_err(
            StatusCode::FORBIDDEN,
            "CONNECTION_REVOKED",
            "auth.error.forbidden",
            m,
            rid,
        ),
        TowerMigrationError::InvalidInput(m) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "ui.state.error",
            m,
            rid,
        ),
        TowerMigrationError::Conflict(m) => api_err(
            StatusCode::CONFLICT,
            "MIGRATION_CONFLICT",
            "ui.state.error",
            m,
            rid,
        ),
        TowerMigrationError::Upstream(m) => api_err(
            StatusCode::BAD_GATEWAY,
            "TOWER_UPSTREAM_ERROR",
            "ui.state.error",
            m,
            rid,
        ),
        TowerMigrationError::Db(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "ui.state.error",
            e.to_string(),
            rid,
        ),
        TowerMigrationError::Sqlite(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "ui.state.error",
            e.to_string(),
            rid,
        ),
    }
}

async fn require_admin(
    state: &WebState,
    jar: &CookieJar,
    headers: &HeaderMap,
    extensions: &Extensions,
    require_csrf: bool,
    rid: &str,
) -> Result<(std::sync::Arc<crate::auth_api::AppServices>, String), Response> {
    let services = require_services(state, rid)?;
    let (active, _, _) = require_active_session(
        state,
        &services,
        jar,
        headers,
        extensions,
        require_csrf,
        false,
        rid,
    )
    .await?;
    let is_admin = services
        .search_index
        .is_root_admin(&active.user_uid)
        .await
        .unwrap_or(false);
    if !is_admin {
        return Err(api_err(
            StatusCode::FORBIDDEN,
            "ADMIN_REQUIRED",
            "auth.error.forbidden",
            "Only workspace administrators can operate Tower migration tools",
            rid.to_owned(),
        ));
    }
    Ok((services, active.user_uid))
}

async fn get_scope_preview(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
) -> Response {
    let rid = request_id(&headers);
    if let Err(r) = require_admin(&state, &jar, &headers, &extensions, false, &rid).await {
        return r;
    }
    with_private_headers(
        (StatusCode::OK, Json(TowerMigrationService::scope_preview())).into_response(),
    )
}

async fn list_connections(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
) -> Response {
    let rid = request_id(&headers);
    let (services, _) = match require_admin(&state, &jar, &headers, &extensions, false, &rid).await
    {
        Ok(v) => v,
        Err(r) => return r,
    };
    match services.tower_migration.list_connections().await {
        Ok(conns) => with_private_headers(
            (StatusCode::OK, Json(json!({ "connections": conns }))).into_response(),
        ),
        Err(e) => map_tower_err(e, rid),
    }
}

async fn create_connection(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<CreateTowerConnectionInput>,
) -> Response {
    let rid = request_id(&headers);
    let (services, actor_uid) =
        match require_admin(&state, &jar, &headers, &extensions, true, &rid).await {
            Ok(v) => v,
            Err(r) => return r,
        };
    match services
        .tower_migration
        .create_connection(&actor_uid, body)
        .await
    {
        Ok(conn) => with_private_headers(
            (StatusCode::CREATED, Json(json!({ "connection": conn }))).into_response(),
        ),
        Err(e) => map_tower_err(e, rid),
    }
}

async fn revoke_connection(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(connection_uid): Path<String>,
) -> Response {
    let rid = request_id(&headers);
    let (services, actor_uid) =
        match require_admin(&state, &jar, &headers, &extensions, true, &rid).await {
            Ok(v) => v,
            Err(r) => return r,
        };
    match services
        .tower_migration
        .revoke_connection(&actor_uid, &connection_uid)
        .await
    {
        Ok(conn) => with_private_headers(
            (StatusCode::OK, Json(json!({ "connection": conn }))).into_response(),
        ),
        Err(e) => map_tower_err(e, rid),
    }
}

async fn inventory_from_connection(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<InventoryFromConnReq>,
) -> Response {
    let rid = request_id(&headers);
    let (services, actor_uid) =
        match require_admin(&state, &jar, &headers, &extensions, true, &rid).await {
            Ok(v) => v,
            Err(r) => return r,
        };
    match services
        .tower_migration
        .inventory_from_connection(&actor_uid, &body.connection_uid)
        .await
    {
        Ok(inv) => with_private_headers(
            (StatusCode::OK, Json(json!({ "inventory": inv }))).into_response(),
        ),
        Err(e) => map_tower_err(e, rid),
    }
}

async fn inventory_from_file(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<InventoryFromFileReq>,
) -> Response {
    let rid = request_id(&headers);
    let (services, actor_uid) =
        match require_admin(&state, &jar, &headers, &extensions, true, &rid).await {
            Ok(v) => v,
            Err(r) => return r,
        };
    match services
        .tower_migration
        .inventory_from_local_bundle(&actor_uid, body.bundle)
        .await
    {
        Ok(inv) => with_private_headers(
            (StatusCode::OK, Json(json!({ "inventory": inv }))).into_response(),
        ),
        Err(e) => map_tower_err(e, rid),
    }
}

async fn dry_run_batch(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(batch_uid): Path<String>,
    Json(body): Json<TowerDryRunInput>,
) -> Response {
    let rid = request_id(&headers);
    let (services, actor_uid) =
        match require_admin(&state, &jar, &headers, &extensions, true, &rid).await {
            Ok(v) => v,
            Err(r) => return r,
        };
    match services
        .tower_migration
        .dry_run_batch(&actor_uid, &batch_uid, body)
        .await
    {
        Ok(report) => with_private_headers(
            (StatusCode::OK, Json(json!({ "dry_run": report }))).into_response(),
        ),
        Err(e) => map_tower_err(e, rid),
    }
}

async fn commit_batch(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(batch_uid): Path<String>,
    Json(body): Json<TowerCommitInput>,
) -> Response {
    let rid = request_id(&headers);
    let (services, actor_uid) =
        match require_admin(&state, &jar, &headers, &extensions, true, &rid).await {
            Ok(v) => v,
            Err(r) => return r,
        };
    match services
        .tower_migration
        .commit_batch(&actor_uid, &batch_uid, body)
        .await
    {
        Ok(report) => with_private_headers(
            (StatusCode::OK, Json(json!({ "report": report }))).into_response(),
        ),
        Err(e) => map_tower_err(e, rid),
    }
}

async fn resume_batch(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(batch_uid): Path<String>,
    Json(body): Json<TowerResumeInput>,
) -> Response {
    let rid = request_id(&headers);
    let (services, actor_uid) =
        match require_admin(&state, &jar, &headers, &extensions, true, &rid).await {
            Ok(v) => v,
            Err(r) => return r,
        };
    match services
        .tower_migration
        .resume_batch(&actor_uid, &batch_uid, body)
        .await
    {
        Ok(report) => with_private_headers(
            (StatusCode::OK, Json(json!({ "report": report }))).into_response(),
        ),
        Err(e) => map_tower_err(e, rid),
    }
}

async fn supplement_batch(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(batch_uid): Path<String>,
    Json(body): Json<TowerSupplementInput>,
) -> Response {
    let rid = request_id(&headers);
    let (services, actor_uid) =
        match require_admin(&state, &jar, &headers, &extensions, true, &rid).await {
            Ok(v) => v,
            Err(r) => return r,
        };
    match services
        .tower_migration
        .supplement_batch(&actor_uid, &batch_uid, body)
        .await
    {
        Ok(report) => with_private_headers(
            (StatusCode::OK, Json(json!({ "report": report }))).into_response(),
        ),
        Err(e) => map_tower_err(e, rid),
    }
}

async fn rollback_batch(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(batch_uid): Path<String>,
    Json(body): Json<TowerRollbackInput>,
) -> Response {
    let rid = request_id(&headers);
    let (services, actor_uid) =
        match require_admin(&state, &jar, &headers, &extensions, true, &rid).await {
            Ok(v) => v,
            Err(r) => return r,
        };
    match services
        .tower_migration
        .rollback_batch(&actor_uid, &batch_uid, body)
        .await
    {
        Ok(report) => with_private_headers(
            (StatusCode::OK, Json(json!({ "rollback": report }))).into_response(),
        ),
        Err(e) => map_tower_err(e, rid),
    }
}

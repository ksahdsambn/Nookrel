//! Admin Online Backup Chain, Independent Media Replication, Retention Pruning,
//! and Encrypted Offline Export HTTP API (T148).
//!
//! All endpoints require an active human `root_admin` session. Mutating endpoints
//! enforce CSRF verification and return private no-store headers.

use crate::auth_api::{
    AppServices, api_err, now_ms, request_id, require_active_session, require_services,
};
use crate::{PeerAddr, WebState, with_private_headers};
use axum::body::Bytes;
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{Extensions, HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use nookrel_adapters::backup_service::{BackupError, BackupFaultInjection};
use nookrel_adapters::object_gc::ObjectGcError;
use nookrel_adapters::observability::redact_secrets;
use nookrel_adapters::restore_service::RestoreError;
use nookrel_adapters::session::{ActiveSession, require_recent_reauth};
use nookrel_adapters::volume_migration::VolumeMigrationError;
use nookrel_contracts::backup::{
    BackupKind, ConfirmOutboundRequest, MigrationPrepareRequest, ObjectGcRequest,
    OfflineExportRequest, OfflineImportRequest, OfflineVerifyRequest, OwnerRecoverRequest,
    PruneBackupsRequest, RestoreExecuteRequest, UpdateBackupConfigRequest,
    VerifyRestoredAccountRequest,
};
use serde::Deserialize;
use std::net::{IpAddr, SocketAddr};

pub fn backup_routes() -> Router<WebState> {
    Router::new()
        .route("/api/v1/admin/backups", get(list_backups))
        .route("/api/v1/admin/backups/run", post(run_backup))
        .route(
            "/api/v1/admin/backups/config",
            get(get_backup_config).put(update_backup_config),
        )
        .route("/api/v1/admin/backups/prune", post(prune_backups))
        .route(
            "/api/v1/admin/backups/offline-verify",
            post(verify_offline_export),
        )
        .route(
            "/api/v1/admin/backups/offline-import",
            post(import_offline_export),
        )
        .route(
            "/api/v1/admin/backups/{backup_id}/verify",
            post(verify_backup),
        )
        .route(
            "/api/v1/admin/backups/{backup_id}/offline-export",
            post(export_offline_archive),
        )
        .route(
            "/api/v1/admin/backups/{backup_id}/restore-drill",
            post(run_restore_drill),
        )
        .route(
            "/api/v1/admin/backups/{backup_id}/restore-execute",
            post(execute_site_restore),
        )
        .route(
            "/api/v1/admin/backups/restore/status",
            get(get_restore_status),
        )
        .route(
            "/api/v1/admin/backups/restore/owner-recover",
            post(owner_recover),
        )
        .route(
            "/api/v1/admin/backups/restore/verify-account",
            post(verify_restored_account),
        )
        .route(
            "/api/v1/admin/backups/restore/confirm-outbound",
            post(confirm_outbound),
        )
        .route(
            "/api/v1/admin/backups/restore/exit-quarantine",
            post(exit_quarantine),
        )
        .route("/api/v1/admin/storage/gc", post(run_object_gc))
        .route(
            "/api/v1/admin/storage/migration-prepare",
            post(prepare_volume_migration),
        )
}

fn map_backup_err(err: BackupError, rid: String) -> Response {
    match err {
        BackupError::Forbidden(msg) => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            msg,
            rid,
        ),
        BackupError::NotFound(msg) => api_err(
            StatusCode::NOT_FOUND,
            "BACKUP_NOT_FOUND",
            "ui.state.not_found",
            msg,
            rid,
        ),
        BackupError::InvalidInput(msg) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "ui.state.error",
            msg,
            rid,
        ),
        BackupError::Busy(msg) => {
            let mut resp = api_err(
                StatusCode::TOO_MANY_REQUESTS,
                "CONCURRENCY_LIMIT",
                "system.error.concurrency_limit",
                msg,
                rid,
            );
            resp.headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from_static("5"));
            resp
        }
        BackupError::Paused { code, message } => {
            let mut resp = api_err(
                StatusCode::SERVICE_UNAVAILABLE,
                code,
                "settings.status.error.compute_degraded",
                message,
                rid,
            );
            resp.headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from_static("10"));
            resp
        }
        BackupError::VerificationFailed(msg) => api_err(
            StatusCode::UNPROCESSABLE_ENTITY,
            "BACKUP_VERIFICATION_FAILED",
            "settings.backup.error.verification_failed",
            msg,
            rid,
        ),
        BackupError::ReplicationFailed(msg) => api_err(
            StatusCode::BAD_GATEWAY,
            "BACKUP_REPLICATION_FAILED",
            "settings.backup.error.replication_failed",
            msg,
            rid,
        ),
        BackupError::KeyError(msg) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "BACKUP_KEY_ERROR",
            "settings.backup.error.key_error",
            redact_secrets(&msg),
            rid,
        ),
        BackupError::Crypto(msg) => api_err(
            StatusCode::UNPROCESSABLE_ENTITY,
            "BACKUP_CRYPTO_ERROR",
            "settings.backup.error.crypto_error",
            redact_secrets(&msg),
            rid,
        ),
        BackupError::Io(msg) | BackupError::Db(msg) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL_ERROR",
            "system.error.internal",
            redact_secrets(&msg),
            rid,
        ),
    }
}

fn ensure_recent_reauth(
    active: &ActiveSession,
    svc: &AppServices,
    rid: &str,
) -> Result<(), Response> {
    require_recent_reauth(active, now_ms(), svc.reauth_max_age_ms).map_err(|e| {
        api_err(
            StatusCode::FORBIDDEN,
            "REAUTH_REQUIRED",
            "auth.error.reauth_required",
            e.to_string(),
            rid.to_owned(),
        )
    })
}

fn resolve_effective_ts(
    client_now_ms: Option<i64>,
    allow_test_hooks: bool,
    rid: &str,
) -> Result<i64, Response> {
    if let Some(ts) = client_now_ms {
        if !allow_test_hooks {
            return Err(api_err(
                StatusCode::FORBIDDEN,
                "TEST_HOOK_DISABLED",
                "auth.error.forbidden",
                "client-supplied now_ms override is disabled in production",
                rid.to_owned(),
            ));
        }
        Ok(ts)
    } else {
        Ok(now_ms())
    }
}

fn resolve_client_ip(
    headers: &HeaderMap,
    extensions: &Extensions,
    trusted_proxies: &[IpAddr],
) -> String {
    let peer = extensions
        .get::<ConnectInfo<PeerAddr>>()
        .map(|ConnectInfo(PeerAddr(addr))| addr.ip())
        .or_else(|| {
            extensions
                .get::<ConnectInfo<SocketAddr>>()
                .map(|ConnectInfo(addr)| addr.ip())
        });
    if let Some(p_ip) = peer {
        if trusted_proxies.contains(&p_ip)
            && let Some(xff) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok())
            && let Some(first) = xff.split(',').next()
            && let Ok(parsed) = first.trim().parse::<IpAddr>()
        {
            return parsed.to_string();
        }
        return p_ip.to_string();
    }
    "127.0.0.1".to_owned()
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

#[derive(Debug, Default, Deserialize)]
struct RunBackupHttpBody {
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    replication_target_dir: Option<String>,
    #[serde(default)]
    require_replication: Option<bool>,
    #[serde(default)]
    now_ms: Option<i64>,
    #[serde(default)]
    fault_injection: Option<String>,
}

async fn list_backups(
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
    match svc.backups.list_backups(&active.user_uid, &rid).await {
        Ok(res) => with_private_headers((StatusCode::OK, Json(res)).into_response()),
        Err(e) => map_backup_err(e, rid),
    }
}

async fn get_backup_config(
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
    match svc.backups.get_config(&active.user_uid, &rid).await {
        Ok(cfg) => with_private_headers((StatusCode::OK, Json(cfg)).into_response()),
        Err(e) => map_backup_err(e, rid),
    }
}

async fn update_backup_config(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    body: Bytes,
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
    if let Err(r) = ensure_recent_reauth(&active, &svc, &rid) {
        return r;
    }
    let req: UpdateBackupConfigRequest = match parse_optional_json(&body, &rid) {
        Ok(v) => v,
        Err(r) => return r,
    };
    match svc
        .backups
        .update_config(&active.user_uid, req, &rid, now_ms())
        .await
    {
        Ok(cfg) => with_private_headers((StatusCode::OK, Json(cfg)).into_response()),
        Err(e) => map_backup_err(e, rid),
    }
}

async fn run_backup(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    body: Bytes,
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
    let req: RunBackupHttpBody = match parse_optional_json(&body, &rid) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let kind_opt = match req.kind.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None => None,
        Some(raw) => match BackupKind::parse(raw) {
            Some(k) => Some(k),
            None => {
                return map_backup_err(
                    BackupError::InvalidInput(format!(
                        "unsupported backup kind '{raw}'; expected 'full' or 'incremental'"
                    )),
                    rid,
                );
            }
        },
    };

    let fault = match req
        .fault_injection
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        None => BackupFaultInjection::None,
        Some(_) if !state.allow_test_fault_injection => {
            return api_err(
                StatusCode::FORBIDDEN,
                "TEST_HOOK_DISABLED",
                "auth.error.forbidden",
                "fault_injection is disabled in production",
                rid,
            );
        }
        Some("drop_first_blob") => BackupFaultInjection::DropFirstBlob,
        Some("corrupt_first_block") => BackupFaultInjection::CorruptFirstBlock,
        Some("fail_replication") => BackupFaultInjection::FailReplication,
        Some(other) => {
            return map_backup_err(
                BackupError::InvalidInput(format!("unsupported fault_injection '{other}'")),
                rid,
            );
        }
    };

    let ts = match resolve_effective_ts(req.now_ms, state.allow_test_fault_injection, &rid) {
        Ok(t) => t,
        Err(r) => return r,
    };
    let res = if fault == BackupFaultInjection::None {
        svc.backups
            .run_backup(
                &active.user_uid,
                kind_opt,
                req.replication_target_dir.as_deref(),
                req.require_replication,
                &rid,
                ts,
            )
            .await
    } else {
        svc.backups
            .run_backup_with_fault(
                &active.user_uid,
                kind_opt,
                req.replication_target_dir.as_deref(),
                req.require_replication,
                &rid,
                ts,
                fault,
            )
            .await
    };

    match res {
        Ok(pt) => with_private_headers((StatusCode::CREATED, Json(pt)).into_response()),
        Err(e) => map_backup_err(e, rid),
    }
}

async fn verify_backup(
    State(state): State<WebState>,
    Path(backup_id): Path<String>,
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
        .backups
        .verify_backup(&active.user_uid, &backup_id, &rid)
        .await
    {
        Ok(report) => with_private_headers((StatusCode::OK, Json(report)).into_response()),
        Err(e) => map_backup_err(e, rid),
    }
}

async fn export_offline_archive(
    State(state): State<WebState>,
    Path(backup_id): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    body: Bytes,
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
    if let Err(r) = ensure_recent_reauth(&active, &svc, &rid) {
        return r;
    }
    let req: OfflineExportRequest = match parse_optional_json(&body, &rid) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let ts = match resolve_effective_ts(req.now_ms, state.allow_test_fault_injection, &rid) {
        Ok(t) => t,
        Err(r) => return r,
    };
    match svc
        .backups
        .export_offline_archive(
            &active.user_uid,
            &backup_id,
            req.offline_export_dir.as_deref(),
            &rid,
            ts,
        )
        .await
    {
        Ok(summary) => with_private_headers((StatusCode::CREATED, Json(summary)).into_response()),
        Err(e) => map_backup_err(e, rid),
    }
}

async fn verify_offline_export(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    body: Bytes,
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
    if let Err(r) = ensure_recent_reauth(&active, &svc, &rid) {
        return r;
    }
    let req: OfflineVerifyRequest = match parse_optional_json(&body, &rid) {
        Ok(v) => v,
        Err(r) => return r,
    };
    match svc
        .backups
        .verify_offline_export(
            &active.user_uid,
            req.export_id.as_deref(),
            req.archive_path.as_deref(),
            req.manifest_path.as_deref(),
            &rid,
        )
        .await
    {
        Ok(report) => with_private_headers((StatusCode::OK, Json(report)).into_response()),
        Err(e) => map_backup_err(e, rid),
    }
}

async fn import_offline_export(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    body: Bytes,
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
    if let Err(r) = ensure_recent_reauth(&active, &svc, &rid) {
        return r;
    }
    let req: OfflineImportRequest = match parse_optional_json(&body, &rid) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let ts = match resolve_effective_ts(req.now_ms, state.allow_test_fault_injection, &rid) {
        Ok(t) => t,
        Err(r) => return r,
    };
    match svc
        .backups
        .import_offline_archive(
            &active.user_uid,
            req.export_id.as_deref(),
            req.archive_path.as_deref(),
            req.manifest_path.as_deref(),
            req.output_dir.as_deref(),
            &rid,
            ts,
        )
        .await
    {
        Ok(report) => with_private_headers((StatusCode::OK, Json(report)).into_response()),
        Err(e) => map_backup_err(e, rid),
    }
}

async fn prune_backups(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    body: Bytes,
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
    let req: PruneBackupsRequest = match parse_optional_json(&body, &rid) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let ts = match resolve_effective_ts(req.now_ms, state.allow_test_fault_injection, &rid) {
        Ok(t) => t,
        Err(r) => return r,
    };
    match svc
        .backups
        .prune_expired_backups(&active.user_uid, &rid, ts)
        .await
    {
        Ok(res) => {
            let _ = svc.governor.refresh_live_storage_usage(true);
            with_private_headers((StatusCode::OK, Json(res)).into_response())
        }
        Err(e) => map_backup_err(e, rid),
    }
}

fn map_restore_err(err: RestoreError, rid: String) -> Response {
    match err {
        RestoreError::Forbidden(msg) => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            msg,
            rid,
        ),
        RestoreError::Unauthorized(msg) => api_err(
            StatusCode::UNAUTHORIZED,
            "RESTORE_UNAUTHORIZED",
            "auth.error.unauthorized",
            msg,
            rid,
        ),
        RestoreError::NotFound(msg) => api_err(
            StatusCode::NOT_FOUND,
            "RESTORE_NOT_FOUND",
            "ui.state.not_found",
            msg,
            rid,
        ),
        RestoreError::InvalidInput(msg) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "ui.state.error",
            msg,
            rid,
        ),
        RestoreError::Conflict(msg) => api_err(
            StatusCode::CONFLICT,
            "RESTORE_CONFLICT",
            "ui.state.error",
            msg,
            rid,
        ),
        RestoreError::InProgress => api_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "SITE_RESTORE_IN_PROGRESS",
            "settings.backup.error.restore_in_progress",
            "site restore is currently in progress; writes are temporarily frozen",
            rid,
        ),
        RestoreError::Backup(b) => map_backup_err(b, rid),
        RestoreError::Identity(e) => api_err(
            StatusCode::BAD_REQUEST,
            "PASSWORD_POLICY_VIOLATION",
            "auth.error.password_policy",
            e.to_string(),
            rid,
        ),
        RestoreError::Io(msg) | RestoreError::Db(msg) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL_ERROR",
            "system.error.internal",
            redact_secrets(&msg),
            rid,
        ),
    }
}

async fn run_restore_drill(
    State(state): State<WebState>,
    Path(backup_id): Path<String>,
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
        .restore
        .run_restore_drill(&active.user_uid, &backup_id, &rid, now_ms())
        .await
    {
        Ok(report) => with_private_headers((StatusCode::OK, Json(report)).into_response()),
        Err(e) => map_restore_err(e, rid),
    }
}

async fn execute_site_restore(
    State(state): State<WebState>,
    Path(backup_id): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    body: Bytes,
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
    let req: RestoreExecuteRequest = match parse_optional_json(&body, &rid) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let ts = match resolve_effective_ts(req.now_ms, state.allow_test_fault_injection, &rid) {
        Ok(t) => t,
        Err(r) => return r,
    };
    match svc
        .restore
        .execute_restore(&active.user_uid, &backup_id, &rid, ts)
        .await
    {
        Ok(res) => with_private_headers((StatusCode::OK, Json(res)).into_response()),
        Err(e) => map_restore_err(e, rid),
    }
}

async fn get_restore_status(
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
    match svc.restore.get_restore_status(&active.user_uid, &rid).await {
        Ok(st) => with_private_headers((StatusCode::OK, Json(st)).into_response()),
        Err(e) => map_restore_err(e, rid),
    }
}

async fn owner_recover(
    State(state): State<WebState>,
    extensions: Extensions,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let req: OwnerRecoverRequest = match parse_optional_json(&body, &rid) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let ua = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("owner-recovery")
        .chars()
        .take(128)
        .collect::<String>();
    let client_ip = resolve_client_ip(&headers, &extensions, &state.trusted_proxies);
    match svc
        .restore
        .owner_recover(req, &ua, &client_ip, svc.session_ttl_ms, &rid, now_ms())
        .await
    {
        Ok((res, set_cookie)) => {
            let mut resp = (StatusCode::OK, Json(res)).into_response();
            if let Ok(hv) = HeaderValue::from_str(&set_cookie) {
                resp.headers_mut().append(header::SET_COOKIE, hv);
            }
            with_private_headers(resp)
        }
        Err(e) => map_restore_err(e, rid),
    }
}

async fn verify_restored_account(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    body: Bytes,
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
    let req: VerifyRestoredAccountRequest = match parse_optional_json(&body, &rid) {
        Ok(v) => v,
        Err(r) => return r,
    };
    match svc
        .restore
        .verify_restored_account(&active.user_uid, req, &rid, now_ms())
        .await
    {
        Ok(acc) => with_private_headers((StatusCode::OK, Json(acc)).into_response()),
        Err(e) => map_restore_err(e, rid),
    }
}

async fn confirm_outbound(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    body: Bytes,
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
    let req: ConfirmOutboundRequest = match parse_optional_json(&body, &rid) {
        Ok(v) => v,
        Err(r) => return r,
    };
    match svc
        .restore
        .confirm_outbound(&active.user_uid, req, &rid, now_ms())
        .await
    {
        Ok(item) => with_private_headers((StatusCode::OK, Json(item)).into_response()),
        Err(e) => map_restore_err(e, rid),
    }
}

async fn exit_quarantine(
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
    match svc
        .restore
        .exit_quarantine(&active.user_uid, &rid, now_ms())
        .await
    {
        Ok(st) => with_private_headers((StatusCode::OK, Json(st)).into_response()),
        Err(e) => map_restore_err(e, rid),
    }
}

fn map_gc_err(err: ObjectGcError, rid: String) -> Response {
    match err {
        ObjectGcError::Forbidden(msg) => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            msg,
            rid,
        ),
        ObjectGcError::InvalidInput(msg) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "ui.state.error",
            msg,
            rid,
        ),
        ObjectGcError::Io(msg) | ObjectGcError::Db(msg) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL_ERROR",
            "system.error.internal",
            redact_secrets(&msg),
            rid,
        ),
    }
}

fn map_migration_err(err: VolumeMigrationError, rid: String) -> Response {
    match err {
        VolumeMigrationError::Forbidden(msg) => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            msg,
            rid,
        ),
        VolumeMigrationError::InvalidInput(msg) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "ui.state.error",
            msg,
            rid,
        ),
        other => api_err(
            StatusCode::CONFLICT,
            other.code(),
            "system.error.internal",
            redact_secrets(&other.to_string()),
            rid,
        ),
    }
}

async fn run_object_gc(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    body: Bytes,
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
    let mut req: ObjectGcRequest = match parse_optional_json(&body, &rid) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let ts = match resolve_effective_ts(req.now_ms, state.allow_test_fault_injection, &rid) {
        Ok(t) => t,
        Err(r) => return r,
    };
    if !state.allow_test_fault_injection {
        req.now_ms = None;
    }
    match svc.object_gc.run_gc(&active.user_uid, req, &rid, ts).await {
        Ok(report) => {
            let _ = svc.governor.refresh_live_storage_usage(true);
            with_private_headers((StatusCode::OK, Json(report)).into_response())
        }
        Err(e) => map_gc_err(e, rid),
    }
}

async fn prepare_volume_migration(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    body: Bytes,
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
    let req: MigrationPrepareRequest = match parse_optional_json(&body, &rid) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let ts = match resolve_effective_ts(req.now_ms, state.allow_test_fault_injection, &rid) {
        Ok(t) => t,
        Err(r) => return r,
    };
    match svc
        .volume_migration
        .prepare_for_migration(&active.user_uid, &rid, ts)
        .await
    {
        Ok(res) => with_private_headers((StatusCode::OK, Json(res)).into_response()),
        Err(e) => map_migration_err(e, rid),
    }
}

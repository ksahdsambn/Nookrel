//! Nookrel single-port Axum web & API adapter layer (T008).
//!
//! Provides:
//! - `/health/live` and `/health/ready` (private, `no-store`)
//! - Pre-compressed (Brotli & gzip) embedded web assets with `Accept-Encoding` negotiation
//! - SPA deep-link fallback to `/index.html`
//! - Strict `/internal/*` 404 isolation
//! - Trusted-proxy header handling
//! - Direct `rustls` (TLS 1.2/1.3, ring provider) PEM config loading

pub mod activity_api;
pub mod agent_dispatch_api;
pub mod agent_mgmt_api;
pub mod ai_approvals_api;
pub mod ai_autofill_api;
pub mod ai_change_plans_api;
pub mod ai_context_api;
pub mod ai_documents_api;
pub mod ai_embeddings_api;
pub mod ai_execution_api;
pub mod ai_file_analysis_api;
pub mod ai_insights_api;
pub mod ai_model_api;
pub mod ai_planning_api;
pub mod ai_policy_api;
pub mod ai_sessions_api;
pub mod ai_table_blueprints_api;
pub mod ai_table_ops_api;
pub mod ai_tools_api;
pub mod ai_workbooks_api;
pub mod auth_api;
pub mod automation_api;
pub mod backup_api;
pub mod comment_api;
pub mod doc_api;
pub mod events_api;
pub mod exchange_api;
pub mod file_api;
pub mod generated_assets;
pub mod mcp_api;
pub mod mine_api;
pub mod oauth_api;
pub mod offboarding_api;
pub mod ops_status_api;
pub mod progress_api;
pub mod project_api;
pub mod project_export_api;
pub mod project_template_api;
pub mod rest_ext_api;
pub mod rest_ext_files_exec_api;
pub mod rest_ext_tables_api;
pub mod rest_ext_workbooks_api;
pub mod search_api;
pub mod table_api;
pub mod task_api;
pub mod tower_migration_api;
pub mod webhook_api;
pub mod workbook_api;

use axum::body::Body;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::{
    Json, Router,
    routing::{any, get},
};
use axum_extra::extract::cookie::CookieJar;
use nookrel_adapters::sqlite_version;
use nookrel_contracts::{HealthSnapshot, Locale};
use serde::Serialize;
use std::fs::File;
use std::io::BufReader;
use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tower_http::limit::RequestBodyLimitLayer;

const PRIVATE_NO_STORE: &str = "private, no-store, max-age=0";
const IMMUTABLE_CACHE: &str = "public, max-age=31536000, immutable";
const ENTRY_NO_CACHE: &str = "no-cache";

pub type ReadinessProbe = Arc<dyn Fn() -> bool + Send + Sync>;

#[derive(Clone)]
pub struct WebState {
    pub ready: Arc<AtomicBool>,
    pub trusted_proxies: Arc<Vec<IpAddr>>,
    pub readiness_probe: Option<ReadinessProbe>,
    pub services: Option<Arc<auth_api::AppServices>>,
    /// Explicit test-only toggle allowing HTTP fault-injection & mock-output fields.
    /// Always `false` in production; tests must opt in explicitly.
    pub allow_test_fault_injection: bool,
}

impl Default for WebState {
    fn default() -> Self {
        Self {
            ready: Arc::new(AtomicBool::new(true)),
            trusted_proxies: Arc::new(Vec::new()),
            readiness_probe: None,
            services: None,
            allow_test_fault_injection: false,
        }
    }
}

impl WebState {
    pub fn with_test_fault_injection(mut self, enabled: bool) -> Self {
        self.allow_test_fault_injection = enabled;
        self
    }
}

#[derive(Debug, Serialize)]
struct ReadyResponse {
    status: &'static str,
    sqlite: &'static str,
    default_locale: &'static str,
}

#[derive(Debug, Serialize)]
struct MetaResponse {
    version: &'static str,
    default_locale: &'static str,
    effective_proto: String,
}

pub(crate) fn with_private_headers(mut resp: Response) -> Response {
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(PRIVATE_NO_STORE),
    );
    resp.headers_mut()
        .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    resp
}

async fn health_live(_jar: CookieJar) -> Response {
    with_private_headers((StatusCode::OK, Json(HealthSnapshot::ok_now())).into_response())
}

async fn health_ready(State(state): State<WebState>) -> Response {
    let flag_ready = state.ready.load(Ordering::Acquire);
    let storage_ready = state.readiness_probe.as_ref().is_none_or(|probe| probe());
    let is_ready = flag_ready && storage_ready;
    let code = if is_ready {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    let body = ReadyResponse {
        status: if is_ready { "ready" } else { "not_ready" },
        sqlite: sqlite_version(),
        default_locale: Locale::DEFAULT.as_tag(),
    };
    with_private_headers((code, Json(body)).into_response())
}

/// Resolve client protocol honoring `X-Forwarded-Proto` ONLY when `peer_ip` is a trusted proxy.
pub fn resolve_forwarded_proto(
    headers: &HeaderMap,
    peer_ip: Option<IpAddr>,
    trusted_proxies: &[IpAddr],
) -> String {
    let trusted = peer_ip.is_some_and(|ip| trusted_proxies.contains(&ip));
    if trusted
        && let Some(val) = headers
            .get("x-forwarded-proto")
            .and_then(|v| v.to_str().ok())
    {
        let lower = val.trim().to_ascii_lowercase();
        if lower == "https" || lower == "http" {
            return lower;
        }
    }
    "http".to_owned()
}

/// Remote TCP peer address extracted from both plain TCP and direct-TLS listeners.
#[derive(Clone, Copy, Debug)]
pub struct PeerAddr(pub SocketAddr);

impl
    axum::extract::connect_info::Connected<axum::serve::IncomingStream<'_, tokio::net::TcpListener>>
    for PeerAddr
{
    fn connect_info(target: axum::serve::IncomingStream<'_, tokio::net::TcpListener>) -> Self {
        Self(*target.remote_addr())
    }
}

impl axum::extract::connect_info::Connected<axum::serve::IncomingStream<'_, TlsListener>>
    for PeerAddr
{
    fn connect_info(target: axum::serve::IncomingStream<'_, TlsListener>) -> Self {
        Self(*target.remote_addr())
    }
}

async fn api_meta(
    State(state): State<WebState>,
    extensions: axum::http::Extensions,
    headers: HeaderMap,
) -> Response {
    let peer = extensions
        .get::<ConnectInfo<PeerAddr>>()
        .map(|ConnectInfo(PeerAddr(addr))| addr.ip())
        .or_else(|| {
            extensions
                .get::<ConnectInfo<SocketAddr>>()
                .map(|ConnectInfo(addr)| addr.ip())
        });
    let effective_proto = resolve_forwarded_proto(&headers, peer, &state.trusted_proxies);
    let body = MetaResponse {
        version: env!("CARGO_PKG_VERSION"),
        default_locale: Locale::DEFAULT.as_tag(),
        effective_proto,
    };
    with_private_headers((StatusCode::OK, Json(body)).into_response())
}

async fn internal_blocked() -> Response {
    with_private_headers((StatusCode::NOT_FOUND, "not found").into_response())
}

fn find_asset(path: &str) -> Option<&'static generated_assets::EmbeddedAsset> {
    generated_assets::ASSETS.iter().find(|a| a.path == path)
}

fn encoding_quality(accept_encoding: &str, target: &str) -> Option<f32> {
    let mut found: Option<f32> = None;
    for part in accept_encoding.split(',') {
        let mut segs = part.split(';');
        let enc = segs.next().unwrap_or("").trim().to_ascii_lowercase();
        if enc != target {
            continue;
        }
        let mut q = 1.0_f32;
        for param in segs {
            let p = param.trim();
            if let Some(val) = p.strip_prefix("q=").or_else(|| p.strip_prefix("Q="))
                && let Ok(parsed) = val.trim().parse::<f32>()
                && (0.0..=1.0).contains(&parsed)
            {
                q = parsed;
            }
        }
        found = Some(q);
    }
    found
}

fn serve_asset(asset: &'static generated_assets::EmbeddedAsset, headers: &HeaderMap) -> Response {
    let accept = headers
        .get(header::ACCEPT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");

    let br_q = encoding_quality(accept, "br").unwrap_or(0.0);
    let gz_q = encoding_quality(accept, "gzip").unwrap_or(0.0);

    let (bytes, encoding): (&'static [u8], Option<&'static str>) = if br_q > 0.0 && br_q >= gz_q {
        (asset.br, Some("br"))
    } else if gz_q > 0.0 {
        (asset.gz, Some("gzip"))
    } else {
        (asset.raw, None)
    };

    let cache = if asset.fingerprinted {
        IMMUTABLE_CACHE
    } else {
        ENTRY_NO_CACHE
    };

    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, asset.content_type)
        .header(header::CACHE_CONTROL, cache)
        .header(header::VARY, "Accept-Encoding");

    if let Some(enc) = encoding {
        builder = builder.header(header::CONTENT_ENCODING, enc);
    }

    builder
        .body(Body::from(bytes))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn static_or_spa(uri: Uri, headers: HeaderMap) -> Response {
    let raw_path = uri.path();

    // Never expose internal or unknown API paths via SPA fallback.
    if raw_path == "/internal"
        || raw_path.starts_with("/internal/")
        || raw_path.starts_with("/api/")
        || raw_path.starts_with("/health/")
        || raw_path == "/mcp"
        || raw_path.starts_with("/mcp/")
        || raw_path.starts_with("/.well-known/")
        || (raw_path.starts_with("/oauth/") && raw_path != "/oauth/authorize")
    {
        return with_private_headers((StatusCode::NOT_FOUND, "not found").into_response());
    }

    let lookup = if raw_path == "/" {
        "/index.html"
    } else {
        raw_path
    };
    if let Some(asset) = find_asset(lookup) {
        return serve_asset(asset, &headers);
    }

    // Missing file under /assets/ should 404 rather than return HTML.
    if raw_path.starts_with("/assets/") {
        return with_private_headers((StatusCode::NOT_FOUND, "asset not found").into_response());
    }

    // SPA deep-link fallback to /index.html.
    if let Some(index) = find_asset("/index.html") {
        return serve_asset(index, &headers);
    }

    StatusCode::NOT_FOUND.into_response()
}

fn is_browser_agent_write_allowlisted(path: &str) -> bool {
    if matches!(
        path,
        "/api/v1/auth/login"
            | "/api/v1/auth/logout"
            | "/api/v1/auth/logout-all"
            | "/api/v1/auth/me/password"
            | "/api/v1/auth/me/locale"
            | "/api/v1/auth/locale"
    ) {
        return true;
    }
    if path.starts_with("/api/v1/projects/agent-member-changes/") && path.ends_with("/decide") {
        // Handled explicitly by `agent_mgmt_api::decide_member_change`, which always rejects
        // Agent web sessions with `403 AGENT_SELF_APPROVAL_FORBIDDEN` + denied audit.
        return true;
    }
    if let Some(rest) = path.strip_prefix("/api/v1/projects/")
        && let Some((_proj, tail)) = rest.split_once('/')
    {
        return tail == "ai/change-plans"
            || tail.starts_with("ai/change-plans/")
            || tail == "ai/policy/adjudicate"
            || tail == "ai/runs"
            || tail.starts_with("ai/runs/")
            || tail == "ai/tools/invoke"
            || tail.starts_with("ai/approvals/")
            || tail == "ai/pre-authorizations"
            || tail.starts_with("ai/pre-authorizations/")
            || (tail.starts_with("agent-dispatches/")
                && (tail.ends_with("/approval-outcome")
                    || tail.ends_with("/approve")
                    || tail.ends_with("/return")));
    }
    false
}

/// Unified Browser-Agent Write Gate (T121):
/// Routes every `/api/v1/*` mutating call from an `account_kind == 'agent'` web session
/// through the unified approval / pre-authorization service (`403 AGENT_APPROVAL_REQUIRED`
/// + denied audit `agent.browser_write_denied` when unapproved).
async fn browser_agent_write_gate(
    State(state): State<WebState>,
    req: Request,
    next: Next,
) -> Response {
    let is_mutation = matches!(
        *req.method(),
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    );
    let path = req.uri().path().to_owned();
    if !is_mutation || !path.starts_with("/api/v1/") {
        return next.run(req).await;
    }
    if let Some(ref svc) = state.services
        && (svc.restore.is_write_frozen() || svc.volume_migration.is_writes_frozen())
        && !path.starts_with("/api/v1/admin/backups/restore/")
        && !path.starts_with("/api/v1/admin/storage/migration-prepare")
    {
        let rid = auth_api::request_id(req.headers());
        let code = if svc.volume_migration.is_writes_frozen() {
            "VOLUME_MIGRATION_IN_PROGRESS"
        } else {
            "SITE_RESTORE_IN_PROGRESS"
        };
        return auth_api::api_err(
            StatusCode::SERVICE_UNAVAILABLE,
            code,
            "settings.backup.error.restore_in_progress",
            "writes are temporarily frozen for storage maintenance",
            rid,
        );
    }
    if path.starts_with("/api/v1/ext/") || is_browser_agent_write_allowlisted(&path) {
        return next.run(req).await;
    }
    let Some(ref svc) = state.services else {
        return next.run(req).await;
    };
    let Some(raw_token) =
        auth_api::extract_raw_session_token_from_headers(req.headers(), svc.secure_cookies)
    else {
        return next.run(req).await;
    };
    let Ok((session, _must_change)) = svc
        .sessions
        .validate_session_with_flags(&raw_token, auth_api::now_ms())
        .await
    else {
        return next.run(req).await;
    };
    if !session.account_kind.eq_ignore_ascii_case("agent") {
        return next.run(req).await;
    }

    let rid = auth_api::request_id(req.headers());
    let approval_uid = req
        .headers()
        .get("x-nookrel-approval-uid")
        .and_then(|v| v.to_str().ok());
    let preauth_uid = req
        .headers()
        .get("x-nookrel-preauth-uid")
        .and_then(|v| v.to_str().ok());

    match svc
        .ai_execution
        .authorize_browser_agent_direct_write(
            &session.user_uid,
            session.agent_uid.as_deref(),
            &rid,
            approval_uid,
            preauth_uid,
            req.method().as_str(),
            &path,
            None,
        )
        .await
    {
        Ok(()) => next.run(req).await,
        Err(e) => ai_execution_api::map_execution_err(e, rid),
    }
}

fn is_heavy_non_critical_compute_path(method: &Method, path: &str) -> bool {
    if path.starts_with("/api/v1/admin/backups/")
        || path.starts_with("/api/v1/admin/status")
        || path.starts_with("/api/v1/admin/alerts")
        || path.starts_with("/api/v1/admin/logs")
        || path.starts_with("/api/v1/admin/audit")
        || path.starts_with("/api/v1/auth/")
    {
        return false;
    }
    path.ends_with("/export/pdf")
        || path.ends_with("/export/docx")
        || path.ends_with("/preview-pages")
        || path.contains("/recalc")
        || path.contains("/print")
        || path.starts_with("/api/v1/ai/embeddings/rebuild")
        || path.starts_with("/api/v1/ai/embeddings/index")
        || path.contains("/ai/autofill")
        || path.contains("/ai/insights")
        || path.contains("/ai/file-analysis")
        || path.ends_with("/search/rebuild")
        || (*method == Method::POST
            && (path.ends_with("/open-workbook")
                || path.ends_with("/workbooks/import/xlsx")
                || (path.contains("/workbooks/") && path.ends_with("/jobs"))
                || (path.contains("/import-sessions/")
                    && (path.ends_with("/inspect")
                        || path.ends_with("/plan")
                        || path.ends_with("/publish")))))
        || (*method == Method::POST
            && path.starts_with("/api/v1/projects/")
            && path.ends_with("/exports"))
}

fn is_safe_readonly_allowlisted_path(method: &Method, path: &str) -> bool {
    path.starts_with("/api/v1/auth/")
        || path.starts_with("/api/v1/admin/backups/restore/")
        || (path.starts_with("/api/v1/admin/backups/")
            && (path.ends_with("/restore-drill")
                || path.ends_with("/restore-execute")
                || path.ends_with("/verify")
                || path.ends_with("/offline-verify")))
        || path == "/api/v1/admin/backups/prune"
        || path == "/api/v1/admin/storage/gc"
        || path.starts_with("/api/v1/admin/status")
        || path.starts_with("/api/v1/admin/alerts")
        || path == "/api/v1/uploads/cleanup-expired"
        || (path.contains("/uploads/") && path.ends_with("/cancel"))
        || (*method == Method::POST
            && (path.ends_with("/query") || path == "/api/v1/ai/embeddings/search"))
        || *method == Method::DELETE
}

struct ActiveHttpGuard {
    counter: Arc<std::sync::atomic::AtomicUsize>,
    last_activity_ms: Arc<std::sync::atomic::AtomicI64>,
}

impl ActiveHttpGuard {
    fn new(svc: &auth_api::AppServices) -> Self {
        svc.active_http_requests.fetch_add(1, Ordering::AcqRel);
        svc.last_activity_ms
            .store(auth_api::now_ms(), Ordering::Release);
        Self {
            counter: svc.active_http_requests.clone(),
            last_activity_ms: svc.last_activity_ms.clone(),
        }
    }
}

impl Drop for ActiveHttpGuard {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::AcqRel);
        self.last_activity_ms
            .store(auth_api::now_ms(), Ordering::Release);
    }
}

/// Telemetry recording + live safe read-only / memory-pressure / degraded-compute guard (T151/T157).
async fn ops_telemetry_and_degraded_gate(
    State(state): State<WebState>,
    req: Request,
    next: Next,
) -> Response {
    let path = req.uri().path().to_owned();
    let _active_guard = state.services.as_deref().map(ActiveHttpGuard::new);
    if !path.starts_with("/api/v1/") {
        return next.run(req).await;
    }
    let method = req.method().clone();
    let rid = auth_api::request_id(req.headers());
    let started = std::time::Instant::now();

    let is_mutation = matches!(
        method,
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    );
    if let Some(ref svc) = state.services
        && is_mutation
        && !is_safe_readonly_allowlisted_path(&method, &path)
        && let Some((code, detail)) = svc.ops_status.safe_read_only_reason()
    {
        let dur_ms = started.elapsed().as_secs_f64() * 1000.0;
        svc.ops_status.record_http_request(
            &rid,
            method.as_str(),
            &path,
            StatusCode::SERVICE_UNAVAILABLE.as_u16(),
            dur_ms,
            None,
            "storage_readonly_guard",
            &format!(
                "write rejected ({code}): {} {} ({detail})",
                method.as_str(),
                path
            ),
            auth_api::now_ms(),
        );
        let mut resp = auth_api::api_err(
            StatusCode::SERVICE_UNAVAILABLE,
            code,
            "settings.status.error.storage_readonly",
            format!(
                "storage headroom protected ({detail}); login, reads, cleanup, and recovery remain available"
            ),
            rid.clone(),
        );
        resp.headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static("30"));
        if let Ok(hv) = HeaderValue::from_str(&rid) {
            resp.headers_mut().insert("x-request-id", hv);
        }
        return resp;
    }

    if let Some(ref svc) = state.services
        && is_heavy_non_critical_compute_path(&method, &path)
        && let Some((code, detail)) = svc.ops_status.compute_degradation_reason()
    {
        let dur_ms = started.elapsed().as_secs_f64() * 1000.0;
        svc.ops_status.record_http_request(
            &rid,
            method.as_str(),
            &path,
            StatusCode::SERVICE_UNAVAILABLE.as_u16(),
            dur_ms,
            None,
            "degraded_compute_guard",
            &format!(
                "heavy compute paused ({code}): {} {} ({detail})",
                method.as_str(),
                path
            ),
            auth_api::now_ms(),
        );
        let (msg_id, retry_after, msg) = if code == "MEMORY_PRESSURE_PAUSED" {
            (
                "settings.status.error.memory_pressure",
                "5",
                format!(
                    "new heavy jobs are temporarily paused due to memory pressure ({detail}); login, health, normal read/write, and recovery remain available"
                ),
            )
        } else {
            (
                "settings.status.error.compute_degraded",
                "10",
                "non-critical heavy compute is temporarily paused to protect storage headroom; normal CRUD and backup/restore remain available".to_owned(),
            )
        };
        let mut resp = auth_api::api_err(
            StatusCode::SERVICE_UNAVAILABLE,
            code,
            msg_id,
            msg,
            rid.clone(),
        );
        resp.headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static(retry_after));
        if let Ok(hv) = HeaderValue::from_str(&rid) {
            resp.headers_mut().insert("x-request-id", hv);
        }
        return resp;
    }

    let mut resp = next.run(req).await;
    let status = resp.status().as_u16();
    let dur_ms = started.elapsed().as_secs_f64() * 1000.0;
    if let Some(ref svc) = state.services {
        if status < 300
            && (method == Method::DELETE
                || path == "/api/v1/uploads/cleanup-expired"
                || (path.contains("/uploads/") && path.ends_with("/cancel"))
                || path == "/api/v1/admin/storage/gc"
                || path == "/api/v1/admin/backups/prune")
        {
            let _ = svc.governor.refresh_live_storage_usage(true);
        }
        svc.ops_status.record_http_request(
            &rid,
            method.as_str(),
            &path,
            status,
            dur_ms,
            None,
            "http",
            &format!("{} {} -> {}", method.as_str(), path, status),
            auth_api::now_ms(),
        );
    }
    if !resp.headers().contains_key("x-request-id")
        && let Ok(hv) = HeaderValue::from_str(&rid)
    {
        resp.headers_mut().insert("x-request-id", hv);
    }
    resp
}

/// Build the single-port application router with explicit `WebState`.
pub fn build_router_with_state(state: WebState) -> Router {
    let _ = (
        core::any::type_name::<tokio::runtime::Runtime>(),
        core::any::type_name::<tokio_stream::wrappers::BroadcastStream<u8>>(),
        core::any::type_name::<tower::load_shed::LoadShedLayer>(),
        core::any::type_name::<tracing::Span>(),
        nookrel_domain::blake3_hex(b""),
    );
    let gate_state = state.clone();
    let telemetry_state = state.clone();
    Router::new()
        .route("/health/live", get(health_live))
        .route("/health/ready", get(health_ready))
        .route("/api/v1/meta", get(api_meta))
        .merge(auth_api::auth_routes())
        .merge(project_api::project_routes())
        .merge(task_api::task_routes())
        .merge(comment_api::comment_routes())
        .merge(events_api::events_routes())
        .merge(progress_api::progress_routes())
        .merge(activity_api::activity_routes())
        .merge(mine_api::mine_routes())
        .merge(offboarding_api::offboarding_routes())
        .merge(agent_mgmt_api::agent_mgmt_routes())
        .merge(agent_dispatch_api::agent_dispatch_routes())
        .merge(webhook_api::webhook_routes())
        .merge(automation_api::automation_routes())
        .merge(file_api::file_routes())
        .merge(doc_api::doc_routes())
        .merge(table_api::table_routes())
        .merge(workbook_api::workbook_routes())
        .merge(exchange_api::exchange_routes())
        .merge(search_api::search_routes())
        .merge(project_template_api::project_template_routes())
        .merge(project_export_api::project_export_routes())
        .merge(backup_api::backup_routes())
        .merge(ops_status_api::ops_status_routes())
        .merge(tower_migration_api::tower_migration_routes())
        .merge(ai_model_api::ai_model_routes())
        .merge(ai_context_api::ai_context_routes())
        .merge(ai_embeddings_api::ai_embeddings_routes())
        .merge(ai_sessions_api::ai_sessions_routes())
        .merge(ai_file_analysis_api::ai_file_analysis_routes())
        .merge(ai_tools_api::ai_tools_routes())
        .merge(ai_change_plans_api::ai_change_plans_routes())
        .merge(ai_approvals_api::ai_approvals_routes())
        .merge(ai_policy_api::ai_policy_routes())
        .merge(ai_execution_api::ai_execution_routes())
        .merge(ai_planning_api::ai_planning_routes())
        .merge(ai_documents_api::ai_documents_routes())
        .merge(ai_table_blueprints_api::ai_table_blueprints_routes())
        .merge(ai_table_ops_api::ai_table_ops_routes())
        .merge(ai_autofill_api::ai_autofill_routes())
        .merge(ai_workbooks_api::ai_workbooks_routes())
        .merge(ai_insights_api::ai_insights_routes())
        .merge(rest_ext_api::rest_ext_routes())
        .merge(mcp_api::mcp_routes())
        .merge(oauth_api::oauth_routes())
        .route("/internal", any(internal_blocked))
        .route("/internal/{*rest}", any(internal_blocked))
        .fallback(get(static_or_spa))
        .with_state(state)
        .layer(middleware::from_fn_with_state(
            gate_state,
            browser_agent_write_gate,
        ))
        .layer(middleware::from_fn_with_state(
            telemetry_state,
            ops_telemetry_and_degraded_gate,
        ))
        .layer(RequestBodyLimitLayer::new(5 * 1024 * 1024))
}

/// Build the application router with default ready state.
pub fn build_router() -> Router {
    build_router_with_state(WebState::default())
}

/// Load a `rustls::ServerConfig` (TLS 1.2 + 1.3 via `ring`) from PEM certificate and private key files.
pub fn load_tls_server_config(
    cert_path: &Path,
    key_path: &Path,
) -> Result<Arc<rustls::ServerConfig>, String> {
    let cert_file = File::open(cert_path).map_err(|e| format!("open cert failed: {e}"))?;
    let mut cert_reader = BufReader::new(cert_file);
    let certs: Vec<_> = rustls_pemfile::certs(&mut cert_reader)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("parse cert failed: {e}"))?;
    if certs.is_empty() {
        return Err("no certificates found in PEM file".to_owned());
    }

    let key_file = File::open(key_path).map_err(|e| format!("open key failed: {e}"))?;
    let mut key_reader = BufReader::new(key_file);
    let key = rustls_pemfile::private_key(&mut key_reader)
        .map_err(|e| format!("parse private key failed: {e}"))?
        .ok_or_else(|| "no private key found in PEM file".to_owned())?;

    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("tls versions failed: {e}"))?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| format!("tls cert/key mismatch: {e}"))?;

    Ok(Arc::new(config))
}

/// Async TLS stream wrapping `tokio::net::TcpStream` + `rustls::ServerConnection`.
pub struct TlsStream {
    io: tokio::net::TcpStream,
    conn: rustls::ServerConnection,
    eof: bool,
}

impl TlsStream {
    pub fn new(
        io: tokio::net::TcpStream,
        config: Arc<rustls::ServerConfig>,
    ) -> Result<Self, std::io::Error> {
        let conn = rustls::ServerConnection::new(config)
            .map_err(|e| std::io::Error::other(format!("tls init failed: {e}")))?;
        Ok(Self {
            io,
            conn,
            eof: false,
        })
    }
}

struct PollReadAdapter<'a, 'b> {
    io: std::pin::Pin<&'a mut tokio::net::TcpStream>,
    cx: &'a mut std::task::Context<'b>,
}

impl std::io::Read for PollReadAdapter<'_, '_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let mut read_buf = tokio::io::ReadBuf::new(buf);
        match tokio::io::AsyncRead::poll_read(self.io.as_mut(), self.cx, &mut read_buf) {
            std::task::Poll::Ready(Ok(())) => Ok(read_buf.filled().len()),
            std::task::Poll::Ready(Err(e)) => Err(e),
            std::task::Poll::Pending => Err(std::io::Error::from(std::io::ErrorKind::WouldBlock)),
        }
    }
}

struct PollWriteAdapter<'a, 'b> {
    io: std::pin::Pin<&'a mut tokio::net::TcpStream>,
    cx: &'a mut std::task::Context<'b>,
}

impl std::io::Write for PollWriteAdapter<'_, '_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match tokio::io::AsyncWrite::poll_write(self.io.as_mut(), self.cx, buf) {
            std::task::Poll::Ready(r) => r,
            std::task::Poll::Pending => Err(std::io::Error::from(std::io::ErrorKind::WouldBlock)),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match tokio::io::AsyncWrite::poll_flush(self.io.as_mut(), self.cx) {
            std::task::Poll::Ready(r) => r,
            std::task::Poll::Pending => Err(std::io::Error::from(std::io::ErrorKind::WouldBlock)),
        }
    }
}

impl TlsStream {
    fn drain_write(
        &mut self,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        while self.conn.wants_write() {
            let mut writer = PollWriteAdapter {
                io: std::pin::Pin::new(&mut self.io),
                cx,
            };
            match self.conn.write_tls(&mut writer) {
                Ok(0) => {
                    return std::task::Poll::Ready(Err(std::io::Error::from(
                        std::io::ErrorKind::WriteZero,
                    )));
                }
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    return std::task::Poll::Pending;
                }
                Err(e) => return std::task::Poll::Ready(Err(e)),
            }
        }
        std::task::Poll::Ready(Ok(()))
    }
}

impl tokio::io::AsyncRead for TlsStream {
    fn poll_read(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        use std::io::Read as _;
        let this = self.get_mut();
        loop {
            if this.conn.wants_write() {
                match this.drain_write(cx) {
                    std::task::Poll::Ready(Ok(())) => {}
                    std::task::Poll::Ready(Err(e)) => return std::task::Poll::Ready(Err(e)),
                    std::task::Poll::Pending => return std::task::Poll::Pending,
                }
            }
            let mut tmp = [0u8; 4096];
            let max_len = buf.remaining().min(tmp.len());
            match this.conn.reader().read(&mut tmp[..max_len]) {
                Ok(0) => {
                    if this.eof {
                        return std::task::Poll::Ready(Ok(()));
                    }
                }
                Ok(n) => {
                    buf.put_slice(&tmp[..n]);
                    return std::task::Poll::Ready(Ok(()));
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(e) => return std::task::Poll::Ready(Err(e)),
            }
            if !this.conn.wants_read() {
                return std::task::Poll::Ready(Ok(()));
            }
            let read_res = {
                let mut reader = PollReadAdapter {
                    io: std::pin::Pin::new(&mut this.io),
                    cx,
                };
                this.conn.read_tls(&mut reader)
            };
            match read_res {
                Ok(0) => {
                    this.eof = true;
                    return std::task::Poll::Ready(Ok(()));
                }
                Ok(_) => {
                    if let Err(e) = this.conn.process_new_packets() {
                        let _ = this.drain_write(cx);
                        return std::task::Poll::Ready(Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            format!("tls protocol error: {e}"),
                        )));
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    return std::task::Poll::Pending;
                }
                Err(e) => return std::task::Poll::Ready(Err(e)),
            }
        }
    }
}

impl tokio::io::AsyncWrite for TlsStream {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        use std::io::Write as _;
        if self.conn.wants_write() {
            match self.drain_write(cx) {
                std::task::Poll::Ready(Ok(())) => {}
                std::task::Poll::Ready(Err(e)) => return std::task::Poll::Ready(Err(e)),
                std::task::Poll::Pending => return std::task::Poll::Pending,
            }
        }
        let n = self.conn.writer().write(buf)?;
        match self.drain_write(cx) {
            std::task::Poll::Ready(Ok(())) | std::task::Poll::Pending => {
                std::task::Poll::Ready(Ok(n))
            }
            std::task::Poll::Ready(Err(e)) => std::task::Poll::Ready(Err(e)),
        }
    }

    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match self.drain_write(cx) {
            std::task::Poll::Ready(Ok(())) => {
                tokio::io::AsyncWrite::poll_flush(std::pin::Pin::new(&mut self.io), cx)
            }
            other => other,
        }
    }

    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        self.conn.send_close_notify();
        match self.drain_write(cx) {
            std::task::Poll::Ready(Ok(())) => {
                tokio::io::AsyncWrite::poll_shutdown(std::pin::Pin::new(&mut self.io), cx)
            }
            other => other,
        }
    }
}

/// Axum listener serving direct TLS 1.2/1.3 using `rustls::ServerConfig`.
pub struct TlsListener {
    inner: tokio::net::TcpListener,
    config: Arc<rustls::ServerConfig>,
}

impl TlsListener {
    pub fn new(inner: tokio::net::TcpListener, config: Arc<rustls::ServerConfig>) -> Self {
        Self { inner, config }
    }
}

impl axum::serve::Listener for TlsListener {
    type Io = TlsStream;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            match self.inner.accept().await {
                Ok((stream, addr)) => match TlsStream::new(stream, self.config.clone()) {
                    Ok(tls) => return (tls, addr),
                    Err(e) => {
                        tracing::warn!("tls accept init failed from {addr}: {e}");
                    }
                },
                Err(e) => {
                    tracing::warn!("tcp accept error: {e}");
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                }
            }
        }
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        self.inner.local_addr()
    }
}

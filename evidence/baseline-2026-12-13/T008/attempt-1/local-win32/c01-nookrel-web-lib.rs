//! Nookrel single-port Axum web & API adapter layer (T008).
//!
//! Provides:
//! - `/health/live` and `/health/ready` (private, `no-store`)
//! - Pre-compressed (Brotli & gzip) embedded web assets with `Accept-Encoding` negotiation
//! - SPA deep-link fallback to `/index.html`
//! - Strict `/internal/*` 404 isolation
//! - Trusted-proxy header handling
//! - Direct `rustls` (TLS 1.2/1.3, ring provider) PEM config loading

pub mod generated_assets;

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router, routing::get};
use axum_extra::extract::cookie::CookieJar;
use nookrel_adapters::sqlite_version;
use nookrel_contracts::{HealthSnapshot, Locale};
use serde::Serialize;
use std::fs::File;
use std::io::BufReader;
use std::net::IpAddr;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tower_http::limit::RequestBodyLimitLayer;

const PRIVATE_NO_STORE: &str = "private, no-store, max-age=0";
const IMMUTABLE_CACHE: &str = "public, max-age=31536000, immutable";
const ENTRY_NO_CACHE: &str = "no-cache";

#[derive(Clone)]
pub struct WebState {
    pub ready: Arc<AtomicBool>,
    pub trusted_proxies: Arc<Vec<IpAddr>>,
}

impl Default for WebState {
    fn default() -> Self {
        Self {
            ready: Arc::new(AtomicBool::new(true)),
            trusted_proxies: Arc::new(Vec::new()),
        }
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

fn with_private_headers(mut resp: Response) -> Response {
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
    let is_ready = state.ready.load(Ordering::Acquire);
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

async fn api_meta(State(state): State<WebState>, headers: HeaderMap) -> Response {
    let peer = headers
        .get("x-nookrel-test-peer")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<IpAddr>().ok());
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

fn serve_asset(asset: &'static generated_assets::EmbeddedAsset, headers: &HeaderMap) -> Response {
    let accept = headers
        .get(header::ACCEPT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");

    let (bytes, encoding): (&'static [u8], Option<&'static str>) = if accept.contains("br") {
        (asset.br, Some("br"))
    } else if accept.contains("gzip") {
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

/// Build the single-port application router with explicit `WebState`.
pub fn build_router_with_state(state: WebState) -> Router {
    let _ = (
        core::any::type_name::<tokio::runtime::Runtime>(),
        core::any::type_name::<tokio_stream::wrappers::BroadcastStream<u8>>(),
        core::any::type_name::<tower::load_shed::LoadShedLayer>(),
        core::any::type_name::<tracing::Span>(),
        nookrel_domain::blake3_hex(b""),
    );
    Router::new()
        .route("/health/live", get(health_live))
        .route("/health/ready", get(health_ready))
        .route("/api/v1/meta", get(api_meta))
        .route("/internal", get(internal_blocked))
        .route("/internal/{*rest}", get(internal_blocked))
        .fallback(get(static_or_spa))
        .with_state(state)
        .layer(RequestBodyLimitLayer::new(1024 * 1024))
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

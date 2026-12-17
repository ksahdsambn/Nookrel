//! Nookrel single-process modular monolith entry point (T008).

use nookrel_adapters::account_recovery::SmtpConfig;
use nookrel_adapters::ai_models::master_keyring_from_material;
use nookrel_adapters::config::{RuntimeConfig, load_restricted_master_key, verify_and_lock_volume};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::object_gc::run_gc_objects_cli_json;
use nookrel_adapters::sqlite_version;
use nookrel_adapters::volume_migration::run_migrate_volume_cli_json;
use nookrel_contracts::Locale;
use nookrel_domain::blake3_hex;
use nookrel_web::auth_api::AppServices;
use nookrel_web::{PeerAddr, TlsListener, WebState, build_router_with_state, load_tls_server_config};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{IpAddr, TcpStream};
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

fn run_healthcheck(url: &str) -> ExitCode {
    let rest = url.strip_prefix("http://").unwrap_or(url);
    let (host_port, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/health/ready"),
    };
    let mut stream = match TcpStream::connect(host_port) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("healthcheck connect failed: {e}");
            return ExitCode::FAILURE;
        }
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
    let req = format!("GET {path} HTTP/1.1\r\nHost: {host_port}\r\nConnection: close\r\n\r\n");
    if stream.write_all(req.as_bytes()).is_err() {
        return ExitCode::FAILURE;
    }
    let mut buf = [0u8; 256];
    match stream.read(&mut buf) {
        Ok(n) if n > 0 => {
            let head = String::from_utf8_lossy(&buf[..n]);
            if head.starts_with("HTTP/1.1 200") || head.starts_with("HTTP/1.0 200") {
                ExitCode::SUCCESS
            } else {
                eprintln!("healthcheck non-200: {}", head.lines().next().unwrap_or(""));
                ExitCode::FAILURE
            }
        }
        _ => ExitCode::FAILURE,
    }
}

fn parse_trusted_proxies(env: &BTreeMap<String, String>) -> Vec<IpAddr> {
    env.get("NOOKREL_TRUSTED_PROXIES")
        .map(|raw| {
            raw.split(',')
                .filter_map(|s| s.trim().parse::<IpAddr>().ok())
                .collect()
        })
        .unwrap_or_default()
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).is_some_and(|a| a == "--version") {
        println!(
            "nookrel {} (default_locale={}, sqlite={})",
            env!("CARGO_PKG_VERSION"),
            Locale::DEFAULT.as_tag(),
            sqlite_version(),
        );
        return ExitCode::SUCCESS;
    }
    if args.get(1).is_some_and(|a| a == "--healthcheck") {
        let url = args
            .get(2)
            .map(String::as_str)
            .unwrap_or("http://127.0.0.1:8080/health/ready");
        return run_healthcheck(url);
    }
    if args.get(1).is_some_and(|a| a == "gc-objects") {
        let Ok(rt) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            eprintln!("{{\"ok\":false,\"code\":\"RUNTIME_ERROR\",\"error\":\"failed to build runtime\"}}");
            return ExitCode::FAILURE;
        };
        return match rt.block_on(run_gc_objects_cli_json(&args[2..])) {
            Ok(json) => {
                println!("{json}");
                ExitCode::SUCCESS
            }
            Err(err_json) => {
                eprintln!("{err_json}");
                ExitCode::FAILURE
            }
        };
    }
    if args.get(1).is_some_and(|a| a == "migrate-volume") {
        let Ok(rt) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            eprintln!("{{\"ok\":false,\"code\":\"RUNTIME_ERROR\",\"error\":\"failed to build runtime\"}}");
            return ExitCode::FAILURE;
        };
        return match rt.block_on(run_migrate_volume_cli_json(&args[2..])) {
            Ok(json) => {
                println!("{json}");
                ExitCode::SUCCESS
            }
            Err(err_json) => {
                eprintln!("{err_json}");
                ExitCode::FAILURE
            }
        };
    }

    let _ = (
        core::any::type_name::<tracing::Span>(),
        core::any::type_name::<tracing_subscriber::EnvFilter>(),
        blake3_hex(b""),
    );

    let env_map: BTreeMap<String, String> = std::env::vars().collect();
    let cfg = match env_map.get("NOOKREL_CONFIG_FILE") {
        Some(p) => RuntimeConfig::load_from_json_file(Path::new(p), &env_map),
        None => RuntimeConfig::load(None, &env_map),
    };
    let cfg = match cfg {
        Ok(c) => c,
        Err(e) => {
            eprintln!("nookrel startup config error: {e}");
            return ExitCode::FAILURE;
        }
    };

    let master_key_material =
        match load_restricted_master_key(&cfg.master_key_file, &cfg.data_dir, &cfg.backup_dir) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("nookrel startup master key error: {e}");
                return ExitCode::FAILURE;
            }
        };
    let master_keyring = master_keyring_from_material(&master_key_material);

    // Optional direct TLS certificate configuration (both cert & key must be set together).
    let tls_config = match (
        env_map.get("NOOKREL_TLS_CERT_FILE"),
        env_map.get("NOOKREL_TLS_KEY_FILE"),
    ) {
        (Some(cert), Some(key)) => match load_tls_server_config(Path::new(cert), Path::new(key)) {
            Ok(c) => Some(c),
            Err(e) => {
                eprintln!("nookrel startup tls error: {e}");
                return ExitCode::FAILURE;
            }
        },
        (Some(_), None) | (None, Some(_)) => {
            eprintln!(
                "nookrel startup tls error: NOOKREL_TLS_CERT_FILE and NOOKREL_TLS_KEY_FILE must both be set"
            );
            return ExitCode::FAILURE;
        }
        (None, None) => None,
    };

    let (_lock_guard, vol_id) = match verify_and_lock_volume(&cfg) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("nookrel startup volume error: {e}");
            return ExitCode::FAILURE;
        }
    };

    // Open SQLite pool and run all migrations BEFORE marking service ready (T009 / PRD 13.3).
    let ready = Arc::new(AtomicBool::new(false));
    let db_path = cfg.data_dir.join("nookrel.db");
    let db_pool = match DbPool::open(
        &db_path,
        cfg.budget.db_read_threads,
        cfg.budget.max_queue_depth,
    ) {
        Ok(pool) => pool,
        Err(e) => {
            eprintln!("nookrel startup db/migration error: {e}");
            return ExitCode::FAILURE;
        }
    };
    ready.store(true, Ordering::Release);

    let rt = match cfg.budget.build_tokio_runtime() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("nookrel startup runtime error: {e}");
            return ExitCode::FAILURE;
        }
    };

    let smtp_cfg = env_map.get("NOOKREL_SMTP_HOST").and_then(|host| {
        let host = host.trim();
        if host.is_empty() {
            return None;
        }
        let port = env_map
            .get("NOOKREL_SMTP_PORT")
            .and_then(|p| p.trim().parse::<u16>().ok())
            .unwrap_or(1025);
        let from_addr = env_map
            .get("NOOKREL_SMTP_FROM")
            .cloned()
            .unwrap_or_else(|| "noreply@nookrel.local".to_owned());
        let base_url = env_map
            .get("NOOKREL_EXTERNAL_URL")
            .cloned()
            .unwrap_or_else(|| format!("http://{}", cfg.listen_addr));
        Some(SmtpConfig {
            host: host.to_owned(),
            port,
            from_addr,
            base_url,
        })
    });
    let owner_init_token = env_map
        .get("NOOKREL_OWNER_INIT_TOKEN")
        .map(String::as_str)
        .filter(|s| !s.trim().is_empty());
    let secure_cookies = tls_config.is_some()
        || env_map
            .get("NOOKREL_EXTERNAL_URL")
            .is_some_and(|u| u.trim().starts_with("https://"));
    let external_origin = env_map
        .get("NOOKREL_EXTERNAL_URL")
        .map(|s| s.trim().trim_end_matches('/').to_owned())
        .filter(|s| !s.is_empty());

    let db_arc = db_pool;
    let services = match rt.block_on(AppServices::new_with_master_key(
        db_arc.clone(),
        cfg.data_dir.join("state"),
        owner_init_token,
        secure_cookies,
        external_origin,
        smtp_cfg,
        master_keyring,
    )) {
        Ok(s) => Arc::new(s),
        Err(e) => {
            eprintln!("nookrel startup services error: {e}");
            return ExitCode::FAILURE;
        }
    };

    let probe_db_path = db_path.clone();
    let probe_pool = db_arc.clone();
    let state = WebState {
        ready: ready.clone(),
        trusted_proxies: Arc::new(parse_trusted_proxies(&env_map)),
        readiness_probe: Some(Arc::new(move || {
            probe_db_path.is_file() && probe_pool.is_healthy()
        })),
        services: Some(services),
        allow_test_fault_injection: false,
    };
    let app = build_router_with_state(state);

    let res = rt.block_on(async move {
        let listener = tokio::net::TcpListener::bind(cfg.listen_addr)
            .await
            .map_err(|e| format!("bind {} failed: {e}", cfg.listen_addr))?;
        let proto = if tls_config.is_some() { "https" } else { "http" };
        println!(
            "nookrel {} listening on {}://{} (instance={}, env={:?}, sqlite={})",
            env!("CARGO_PKG_VERSION"),
            proto,
            cfg.listen_addr,
            vol_id.instance_id,
            vol_id.environment,
            sqlite_version(),
        );
        let svc = app.into_make_service_with_connect_info::<PeerAddr>();
        let shutdown = async move {
            shutdown_signal().await;
            ready.store(false, Ordering::Release);
        };
        if let Some(tls) = tls_config {
            let tls_listener = TlsListener::new(listener, tls);
            axum::serve(tls_listener, svc)
                .with_graceful_shutdown(shutdown)
                .await
                .map_err(|e| format!("serve tls error: {e}"))
        } else {
            axum::serve(listener, svc)
                .with_graceful_shutdown(shutdown)
                .await
                .map_err(|e| format!("serve error: {e}"))
        }
    });
    drop(db_arc);

    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("nookrel runtime error: {e}");
            ExitCode::FAILURE
        }
    }
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}

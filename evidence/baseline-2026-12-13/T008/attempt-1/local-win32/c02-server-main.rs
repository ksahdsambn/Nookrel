//! Nookrel single-process modular monolith entry point (T008).

use nookrel_adapters::config::{RuntimeConfig, load_restricted_master_key, verify_and_lock_volume};
use nookrel_adapters::sqlite_version;
use nookrel_contracts::Locale;
use nookrel_domain::blake3_hex;
use nookrel_web::{WebState, build_router_with_state, load_tls_server_config};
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

    if let Err(e) = load_restricted_master_key(&cfg.master_key_file, &cfg.data_dir, &cfg.backup_dir)
    {
        eprintln!("nookrel startup master key error: {e}");
        return ExitCode::FAILURE;
    }

    // Optional direct TLS certificate validation when configured.
    if let (Some(cert), Some(key)) = (
        env_map.get("NOOKREL_TLS_CERT_FILE"),
        env_map.get("NOOKREL_TLS_KEY_FILE"),
    ) && let Err(e) = load_tls_server_config(Path::new(cert), Path::new(key))
    {
        eprintln!("nookrel startup tls error: {e}");
        return ExitCode::FAILURE;
    }

    let (_lock_guard, vol_id) = match verify_and_lock_volume(&cfg) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("nookrel startup volume error: {e}");
            return ExitCode::FAILURE;
        }
    };

    let rt = match cfg.budget.build_tokio_runtime() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("nookrel startup runtime error: {e}");
            return ExitCode::FAILURE;
        }
    };

    let ready = Arc::new(AtomicBool::new(true));
    let state = WebState {
        ready: ready.clone(),
        trusted_proxies: Arc::new(parse_trusted_proxies(&env_map)),
    };
    let app = build_router_with_state(state);

    let res = rt.block_on(async move {
        let listener = tokio::net::TcpListener::bind(cfg.listen_addr)
            .await
            .map_err(|e| format!("bind {} failed: {e}", cfg.listen_addr))?;
        println!(
            "nookrel {} listening on {} (instance={}, env={:?}, sqlite={})",
            env!("CARGO_PKG_VERSION"),
            cfg.listen_addr,
            vol_id.instance_id,
            vol_id.environment,
            sqlite_version(),
        );
        axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                shutdown_signal().await;
                ready.store(false, Ordering::Release);
            })
            .await
            .map_err(|e| format!("serve error: {e}"))
    });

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

//! Nookrel single-process modular monolith entry point (T008).

use nookrel_adapters::account_recovery::SmtpConfig;
use nookrel_adapters::ai_models::master_keyring_from_material;
use nookrel_adapters::config::{
    Environment, FileConfig, RuntimeConfig, load_restricted_master_key,
    validate_and_load_backup_key, verify_and_lock_volume,
};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::limits::LiveStorageConfig;
use nookrel_adapters::object_gc::run_gc_objects_cli_json;
use nookrel_adapters::observability::redact_secrets;
use nookrel_adapters::sqlite_version;
use nookrel_adapters::volume_migration::run_migrate_volume_cli_json;
use nookrel_contracts::Locale;
use nookrel_domain::blake3_hex;
use nookrel_web::auth_api::AppServices;
use nookrel_web::{
    PeerAddr, TlsListener, WebState, build_router_with_state, load_tls_server_config,
};
use std::collections::BTreeMap;
use std::io::{self, Read, Write};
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

#[cfg(target_os = "linux")]
fn disable_transparent_hugepages() {
    // Linux <sys/prctl.h>: PR_SET_THP_DISABLE = 41 (unprivileged since Linux 3.15).
    // Prevents kernel `khugepaged` (when host THP is `[always]` with `max_ptes_none=511`)
    // from collapsing `malloc_trim(0)`/`MADV_DONTNEED` sparse heap holes back into 2 MiB
    // `AnonHugePages`, which otherwise re-inflates idle `VmRSS` by +5–8 MiB between trim ticks.
    const PR_SET_THP_DISABLE: std::ffi::c_int = 41;
    unsafe extern "C" {
        fn prctl(
            option: std::ffi::c_int,
            arg2: std::ffi::c_ulong,
            arg3: std::ffi::c_ulong,
            arg4: std::ffi::c_ulong,
            arg5: std::ffi::c_ulong,
        ) -> std::ffi::c_int;
    }
    // SAFETY: `prctl(PR_SET_THP_DISABLE, 1, 0, 0, 0)` passes scalar integer flags only
    // and sets `MMF_DISABLE_THP` on the current process's `mm_struct`.
    unsafe {
        let _ = prctl(PR_SET_THP_DISABLE, 1, 0, 0, 0);
    }
}

#[cfg(not(target_os = "linux"))]
fn disable_transparent_hugepages() {}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn tune_glibc_allocator_for_low_rss() {
    // glibc <malloc.h> constants on Linux:
    // M_TRIM_THRESHOLD = -1, M_MMAP_THRESHOLD = -3, M_ARENA_MAX = -8.
    // Fixing M_MMAP_THRESHOLD disables glibc's dynamic mmap-threshold auto-growth, which
    // otherwise climbs up to 32 MiB after the first 19 MiB OWASP Argon2id scratchpad drop
    // and traps subsequent Argon2id buffers in secondary thread arenas indefinitely.
    const M_TRIM_THRESHOLD: std::ffi::c_int = -1;
    const M_MMAP_THRESHOLD: std::ffi::c_int = -3;
    const M_ARENA_MAX: std::ffi::c_int = -8;
    const THRESHOLD_BYTES: std::ffi::c_int = 128 * 1024;
    unsafe extern "C" {
        fn mallopt(param: std::ffi::c_int, value: std::ffi::c_int) -> std::ffi::c_int;
    }
    // SAFETY: Standard glibc process-startup allocator tuning before threads/allocations spawn.
    unsafe {
        let _ = mallopt(M_MMAP_THRESHOLD, THRESHOLD_BYTES);
        let _ = mallopt(M_TRIM_THRESHOLD, THRESHOLD_BYTES);
        let _ = mallopt(M_ARENA_MAX, 2);
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn tune_glibc_allocator_for_low_rss() {}

struct RedactingStderrWriter {
    buf: Vec<u8>,
}

impl Write for RedactingStderrWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.buf.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if !self.buf.is_empty() {
            let text = String::from_utf8_lossy(&self.buf);
            let sanitized = redact_secrets(&text);
            let mut err = io::stderr().lock();
            err.write_all(sanitized.as_bytes())?;
            err.flush()?;
            self.buf.clear();
        }
        Ok(())
    }
}

impl Drop for RedactingStderrWriter {
    fn drop(&mut self) {
        let _ = self.flush();
    }
}

fn init_tracing_subscriber(log_level: &str) {
    let filter_spec = log_level.trim();
    let env_filter = tracing_subscriber::EnvFilter::try_new(if filter_spec.is_empty() {
        "warn"
    } else {
        filter_spec
    })
    .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(env_filter)
        .with_target(false)
        .with_ansi(false)
        .with_writer(|| RedactingStderrWriter {
            buf: Vec::with_capacity(256),
        })
        .try_init();
}

fn generate_one_time_bootstrap_token() -> Result<String, String> {
    let mut raw = [0u8; 24];
    nookrel_adapters::fill_random(&mut raw)
        .map_err(|e| format!("CSPRNG failed generating bootstrap token: {e}"))?;
    let mut out = String::with_capacity(7 + 48);
    out.push_str("nkinit_");
    for b in raw {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

fn main() -> ExitCode {
    disable_transparent_hugepages();
    tune_glibc_allocator_for_low_rss();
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
            eprintln!(
                "{{\"ok\":false,\"code\":\"RUNTIME_ERROR\",\"error\":\"failed to build runtime\"}}"
            );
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
            eprintln!(
                "{{\"ok\":false,\"code\":\"RUNTIME_ERROR\",\"error\":\"failed to build runtime\"}}"
            );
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

    let _ = blake3_hex(b"");

    let env_map: BTreeMap<String, String> = std::env::vars().collect();
    let file_cfg: Option<FileConfig> = match env_map.get("NOOKREL_CONFIG_FILE") {
        Some(p) => match FileConfig::load_file(Path::new(p)) {
            Ok(fc) => Some(fc),
            Err(e) => {
                eprintln!("nookrel startup config error: {e}");
                return ExitCode::FAILURE;
            }
        },
        None => None,
    };
    let cfg = match RuntimeConfig::load(file_cfg.as_ref(), &env_map) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("nookrel startup config error: {e}");
            return ExitCode::FAILURE;
        }
    };
    init_tracing_subscriber(&cfg.log_level);

    let master_key_material =
        match load_restricted_master_key(&cfg.master_key_file, &cfg.data_dir, &cfg.backup_dir) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("nookrel startup master key error: {e}");
                return ExitCode::FAILURE;
            }
        };
    if let Err(e) = validate_and_load_backup_key(
        cfg.backup_key_file.as_deref(),
        &cfg.master_key_file,
        &cfg.data_dir,
        &cfg.backup_dir,
        cfg.environment,
    ) {
        eprintln!("nookrel startup backup key error: {e}");
        return ExitCode::FAILURE;
    }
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

    let direct_tls = tls_config.is_some();
    let has_explicit_ext_url =
        RuntimeConfig::has_explicit_external_url(file_cfg.as_ref(), &env_map);
    let default_proto = if direct_tls { "https" } else { "http" };
    let effective_base_url = if has_explicit_ext_url {
        cfg.external_url.trim().trim_end_matches('/').to_owned()
    } else {
        format!("{default_proto}://{}", cfg.listen_addr)
    };

    let smtp_cfg = env_map.get("NOOKREL_SMTP_HOST").and_then(|host| {
        let host = host.trim();
        if host.is_empty() {
            return None;
        }
        let tls_mode = env_map
            .get("NOOKREL_SMTP_TLS_MODE")
            .map(|m| m.trim().to_ascii_lowercase())
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| "none".to_owned());
        let default_port = match tls_mode.as_str() {
            "smtps" | "tls" | "ssl" => 465,
            "starttls" => 587,
            _ => 1025,
        };
        let port = env_map
            .get("NOOKREL_SMTP_PORT")
            .and_then(|p| p.trim().parse::<u16>().ok())
            .unwrap_or(default_port);
        let from_addr = env_map
            .get("NOOKREL_SMTP_FROM")
            .cloned()
            .unwrap_or_else(|| "noreply@nookrel.local".to_owned());
        let username = env_map
            .get("NOOKREL_SMTP_USERNAME")
            .or_else(|| env_map.get("NOOKREL_SMTP_USER"))
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        let password = env_map
            .get("NOOKREL_SMTP_PASSWORD")
            .or_else(|| env_map.get("NOOKREL_SMTP_PASS"))
            .cloned()
            .filter(|s| !s.is_empty());
        Some(SmtpConfig {
            host: host.to_owned(),
            port,
            from_addr,
            base_url: effective_base_url.clone(),
            tls_mode,
            username,
            password,
        })
    });

    let env_init_token = env_map
        .get("NOOKREL_OWNER_INIT_TOKEN")
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let is_already_initialized = rt
        .block_on(db_pool.read(|conn| {
            let n: i64 = conn
                .query_row("SELECT COUNT(*) FROM teams WHERE id = 1", [], |r| r.get(0))
                .unwrap_or(0);
            Ok(n > 0)
        }))
        .unwrap_or(false);
    let generated_init_token = if env_init_token.is_none() && !is_already_initialized {
        match generate_one_time_bootstrap_token() {
            Ok(tok) => {
                println!(
                    "nookrel first-time setup: instance is uninitialized; one-time owner init token: {tok}"
                );
                Some(tok)
            }
            Err(e) => {
                eprintln!("nookrel startup bootstrap token error: {e}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        None
    };
    let effective_owner_init_token = env_init_token
        .as_deref()
        .or(generated_init_token.as_deref());

    let secure_cookies =
        direct_tls || (has_explicit_ext_url && cfg.external_url.trim().starts_with("https://"));
    let external_origin = if has_explicit_ext_url {
        Some(cfg.external_url.trim().trim_end_matches('/').to_owned())
    } else {
        None
    };

    let storage_quota_bytes = env_map
        .get("NOOKREL_STORAGE_QUOTA_BYTES")
        .and_then(|s| s.trim().parse::<u64>().ok())
        .filter(|&v| v > 0);
    let idle_maint_secs = env_map
        .get("NOOKREL_IDLE_MAINTENANCE_SECS")
        .and_then(|s| s.trim().parse::<u64>().ok())
        .map(|v| v.clamp(5, 300))
        .unwrap_or(30);

    let db_arc = db_pool;
    let state_dir = cfg.data_dir.join("state");
    let services = match rt.block_on(AppServices::new_with_budget_and_keys(
        db_arc.clone(),
        &state_dir,
        effective_owner_init_token,
        secure_cookies,
        external_origin,
        smtp_cfg,
        master_keyring,
        cfg.budget.clone(),
        storage_quota_bytes,
        Some(cfg.backup_dir.clone()),
        cfg.backup_key_file.clone(),
        Some(cfg.environment),
        direct_tls,
    )) {
        Ok(s) => Arc::new(s),
        Err(e) => {
            eprintln!("nookrel startup services error: {e}");
            return ExitCode::FAILURE;
        }
    };

    // Wire live filesystem / configured storage-quota monitoring on the production server.
    services.governor.configure_live_storage(LiveStorageConfig {
        data_dir: cfg.data_dir.clone(),
        state_dir: state_dir.clone(),
        backup_dir: Some(cfg.backup_dir.clone()),
        quota_bytes: storage_quota_bytes,
        refresh_interval: if storage_quota_bytes.is_some() {
            Duration::from_millis(500)
        } else {
            Duration::from_secs(5)
        },
    });

    let probe_db_path = db_path.clone();
    let probe_pool = db_arc.clone();
    let state = WebState {
        ready: ready.clone(),
        trusted_proxies: Arc::new(parse_trusted_proxies(&env_map)),
        readiness_probe: Some(Arc::new(move || {
            probe_db_path.is_file() && probe_pool.is_healthy()
        })),
        services: Some(services.clone()),
        allow_test_fault_injection: matches!(cfg.environment, Environment::Test),
    };
    let app = build_router_with_state(state);

    let maint_services = services.clone();
    let drain_services = services.clone();
    let maint_pool = db_arc.clone();
    let maint_wal_path = std::path::PathBuf::from(format!("{}-wal", db_path.display()));
    let shutdown_drain_secs = env_map
        .get("NOOKREL_SHUTDOWN_DRAIN_SECS")
        .and_then(|s| s.trim().parse::<u64>().ok())
        .map(|v| v.clamp(1, 30))
        .unwrap_or(10);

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

        // Background idle RSS reclaim, WAL truncate, and live memory/quota maintenance task (T157 G4).
        let (maint_stop_tx, mut maint_stop_rx) = tokio::sync::watch::channel(false);
        let heavy_done_notify = maint_services.governor.heavy_job_completed_notify();
        let maint_handle = tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_secs(idle_maint_secs));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            // Skip immediate first tick at t=0.
            ticker.tick().await;
            loop {
                tokio::select! {
                    _ = maint_stop_rx.changed() => {
                        if *maint_stop_rx.borrow() {
                            break;
                        }
                    }
                    _ = heavy_done_notify.notified() => {
                        // Brief settle delay after a heavy job completes, then reclaim WAL & RSS!
                        tokio::time::sleep(Duration::from_millis(250)).await;
                        if maint_services.governor.active_heavy_jobs() == 0 {
                            maint_services.ops_status.shrink_idle_buffers();
                            let _ = maint_pool.reclaim_idle_memory_and_wal().await;
                            let _ = maint_services.governor.refresh_live_storage_usage(true);
                            let _ = maint_services.governor.memory_pressure_status();
                        }
                    }
                    _ = ticker.tick() => {
                        let _ = maint_services.governor.refresh_live_storage_usage(false);
                        let _ = maint_services.governor.memory_pressure_status();
                        let wal_bytes = std::fs::metadata(&maint_wal_path).map(|m| m.len()).unwrap_or(0);
                        let wal_needs_trim = wal_bytes >= 4 * 1024 * 1024
                            && maint_services.governor.active_heavy_jobs() == 0;
                        if maint_services.is_idle() || wal_needs_trim {
                            maint_services.ops_status.shrink_idle_buffers();
                            let _ = maint_pool.reclaim_idle_memory_and_wal().await;
                        }
                    }
                }
            }
            let _ = maint_pool.reclaim_idle_memory_and_wal().await;
        });

        let svc = app.into_make_service_with_connect_info::<PeerAddr>();
        let shutdown = async move {
            shutdown_signal().await;
            ready.store(false, Ordering::Release);
        };
        let serve_res = if let Some(tls) = tls_config {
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
        };

        // Graceful shutdown drain (`R13/13.3#5g`): wait boundedly for any in-flight detached
        // heavy job (`workbook_jobs`, backup, etc.) to finish/checkpoint before final WAL truncate.
        let drain_deadline =
            tokio::time::Instant::now() + Duration::from_secs(shutdown_drain_secs);
        while drain_services.governor.active_heavy_jobs() > 0
            && tokio::time::Instant::now() < drain_deadline
        {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }

        let _ = maint_stop_tx.send(true);
        let _ = maint_handle.await;
        serve_res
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bootstrap_token_has_24_byte_csprng_entropy_and_redaction_strips_secrets() {
        let t1 = generate_one_time_bootstrap_token().expect("token 1");
        let t2 = generate_one_time_bootstrap_token().expect("token 2");
        assert!(t1.starts_with("nkinit_"));
        assert_eq!(t1.len(), 7 + 48);
        assert_ne!(t1, t2);

        let line = "Authorization: Bearer nk_secret_1234567890abcdef password=supersecret";
        let redacted = redact_secrets(line);
        assert!(!redacted.contains("nk_secret_1234567890abcdef"));
        assert!(!redacted.contains("supersecret"));
    }

    #[test]
    fn trusted_proxies_parses_comma_separated_ips() {
        let mut env = BTreeMap::new();
        env.insert(
            "NOOKREL_TRUSTED_PROXIES".to_owned(),
            "127.0.0.1, ::1, invalid".to_owned(),
        );
        let proxies = parse_trusted_proxies(&env);
        assert_eq!(proxies.len(), 2);
    }
}

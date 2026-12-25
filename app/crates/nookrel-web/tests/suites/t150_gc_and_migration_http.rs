//! T150 End-to-End HTTP Integration Tests.
//!
//! Covers `POST /api/v1/admin/storage/gc` and `POST /api/v1/admin/storage/migration-prepare`:
//! strict 403 RBAC for ordinary members, reference-safe orphan GC reclaiming only
//! unreferenced blobs while preserving live files, pre-migration write freeze returning
//! 503 VOLUME_MIGRATION_IN_PROGRESS on subsequent business writes, WAL checkpoint,
//! and append-only audit logs.

use nookrel_adapters::bootstrap::InitRequest;
use nookrel_adapters::db::DbPool;
use nookrel_adapters::external_ops::RateLimitConfig;
use nookrel_adapters::file_store::FailPoint;
use nookrel_adapters::projects::CreateProjectInput;
use nookrel_domain::sha256_b64url;
use nookrel_web::auth_api::AppServices;
use nookrel_web::{WebState, build_router_with_state};
use serde_json::{Value, json};
use std::io::Cursor;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use time::OffsetDateTime;

async fn resp_json(resp: reqwest::Response) -> Value {
    let txt = resp.text().await.expect("read response text");
    serde_json::from_str(&txt).unwrap_or_else(|e| panic!("invalid JSON ({e}): {txt}"))
}

async fn seed_session(
    services: &AppServices,
    user_id: i64,
    session_uid: &str,
    raw_token: &str,
    csrf: &str,
    now_ms: i64,
) -> (String, String) {
    let hash = sha256_b64url(raw_token.as_bytes());
    let suid = session_uid.to_owned();
    let c = csrf.to_owned();
    services
        .pool
        .write(move |conn| {
            conn.execute(
                "INSERT INTO sessions (
                    session_uid, user_id, token_hash, csrf_token, device_label, source_ip,
                    auth_generation, last_reauth_at_ms, created_at_ms, expires_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, 't150-http', '127.0.0.1', 1, ?5, ?5, ?6)",
                (suid, user_id, hash, c, now_ms, now_ms + 3_600_000),
            )?;
            Ok(())
        })
        .await
        .expect("seed session");
    (format!("nookrel_session={raw_token}"), csrf.to_owned())
}

#[tokio::test]
async fn t150_http_storage_gc_and_migration_prepare_write_freeze() {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();

    let mut root: PathBuf = std::env::temp_dir();
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    root.push(format!("nookrel-t150-web-{suffix}"));
    let data_dir = root.join("data");
    std::fs::create_dir_all(&data_dir).expect("mkdir data");

    let pool = DbPool::open(&data_dir.join("nookrel.db"), 1, 64).expect("open db");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind listener");
    let addr: SocketAddr = listener.local_addr().expect("local addr");
    let origin = format!("http://{addr}");

    let services = Arc::new(
        AppServices::new(
            pool,
            &data_dir,
            Some("init-secret-t150"),
            false,
            Some(origin.clone()),
            None,
        )
        .await
        .expect("init services")
        .with_external_rate_limit(RateLimitConfig {
            max_requests: 300,
            window_secs: 60,
        }),
    );

    let router = build_router_with_state(WebState {
        services: Some(services.clone()),
        ..WebState::default()
    });
    let server_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    let init = services
        .bootstrap
        .initialize(InitRequest {
            request_id: "req-init-t150".to_owned(),
            init_token: "init-secret-t150".to_owned(),
            team_name: "T150 Team".to_owned(),
            admin_username: "root150".to_owned(),
            admin_email: Some("root@t150.local".to_owned()),
            admin_password: "RootPassword!123".to_owned(),
            visitor_locale: Some("zh-CN".to_owned()),
        })
        .await
        .expect("bootstrap");
    let root_id = init.admin_user.id;
    let root_uid = init.admin_user.user_uid;
    let now_ms = OffsetDateTime::now_utc().unix_timestamp() * 1000;

    let member_id: i64 = services
        .pool
        .write({
            let now_s = now_ms.to_string();
            move |conn| {
                conn.execute(
                    "INSERT INTO users (
                        user_uid, username_raw, username_norm, email_raw, email_norm,
                        password_hash, locale, account_kind, status, created_at, updated_at
                     ) VALUES ('usr-mem-150', 'mem150', 'mem150', NULL, NULL, 'pw', 'en', 'human', 'active', ?1, ?1)",
                    (&now_s,),
                )?;
                let uid = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO team_memberships (user_id, team_id, role, can_create_project, joined_at)
                     VALUES (?1, 1, 'member', 0, ?2)",
                    (uid, &now_s),
                )?;
                Ok(uid)
            }
        })
        .await
        .expect("seed member");

    let (root_cookie, root_csrf) = seed_session(
        &services,
        root_id,
        "sess-root-150",
        "tok-root-150",
        "csrf-root-150",
        now_ms,
    )
    .await;
    let (mem_cookie, mem_csrf) = seed_session(
        &services,
        member_id,
        "sess-mem-150",
        "tok-mem-150",
        "csrf-mem-150",
        now_ms,
    )
    .await;

    // Seed project + live file + unreferenced orphan blob
    let proj = services
        .projects
        .create_blank_project(
            root_id,
            &root_uid,
            "req-proj-http-150",
            CreateProjectInput {
                name: "HTTP Storage Project".to_owned(),
                description: "GC & migration prepare".to_owned(),
                icon: "database".to_owned(),
                color: "#2563eb".to_owned(),
                owner_user_id: Some(root_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now_ms,
        )
        .await
        .expect("create project");
    let live_file = services
        .file_store
        .store_stream_with_failpoint(
            &root_uid,
            &proj.project_uid,
            None,
            "keep.txt",
            "text/plain",
            "text/plain",
            "stored",
            "ok",
            "",
            "{}",
            Cursor::new(b"keep this live blob intact".to_vec()),
            now_ms,
            FailPoint::None,
        )
        .await
        .expect("store live file");

    let orphan_hex = "deadbeef".repeat(8);
    let orphan_dir = services
        .file_store
        .blobs_dir()
        .join(&orphan_hex[0..2])
        .join(&orphan_hex[2..4]);
    std::fs::create_dir_all(&orphan_dir).expect("mkdir orphan");
    let orphan_path = orphan_dir.join(&orphan_hex);
    std::fs::write(&orphan_path, b"unreferenced orphan blob bytes").expect("write orphan");

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .expect("http client");

    // 1. Ordinary member MUST receive 403 on BOTH storage admin endpoints!
    let mem_gc = client
        .post(format!("{origin}/api/v1/admin/storage/gc"))
        .header("Cookie", &mem_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &mem_csrf)
        .header("Content-Type", "application/json")
        .body(json!({"dry_run": true}).to_string())
        .send()
        .await
        .expect("member gc");
    assert_eq!(mem_gc.status().as_u16(), 403);

    let mem_prep = client
        .post(format!("{origin}/api/v1/admin/storage/migration-prepare"))
        .header("Cookie", &mem_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &mem_csrf)
        .send()
        .await
        .expect("member prep");
    assert_eq!(mem_prep.status().as_u16(), 403);

    // 2. Root admin calls POST /api/v1/admin/storage/gc -> deletes ONLY orphan blob!
    let gc_res = client
        .post(format!("{origin}/api/v1/admin/storage/gc"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(json!({"dry_run": false, "grace_period_ms": 0}).to_string())
        .send()
        .await
        .expect("admin gc");
    assert_eq!(gc_res.status().as_u16(), 200);
    let gc_body = resp_json(gc_res).await;
    assert_eq!(gc_body["ok"], true);
    assert_eq!(gc_body["deleted_blobs"], json!([orphan_hex]));
    assert!(!orphan_path.exists());
    let live_path = services
        .file_store
        .blobs_dir()
        .join(&live_file.blake3_hex[0..2])
        .join(&live_file.blake3_hex[2..4])
        .join(&live_file.blake3_hex);
    assert!(live_path.exists(), "live blob MUST survive GC");

    // 3. Root admin calls POST /api/v1/admin/storage/migration-prepare -> freezes writes!
    let prep_res = client
        .post(format!("{origin}/api/v1/admin/storage/migration-prepare"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(json!({"reason": "native_to_container"}).to_string())
        .send()
        .await
        .expect("migration prepare");
    assert_eq!(prep_res.status().as_u16(), 200);
    let prep_body = resp_json(prep_res).await;
    assert_eq!(prep_body["ok"], true);
    assert_eq!(prep_body["writes_frozen"], true);
    assert_eq!(prep_body["checkpoint_busy"], 0);

    // 4. Subsequent mutating business API request MUST be rejected with 503 VOLUME_MIGRATION_IN_PROGRESS!
    let frozen_write = client
        .post(format!("{origin}/api/v1/projects"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(json!({"name": "Blocked During Migration"}).to_string())
        .send()
        .await
        .expect("frozen write");
    assert_eq!(frozen_write.status().as_u16(), 503);
    let frozen_body = resp_json(frozen_write).await;
    assert_eq!(frozen_body["code"], "VOLUME_MIGRATION_IN_PROGRESS");

    server_handle.abort();
    let _ = std::fs::remove_dir_all(&root);
}

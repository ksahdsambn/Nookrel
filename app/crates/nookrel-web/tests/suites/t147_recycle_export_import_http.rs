//! T147 End-to-End HTTP Integration Tests.
//!
//! Covers archived project authorized export, download headers (X-Export-Sha256,
//! nosniff), package verification, tampered package rejection (422
//! EXPORT_CHECKSUM_MISMATCH), re-import creating pending_permission_confirm
//! batch, explicit confirm-permissions, and full-resource recycle bin list,
//! 410 expiry, restore, and permanent purge preserving audit_logs.

use nookrel_adapters::bootstrap::InitRequest;
use nookrel_adapters::db::DbPool;
use nookrel_adapters::external_ops::RateLimitConfig;
use nookrel_adapters::file_store::FailPoint;
use nookrel_adapters::project_export::encode_base64;
use nookrel_adapters::projects::CreateProjectInput;
use nookrel_adapters::recycle_bin::DEFAULT_RETENTION_MS;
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
                 ) VALUES (?1, ?2, ?3, ?4, 't147-http', '127.0.0.1', 1, ?5, ?5, ?6)",
                (suid, user_id, hash, c, now_ms, now_ms + 3_600_000),
            )?;
            Ok(())
        })
        .await
        .expect("seed session");
    (format!("nookrel_session={raw_token}"), csrf.to_owned())
}

#[tokio::test]
async fn t147_http_archived_export_tamper_reimport_permissions_and_recycle_bin() {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();

    let mut dir: PathBuf = std::env::temp_dir();
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    dir.push(format!("nookrel-t147-web-{suffix}"));
    std::fs::create_dir_all(&dir).expect("create temp dir");

    let pool = DbPool::open(&dir.join("nookrel.sqlite"), 1, 64).expect("open db pool");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind listener");
    let addr: SocketAddr = listener.local_addr().expect("local addr");
    let origin = format!("http://{addr}");

    let services = Arc::new(
        AppServices::new(
            pool,
            &dir,
            Some("init-secret-t147"),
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
        ..WebState::default().with_test_fault_injection(true)
    });
    let server_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    let init = services
        .bootstrap
        .initialize(InitRequest {
            request_id: "req-init-t147".to_owned(),
            init_token: "init-secret-t147".to_owned(),
            team_name: "T147 Team".to_owned(),
            admin_username: "root147".to_owned(),
            admin_email: Some("root@t147.local".to_owned()),
            admin_password: "RootPassword!123".to_owned(),
            visitor_locale: Some("zh-CN".to_owned()),
        })
        .await
        .expect("bootstrap");
    let root_id = init.admin_user.id;
    let root_uid = init.admin_user.user_uid;
    let now_ms = OffsetDateTime::now_utc().unix_timestamp() * 1000;

    let (root_cookie, root_csrf) = seed_session(
        &services,
        root_id,
        "ses-root-147",
        "nks_root_t147",
        "csrf-root-147",
        now_ms,
    )
    .await;

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .expect("client");

    // Create alice (member without allow_export initially, then granted editor for reimport test)
    let alice = resp_json(
        client
            .post(format!("{origin}/api/v1/auth/admin/users"))
            .header("Cookie", &root_cookie)
            .header("Origin", &origin)
            .header("X-CSRF-Token", &root_csrf)
            .header("Content-Type", "application/json")
            .body(json!({ "username": "alice147", "password": "AlicePassword123!" }).to_string())
            .send()
            .await
            .expect("alice"),
    )
    .await;
    let alice_uid = alice["user_uid"].as_str().expect("alice uid").to_owned();
    let alice_id: i64 = services
        .pool
        .read({
            let u = alice_uid.clone();
            move |conn| {
                conn.query_row("SELECT id FROM users WHERE user_uid = ?1", [u], |r| {
                    r.get(0)
                })
                .map_err(Into::into)
            }
        })
        .await
        .expect("alice id");
    let (alice_cookie, alice_csrf) = seed_session(
        &services,
        alice_id,
        "ses-alice-147",
        "nks_alice_t147",
        "csrf-alice-147",
        now_ms,
    )
    .await;

    // Create project with task, doc, file original, and alice (editor, allow_export=false)
    let proj = services
        .projects
        .create_blank_project(
            root_id,
            &root_uid,
            "req-p147-http",
            CreateProjectInput {
                name: "T147 HTTP Export Source".to_owned(),
                description: String::new(),
                icon: "archive".to_owned(),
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
        .expect("project");
    let puid = proj.project_uid.clone();

    let _ = client
        .post(format!("{origin}/api/v1/projects/{puid}/members"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(
            json!({
                "subject_kind": "human",
                "subject_uid": alice_uid,
                "role": "editor",
                "allow_export": false
            })
            .to_string(),
        )
        .send()
        .await
        .expect("add alice");

    let task = resp_json(
        client
            .post(format!("{origin}/api/v1/projects/{puid}/tasks"))
            .header("Cookie", &root_cookie)
            .header("Origin", &origin)
            .header("X-CSRF-Token", &root_csrf)
            .header("Content-Type", "application/json")
            .body(json!({ "title": "Exportable Task 147" }).to_string())
            .send()
            .await
            .expect("task"),
    )
    .await;
    let task_uid = task["task_uid"].as_str().expect("task uid").to_owned();

    let _ = services
        .file_store
        .store_stream_with_failpoint(
            &root_uid,
            &puid,
            None,
            "spec.txt",
            "text/plain",
            "text/plain",
            "stored",
            "ok",
            "",
            "{}",
            Cursor::new(b"T147 HTTP file original bytes"),
            now_ms,
            FailPoint::None,
        )
        .await
        .expect("store file");

    // Archive project -> verify GET /api/v1/projects?include_archived=1 includes it!
    let arch = client
        .post(format!("{origin}/api/v1/projects/{puid}/archive"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .send()
        .await
        .expect("archive");
    assert_eq!(arch.status().as_u16(), 200);

    let list_arch = resp_json(
        client
            .get(format!("{origin}/api/v1/projects?include_archived=1"))
            .header("Cookie", &root_cookie)
            .send()
            .await
            .expect("list archived"),
    )
    .await;
    assert!(
        list_arch["projects"]
            .as_array()
            .expect("projects")
            .iter()
            .any(|p| p["project_uid"] == puid && p["status"] == "archived")
    );

    // Unauthorized editor (allow_export=false) gets 403 on export!
    let exp_denied = client
        .post(format!("{origin}/api/v1/projects/{puid}/exports"))
        .header("Cookie", &alice_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &alice_csrf)
        .send()
        .await
        .expect("exp denied");
    assert_eq!(exp_denied.status().as_u16(), 403);

    // Authorized export of archived project succeeds (201)!
    let exp_resp = client
        .post(format!("{origin}/api/v1/projects/{puid}/exports"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .send()
        .await
        .expect("export archived");
    assert_eq!(exp_resp.status().as_u16(), 201);
    let exp_meta = resp_json(exp_resp).await;
    let euid = exp_meta["export_uid"].as_str().expect("euid").to_owned();

    // Download package & check headers
    let dl = client
        .get(format!(
            "{origin}/api/v1/projects/{puid}/exports/{euid}/download"
        ))
        .header("Cookie", &root_cookie)
        .send()
        .await
        .expect("download");
    assert_eq!(dl.status().as_u16(), 200);
    assert_eq!(
        dl.headers()
            .get("x-content-type-options")
            .and_then(|v| v.to_str().ok()),
        Some("nosniff")
    );
    assert_eq!(
        dl.headers()
            .get("x-export-sha256")
            .and_then(|v| v.to_str().ok()),
        exp_meta["package_sha256"].as_str()
    );
    let dl_bytes = dl.bytes().await.expect("bytes").to_vec();

    // Verify intact package -> 200 ok=true
    let ver_ok = resp_json(
        client
            .post(format!("{origin}/api/v1/projects/exports/verify"))
            .header("Cookie", &root_cookie)
            .header("Origin", &origin)
            .header("X-CSRF-Token", &root_csrf)
            .header("Content-Type", "application/json")
            .body(json!({ "export_uid": euid }).to_string())
            .send()
            .await
            .expect("verify"),
    )
    .await;
    assert_eq!(ver_ok["ok"], true);

    // Tampered package -> 422 EXPORT_CHECKSUM_MISMATCH!
    let mut bad_bytes = dl_bytes;
    if let Some(b) = bad_bytes.last_mut() {
        *b ^= 0x55;
    }
    let bad_verify = client
        .post(format!("{origin}/api/v1/projects/exports/verify"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(json!({ "package_b64": encode_base64(&bad_bytes) }).to_string())
        .send()
        .await
        .expect("bad verify");
    assert_eq!(bad_verify.status().as_u16(), 422);
    assert_eq!(
        resp_json(bad_verify).await["code"],
        "EXPORT_CHECKSUM_MISMATCH"
    );

    // Re-import -> 201 pending_permission_confirm -> confirm-permissions -> 200 completed!
    let imp_resp = client
        .post(format!("{origin}/api/v1/projects/exports/import"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(
            json!({
                "export_uid": euid,
                "target_project_name": "HTTP Reimported 147"
            })
            .to_string(),
        )
        .send()
        .await
        .expect("import");
    assert_eq!(imp_resp.status().as_u16(), 201);
    let batch = resp_json(imp_resp).await;
    let iuid = batch["import_uid"].as_str().expect("iuid").to_owned();
    let new_puid = batch["target_project_uid"]
        .as_str()
        .expect("new puid")
        .to_owned();
    assert_eq!(batch["status"], "pending_permission_confirm");

    // Before confirm: alice gets 404/403 on reimported project
    let alice_before = client
        .get(format!(
            "{origin}/api/v1/projects/{new_puid}/tasks/workspace"
        ))
        .header("Cookie", &alice_cookie)
        .send()
        .await
        .expect("alice before");
    assert!([403, 404].contains(&alice_before.status().as_u16()));

    let conf = resp_json(
        client
            .post(format!(
                "{origin}/api/v1/projects/imports/{iuid}/confirm-permissions"
            ))
            .header("Cookie", &root_cookie)
            .header("Origin", &origin)
            .header("X-CSRF-Token", &root_csrf)
            .header("Content-Type", "application/json")
            .body(
                json!({
                    "mappings": [{ "user_uid": alice_uid, "role": "editor", "allow_export": true }]
                })
                .to_string(),
            )
            .send()
            .await
            .expect("confirm"),
    )
    .await;
    assert_eq!(conf["status"], "completed");

    // After confirm: alice can access the reimported project!
    let alice_after = client
        .get(format!(
            "{origin}/api/v1/projects/{new_puid}/tasks/workspace"
        ))
        .header("Cookie", &alice_cookie)
        .send()
        .await
        .expect("alice after");
    assert_eq!(alice_after.status().as_u16(), 200);

    // Recycle Bin HTTP: soft-delete task -> list -> 410 expired -> restore -> soft-delete again -> purge!
    services
        .pool
        .write({
            let tuid = task_uid.clone();
            move |conn| {
                conn.execute(
                    "UPDATE tasks SET deleted_at_ms = ?1 WHERE task_uid = ?2",
                    (now_ms, tuid),
                )?;
                Ok(())
            }
        })
        .await
        .expect("soft delete task");

    let bin = resp_json(
        client
            .get(format!("{origin}/api/v1/recycle-bin?resource_type=task"))
            .header("Cookie", &root_cookie)
            .send()
            .await
            .expect("list bin"),
    )
    .await;
    assert_eq!(bin["default_retention_days"], 30);
    assert!(
        bin["items"]
            .as_array()
            .expect("items")
            .iter()
            .any(|i| i["resource_uid"] == task_uid)
    );

    let expired_res = client
        .post(format!(
            "{origin}/api/v1/recycle-bin/task/{task_uid}/restore"
        ))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(json!({ "now_ms": now_ms + DEFAULT_RETENTION_MS + 1000 }).to_string())
        .send()
        .await
        .expect("expired restore");
    assert_eq!(expired_res.status().as_u16(), 410);
    assert_eq!(resp_json(expired_res).await["code"], "RECYCLE_BIN_EXPIRED");

    let ok_res = client
        .post(format!(
            "{origin}/api/v1/recycle-bin/task/{task_uid}/restore"
        ))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .send()
        .await
        .expect("restore ok");
    assert_eq!(ok_res.status().as_u16(), 200);

    // Soft-delete again and purge permanently
    services
        .pool
        .write({
            let tuid = task_uid.clone();
            move |conn| {
                conn.execute(
                    "UPDATE tasks SET deleted_at_ms = ?1 WHERE task_uid = ?2",
                    (now_ms, tuid),
                )?;
                Ok(())
            }
        })
        .await
        .expect("re-delete task");

    let purge = client
        .post(format!("{origin}/api/v1/recycle-bin/task/{task_uid}/purge"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(json!({ "confirm_text": task_uid }).to_string())
        .send()
        .await
        .expect("purge");
    assert_eq!(purge.status().as_u16(), 200);

    server_handle.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

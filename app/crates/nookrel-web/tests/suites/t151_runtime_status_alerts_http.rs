//! T151 End-to-End HTTP Integration Tests.
//!
//! Covers `/api/v1/admin/status`, `/api/v1/admin/status/degraded-mode`,
//! `/api/v1/admin/status/simulate-anomaly`, `/api/v1/admin/alerts/{id}/ack`,
//! `/api/v1/admin/logs`, and `/api/v1/admin/audit` including strict 403 RBAC
//! for ordinary members, request_id trace & secret scrubbing, and degraded-compute
//! 503 protection on heavy compute while normal CRUD & backups stay 200/201.

use nookrel_adapters::bootstrap::InitRequest;
use nookrel_adapters::db::DbPool;
use nookrel_adapters::external_ops::RateLimitConfig;
use nookrel_domain::sha256_b64url;
use nookrel_web::auth_api::AppServices;
use nookrel_web::{WebState, build_router_with_state};
use serde_json::{Value, json};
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
                 ) VALUES (?1, ?2, ?3, ?4, 't151-http', '127.0.0.1', 1, ?5, ?5, ?6)",
                (suid, user_id, hash, c, now_ms, now_ms + 3_600_000),
            )?;
            Ok(())
        })
        .await
        .expect("seed session");
    (format!("nookrel_session={raw_token}"), csrf.to_owned())
}

#[tokio::test]
async fn t151_http_status_alerts_sanitized_logs_audit_and_degraded_compute() {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();

    let mut root: PathBuf = std::env::temp_dir();
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    root.push(format!("nookrel-t151-web-{suffix}"));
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
            Some("init-secret-t151"),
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
            request_id: "req-init-t151".to_owned(),
            init_token: "init-secret-t151".to_owned(),
            team_name: "T151 Team".to_owned(),
            admin_username: "root151".to_owned(),
            admin_email: Some("root@t151.local".to_owned()),
            admin_password: "RootPassword!123".to_owned(),
            visitor_locale: Some("zh-CN".to_owned()),
        })
        .await
        .expect("bootstrap");
    let root_id = init.admin_user.id;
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
                     ) VALUES ('usr-mem-http-151', 'mem151', 'mem151', NULL, NULL, 'pw', 'en', 'human', 'active', ?1, ?1)",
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
        "sess-root-151",
        "tok-root-151",
        "csrf-root-151",
        now_ms,
    )
    .await;
    let (mem_cookie, mem_csrf) = seed_session(
        &services,
        member_id,
        "sess-mem-151",
        "tok-mem-151",
        "csrf-mem-151",
        now_ms,
    )
    .await;

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .expect("http client");

    // 1. Ordinary member MUST receive 403 on ALL status/alerts/logs/audit endpoints!
    for get_path in [
        "/api/v1/admin/status",
        "/api/v1/admin/logs",
        "/api/v1/admin/audit",
    ] {
        let r = client
            .get(format!("{origin}{get_path}"))
            .header("Cookie", &mem_cookie)
            .send()
            .await
            .expect("member get");
        assert_eq!(
            r.status().as_u16(),
            403,
            "member must get 403 on {get_path}"
        );
    }
    for post_path in [
        "/api/v1/admin/status/degraded-mode",
        "/api/v1/admin/status/simulate-anomaly",
        "/api/v1/admin/alerts/alert-x/ack",
    ] {
        let r = client
            .post(format!("{origin}{post_path}"))
            .header("Cookie", &mem_cookie)
            .header("Origin", &origin)
            .header("X-CSRF-Token", &mem_csrf)
            .header("Content-Type", "application/json")
            .body("{}")
            .send()
            .await
            .expect("member post");
        assert_eq!(
            r.status().as_u16(),
            403,
            "member must get 403 on {post_path}"
        );
    }

    // 2. GET /api/v1/admin/status returns all 12 metrics & 7-part storage breakdown!
    let st_res = client
        .get(format!("{origin}/api/v1/admin/status"))
        .header("Cookie", &root_cookie)
        .send()
        .await
        .expect("get status");
    assert_eq!(st_res.status().as_u16(), 200);
    let st_body = resp_json(st_res).await;
    for key in [
        "http_latency_ms",
        "error_rate",
        "save_conflicts",
        "queue_backlog",
        "model_usage",
        "process_memory",
        "sqlite_lock_waits",
        "storage",
        "render_duration_ms",
        "backup_freshness",
        "degraded_compute",
        "alerts",
    ] {
        assert!(st_body.get(key).is_some(), "missing metric section '{key}'");
    }
    assert_eq!(st_body["storage"]["warning_threshold_pct"], 75);
    assert_eq!(st_body["storage"]["critical_threshold_pct"], 90);

    // 3. Simulate anomaly with secret canary & trace via exact request_id in logs & audit!
    let sim_res = client
        .post(format!("{origin}/api/v1/admin/status/simulate-anomaly"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("X-Request-Id", "req-http-canary-151")
        .header("Content-Type", "application/json")
        .body(
            json!({
                "kind": "model_failure",
                "detail": "Authorization: Bearer sk-test-secret-canary-9999 nk_live_999"
            })
            .to_string(),
        )
        .send()
        .await
        .expect("simulate anomaly");
    assert_eq!(sim_res.status().as_u16(), 200);
    let sim_body = resp_json(sim_res).await;
    assert_eq!(sim_body["request_id"], "req-http-canary-151");

    let logs_res = client
        .get(format!(
            "{origin}/api/v1/admin/logs?request_id=req-http-canary-151"
        ))
        .header("Cookie", &root_cookie)
        .send()
        .await
        .expect("query logs");
    assert_eq!(logs_res.status().as_u16(), 200);
    let logs_text = logs_res.text().await.expect("logs text");
    assert!(logs_text.contains("req-http-canary-151"));
    assert!(!logs_text.contains("sk-test-secret-canary-9999"));
    assert!(!logs_text.contains("nk_live_999"));

    let aud_res = client
        .get(format!(
            "{origin}/api/v1/admin/audit?request_id=req-http-canary-151"
        ))
        .header("Cookie", &root_cookie)
        .send()
        .await
        .expect("query audit");
    assert_eq!(aud_res.status().as_u16(), 200);
    let aud_text = aud_res.text().await.expect("audit text");
    assert!(aud_text.contains("req-http-canary-151"));
    assert!(!aud_text.contains("sk-test-secret-canary-9999"));
    assert!(!aud_text.contains("nk_live_999"));

    // 4. Ack alert
    let ack_res = client
        .post(format!(
            "{origin}/api/v1/admin/alerts/alert-model-failures/ack"
        ))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .send()
        .await
        .expect("ack alert");
    assert_eq!(ack_res.status().as_u16(), 200);

    // 5. Degraded-compute protection: blocks heavy compute (503) while normal CRUD & backups succeed!
    let deg_on = client
        .post(format!("{origin}/api/v1/admin/status/degraded-mode"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(json!({"active": true, "reason": "storage protection test"}).to_string())
        .send()
        .await
        .expect("degraded on");
    assert_eq!(deg_on.status().as_u16(), 200);

    let heavy_pdf = client
        .get(format!("{origin}/api/v1/docs/doc-any/export/pdf"))
        .header("Cookie", &root_cookie)
        .send()
        .await
        .expect("heavy pdf blocked");
    assert_eq!(heavy_pdf.status().as_u16(), 503);
    let heavy_pdf_body = resp_json(heavy_pdf).await;
    assert_eq!(heavy_pdf_body["code"], "COMPUTE_DEGRADED_STORAGE_PROTECTED");

    let heavy_emb = client
        .post(format!("{origin}/api/v1/ai/embeddings/rebuild"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .send()
        .await
        .expect("heavy embeddings blocked");
    assert_eq!(heavy_emb.status().as_u16(), 503);

    // Normal CRUD still succeeds 201!
    let crud_proj = client
        .post(format!("{origin}/api/v1/projects"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(json!({"name": "Allowed During Degraded Compute"}).to_string())
        .send()
        .await
        .expect("normal crud project");
    assert_eq!(crud_proj.status().as_u16(), 201);

    // Backup/restore admin endpoint still succeeds 200!
    let bak_list = client
        .get(format!("{origin}/api/v1/admin/backups"))
        .header("Cookie", &root_cookie)
        .send()
        .await
        .expect("backup list during degraded");
    assert_eq!(bak_list.status().as_u16(), 200);

    // Turn degraded mode back off
    let deg_off = client
        .post(format!("{origin}/api/v1/admin/status/degraded-mode"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(json!({"active": false}).to_string())
        .send()
        .await
        .expect("degraded off");
    assert_eq!(deg_off.status().as_u16(), 200);

    server_handle.abort();
    let _ = std::fs::remove_dir_all(&root);
}

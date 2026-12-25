//! T144 End-to-End HTTP Integration Tests.
//!
//! Covers RBAC and CSRF enforcement on automation routes, default-disabled rule creation,
//! zero-write dry-run simulation, enable with next_run_at_ms, manual backfill per-target
//! deduplication, run history listing, archive auto-pause, and rule deletion.

use nookrel_adapters::bootstrap::InitRequest;
use nookrel_adapters::db::DbPool;
use nookrel_adapters::external_ops::RateLimitConfig;
use nookrel_adapters::projects::CreateProjectInput;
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
                 ) VALUES (?1, ?2, ?3, ?4, 't144-web-test', '127.0.0.1', 1, ?5, ?5, ?6)",
                (suid, user_id, hash, c, now_ms, now_ms + 3_600_000),
            )?;
            Ok(())
        })
        .await
        .expect("seed session");
    (format!("nookrel_session={raw_token}"), csrf.to_owned())
}

#[tokio::test]
async fn t144_http_automations_rbac_csrf_simulate_enable_backfill_and_archive() {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();

    let mut dir: PathBuf = std::env::temp_dir();
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    dir.push(format!("nookrel-t144-web-{suffix}"));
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
            Some("init-secret-t144"),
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
            request_id: "req-init-t144".to_owned(),
            init_token: "init-secret-t144".to_owned(),
            team_name: "T144 Team".to_owned(),
            admin_username: "root144".to_owned(),
            admin_email: Some("root@t144.local".to_owned()),
            admin_password: "RootPassword!123".to_owned(),
            visitor_locale: Some("en".to_owned()),
        })
        .await
        .expect("bootstrap");
    let root_id = init.admin_user.id;
    let root_uid = init.admin_user.user_uid;
    let now_ms = OffsetDateTime::now_utc().unix_timestamp() * 1000;

    let (root_cookie, root_csrf) = seed_session(
        &services,
        root_id,
        "ses-root-144",
        "nks_root_t144_tok",
        "csrf-root-t144",
        now_ms,
    )
    .await;

    // Seed non-admin member user
    let member_id: i64 = services
        .pool
        .write(move |conn| {
            let now_s = now_ms.to_string();
            conn.execute(
                "INSERT INTO users (
                    user_uid, username_raw, username_norm, email_raw, email_norm,
                    password_hash, locale, account_kind, status, created_at, updated_at
                 ) VALUES ('usr-mem-144', 'mem144', 'mem144', NULL, NULL, 'hash', 'en', 'human', 'active', ?1, ?1)",
                (now_s.clone(),),
            )?;
            let id = conn.last_insert_rowid();
            conn.execute(
                "INSERT INTO team_memberships (user_id, team_id, role, can_create_project, joined_at)
                 VALUES (?1, 1, 'member', 0, ?2)",
                (id, now_s),
            )?;
            Ok(id)
        })
        .await
        .expect("seed member");
    let (mem_cookie, mem_csrf) = seed_session(
        &services,
        member_id,
        "ses-mem-144",
        "nks_mem_t144_tok",
        "csrf-mem-t144",
        now_ms,
    )
    .await;

    let proj = services
        .projects
        .create_blank_project(
            root_id,
            &root_uid,
            "req-p144",
            CreateProjectInput {
                name: "T144 HTTP Project".to_owned(),
                description: String::new(),
                icon: "zap".to_owned(),
                color: "#2563eb".to_owned(),
                owner_user_id: Some(root_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "America/New_York".to_owned(),
            },
            now_ms,
        )
        .await
        .expect("proj");
    let puid = proj.project_uid.clone();

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .expect("client");

    // 1. RBAC: non-admin rejected 403; CSRF missing rejected 403
    let mem_list = client
        .get(format!("{origin}/api/v1/automations"))
        .header("Cookie", &mem_cookie)
        .send()
        .await
        .expect("mem list");
    assert_eq!(mem_list.status().as_u16(), 403);

    let mem_create = client
        .post(format!("{origin}/api/v1/projects/{puid}/automations"))
        .header("Cookie", &mem_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &mem_csrf)
        .header("Content-Type", "application/json")
        .body(
            json!({
                "name": "Unauthorized Rule",
                "trigger_type": "schedule",
                "action_type": "create_task"
            })
            .to_string(),
        )
        .send()
        .await
        .expect("mem create");
    assert_eq!(mem_create.status().as_u16(), 403);

    let no_csrf = client
        .post(format!("{origin}/api/v1/projects/{puid}/automations"))
        .header("Cookie", &root_cookie)
        .header("Content-Type", "application/json")
        .body(
            json!({
                "name": "No CSRF Rule",
                "trigger_type": "schedule",
                "action_type": "create_task"
            })
            .to_string(),
        )
        .send()
        .await
        .expect("no csrf");
    assert_eq!(no_csrf.status().as_u16(), 403);

    // 2. Create rule -> 201, ALWAYS enabled=false!
    let create_resp = client
        .post(format!("{origin}/api/v1/projects/{puid}/automations"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(
            json!({
                "name": "Daily NY Patrol",
                "description": "Scheduled daily check",
                "trigger_type": "schedule",
                "schedule_spec": { "cadence": "daily", "hour": 9, "minute": 0 },
                "timezone": "America/New_York",
                "action_type": "create_task",
                "action_config": { "title": "Patrol Check" },
                "executor_kind": "human",
                "executor_uid": root_uid,
                "approval_threshold": "always_preview"
            })
            .to_string(),
        )
        .send()
        .await
        .expect("create rule");
    assert_eq!(create_resp.status().as_u16(), 201);
    let created = resp_json(create_resp).await;
    let rule_uid = created["rule_uid"].as_str().expect("rule_uid").to_owned();
    assert_eq!(created["enabled"], false);

    // 3. Simulate -> 200 simulated, zero tasks written!
    let sim_resp = client
        .post(format!("{origin}/api/v1/automations/{rule_uid}/simulate"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(json!({ "target_key": "asset-01" }).to_string())
        .send()
        .await
        .expect("sim");
    assert_eq!(sim_resp.status().as_u16(), 200);
    let sim = resp_json(sim_resp).await;
    assert_eq!(sim["status"], "simulated");
    assert_eq!(sim["is_dry_run"], true);

    let tasks_cnt: i64 = services
        .pool
        .read(|conn| Ok(conn.query_row("SELECT COUNT(*) FROM tasks", [], |r| r.get(0))?))
        .await
        .expect("task cnt");
    assert_eq!(tasks_cnt, 0);

    // 4. Enable -> next_run_at_ms populated!
    let en_resp = client
        .post(format!("{origin}/api/v1/automations/{rule_uid}/toggle"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(json!({ "enabled": true }).to_string())
        .send()
        .await
        .expect("enable");
    assert_eq!(en_resp.status().as_u16(), 200);
    let en = resp_json(en_resp).await;
    assert_eq!(en["enabled"], true);
    assert!(en["next_run_at_ms"].as_i64().is_some());

    // 5. Backfill asset-01 -> pending_approval; repeat asset-01 -> skipped_duplicate; asset-02 -> pending_approval!
    let bf1 = resp_json(
        client
            .post(format!("{origin}/api/v1/automations/{rule_uid}/backfill"))
            .header("Cookie", &root_cookie)
            .header("Origin", &origin)
            .header("X-CSRF-Token", &root_csrf)
            .header("Content-Type", "application/json")
            .body(json!({ "target_key": "asset-01" }).to_string())
            .send()
            .await
            .expect("bf1"),
    )
    .await;
    assert_eq!(bf1["runs"][0]["status"], "pending_approval");

    let bf1_dup = resp_json(
        client
            .post(format!("{origin}/api/v1/automations/{rule_uid}/backfill"))
            .header("Cookie", &root_cookie)
            .header("Origin", &origin)
            .header("X-CSRF-Token", &root_csrf)
            .header("Content-Type", "application/json")
            .body(json!({ "target_key": "asset-01" }).to_string())
            .send()
            .await
            .expect("bf1 dup"),
    )
    .await;
    assert_eq!(bf1_dup["runs"][0]["status"], "skipped_duplicate");

    let bf2 = resp_json(
        client
            .post(format!("{origin}/api/v1/automations/{rule_uid}/backfill"))
            .header("Cookie", &root_cookie)
            .header("Origin", &origin)
            .header("X-CSRF-Token", &root_csrf)
            .header("Content-Type", "application/json")
            .body(json!({ "target_key": "asset-02" }).to_string())
            .send()
            .await
            .expect("bf2"),
    )
    .await;
    assert_eq!(bf2["runs"][0]["status"], "pending_approval");

    // Run history has 4 entries (1 sim + 3 backfill runs)
    let runs_resp = resp_json(
        client
            .get(format!("{origin}/api/v1/automations/{rule_uid}/runs"))
            .header("Cookie", &root_cookie)
            .send()
            .await
            .expect("runs"),
    )
    .await;
    assert_eq!(runs_resp["runs"].as_array().expect("runs").len(), 4);

    // 6. Archive project -> rule automatically paused!
    let arch_resp = client
        .post(format!("{origin}/api/v1/projects/{puid}/archive"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .send()
        .await
        .expect("archive");
    assert_eq!(arch_resp.status().as_u16(), 200);

    let list_after_arch = resp_json(
        client
            .get(format!("{origin}/api/v1/automations?project_uid={puid}"))
            .header("Cookie", &root_cookie)
            .send()
            .await
            .expect("list after arch"),
    )
    .await;
    assert_eq!(list_after_arch["rules"][0]["enabled"], false);
    assert_eq!(list_after_arch["rules"][0]["paused_by_archive"], true);

    // 7. Delete rule -> 200 deleted=true
    let del_resp = client
        .delete(format!("{origin}/api/v1/automations/{rule_uid}"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .send()
        .await
        .expect("delete");
    assert_eq!(del_resp.status().as_u16(), 200);
    assert_eq!(resp_json(del_resp).await["deleted"], true);

    server_handle.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

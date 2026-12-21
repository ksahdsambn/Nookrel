//! T140 End-to-End HTTP Integration Tests:
//! Agent Task Dispatch, Preflight, Remind, Headless Polling (post-logout),
//! Concurrent Cross-Channel REST vs MCP Claim Race (`tokio::join!`),
//! Lease Renew & Real-Time Expiry Reclaim, Task Cancel Propagation,
//! Poll Rate-Limiting (`429 RATE_LIMITED`), and OpenAPI 3.1 Contract Parity.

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
                 ) VALUES (?1, ?2, ?3, ?4, 't140-web-test', '127.0.0.1', 1, ?5, ?5, ?6)",
                (suid, user_id, hash, c, now_ms, now_ms + 3_600_000),
            )?;
            Ok(())
        })
        .await
        .expect("seed session");
    (format!("nookrel_session={raw_token}"), csrf.to_owned())
}

#[tokio::test]
async fn t140_http_dispatch_concurrent_rest_mcp_claim_race_expiry_reclaim_and_cancel() {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();

    let mut dir: PathBuf = std::env::temp_dir();
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    dir.push(format!("nookrel-t140-web-{suffix}"));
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
            Some("init-secret-t140"),
            false,
            Some(origin.clone()),
            None,
        )
        .await
        .expect("init services")
        .with_external_rate_limit(RateLimitConfig {
            max_requests: 200,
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
            request_id: "req-init-t140".to_owned(),
            init_token: "init-secret-t140".to_owned(),
            team_name: "T140 Team".to_owned(),
            admin_username: "root140".to_owned(),
            admin_email: Some("root@t140.local".to_owned()),
            admin_password: "RootPassword!123".to_owned(),
            visitor_locale: Some("en".to_owned()),
        })
        .await
        .expect("bootstrap root");
    let root_id = init.admin_user.id;
    let root_uid = init.admin_user.user_uid;
    let now_ms = OffsetDateTime::now_utc().unix_timestamp() * 1000;

    let proj = services
        .projects
        .create_blank_project(
            root_id,
            &root_uid,
            "req-proj-140",
            CreateProjectInput {
                name: "T140 Dispatch HTTP".to_owned(),
                description: "Concurrent claim test".to_owned(),
                icon: "zap".to_owned(),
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
        .expect("create proj");
    let puid = proj.project_uid.clone();

    let (root_cookie, root_csrf) = seed_session(
        &services,
        root_id,
        "ses-root-140",
        "nks_root_t140_tok",
        "csrf-root-t140",
        now_ms,
    )
    .await;

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .expect("reqwest client");

    // 1. Create underpriv agent (docs only) & worker agent (tasks + docs, REST + MCP) via wizard
    let under_resp = client
        .post(format!("{origin}/api/v1/agents/wizard"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(
            json!({
                "display_name": "UnderprivBot",
                "responsibility": "Docs only",
                "owner_user_uid": root_uid,
                "project_grants": [{
                    "project_uid": puid,
                    "role": "viewer",
                    "granted_actions": ["docs"]
                }],
                "rest_enabled": true,
                "mcp_enabled": false
            })
            .to_string(),
        )
        .send()
        .await
        .expect("create underpriv");
    assert_eq!(under_resp.status().as_u16(), 201);
    let under_uid = resp_json(under_resp).await["agent"]["agent_uid"]
        .as_str()
        .expect("under uid")
        .to_owned();

    let worker_resp = client
        .post(format!("{origin}/api/v1/agents/wizard"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(
            json!({
                "display_name": "RaceWorkerBot",
                "responsibility": "Dual channel worker",
                "owner_user_uid": root_uid,
                "locale": "en",
                "project_grants": [{
                    "project_uid": puid,
                    "role": "editor",
                    "granted_actions": ["tasks", "docs"]
                }],
                "rest_enabled": true,
                "mcp_enabled": true
            })
            .to_string(),
        )
        .send()
        .await
        .expect("create worker");
    assert_eq!(worker_resp.status().as_u16(), 201);
    let worker_body = resp_json(worker_resp).await;
    let worker_uid = worker_body["agent"]["agent_uid"]
        .as_str()
        .expect("worker uid")
        .to_owned();
    let issued = worker_body["issued_tokens_once"]
        .as_array()
        .expect("tokens");
    let rest_raw = issued
        .iter()
        .find(|t| t["channel"] == "rest")
        .expect("rest")["raw_token_once"]
        .as_str()
        .expect("rest raw")
        .to_owned();
    let mcp_raw = issued.iter().find(|t| t["channel"] == "mcp").expect("mcp")["raw_token_once"]
        .as_str()
        .expect("mcp raw")
        .to_owned();

    // 2. Preflight & 422 AGENT_MISSING_PERMISSIONS for underpriv agent
    let pf_bad = client
        .post(format!(
            "{origin}/api/v1/projects/{puid}/agent-dispatches/preflight"
        ))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(
            json!({
                "agent_uid": under_uid,
                "title": "Need tasks",
                "goal": "Run tasks",
                "required_categories": ["tasks"]
            })
            .to_string(),
        )
        .send()
        .await
        .expect("pf bad");
    assert_eq!(pf_bad.status().as_u16(), 200);
    let pf_bad_body = resp_json(pf_bad).await;
    assert_eq!(pf_bad_body["has_min_permissions"], false);
    assert!(
        pf_bad_body["missing_categories"]
            .as_array()
            .expect("missing")
            .iter()
            .any(|v| v == "tasks")
    );

    let create_422 = client
        .post(format!("{origin}/api/v1/projects/{puid}/agent-dispatches"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(
            json!({
                "agent_uid": under_uid,
                "title": "Need tasks",
                "goal": "Run tasks",
                "required_categories": ["tasks"]
            })
            .to_string(),
        )
        .send()
        .await
        .expect("create 422");
    assert_eq!(create_422.status().as_u16(), 422);
    let create_422_body = resp_json(create_422).await;
    assert_eq!(create_422_body["code"], "AGENT_MISSING_PERMISSIONS");
    assert_eq!(create_422_body["details"]["missing_categories"][0], "tasks");

    // 3. Create T1 for offline worker -> 201 (`todo` + `waiting_pickup`) + duplicate 409 + remind
    let t1_resp = client
        .post(format!("{origin}/api/v1/projects/{puid}/agent-dispatches"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(
            json!({
                "agent_uid": worker_uid,
                "title": "Rotate Prod Cert",
                "goal": "Rotate certificate before midnight",
                "due_at_ms": now_ms + 86_400_000,
                "allowed_resources": ["doc_runbook"],
                "required_categories": ["tasks", "docs"],
                "delivery_requirements": "Upload receipt",
                "dedupe_key": "cert:prod:2026-12"
            })
            .to_string(),
        )
        .send()
        .await
        .expect("create t1");
    assert_eq!(t1_resp.status().as_u16(), 201);
    let t1_body = resp_json(t1_resp).await;
    let t1_uid = t1_body["task_uid"].as_str().expect("t1 uid").to_owned();
    assert_eq!(t1_body["task_status"], "todo");
    assert_eq!(t1_body["execution_state"], "waiting_pickup");
    assert_eq!(t1_body["lease_generation"], 0);

    let dup_409 = client
        .post(format!("{origin}/api/v1/projects/{puid}/agent-dispatches"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(
            json!({
                "agent_uid": worker_uid,
                "title": "Rotate Prod Cert Again",
                "goal": "Duplicate",
                "dedupe_key": "cert:prod:2026-12"
            })
            .to_string(),
        )
        .send()
        .await
        .expect("dup 409");
    assert_eq!(dup_409.status().as_u16(), 409);
    let dup_body = resp_json(dup_409).await;
    assert_eq!(dup_body["code"], "DUPLICATE_AGENT_TASK");
    assert_eq!(
        dup_body["details"]["duplicate_tasks"][0]["task_uid"],
        t1_uid
    );

    let rem_resp = client
        .post(format!(
            "{origin}/api/v1/projects/{puid}/agent-dispatches/{t1_uid}/remind"
        ))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .send()
        .await
        .expect("remind t1");
    assert_eq!(rem_resp.status().as_u16(), 200);
    assert_eq!(resp_json(rem_resp).await["remind_count"], 1);

    // 4. Logout ALL human sessions (headless proof!), then poll via REST & MCP
    let logout_resp = client
        .post(format!("{origin}/api/v1/auth/logout-all"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .send()
        .await
        .expect("logout all");
    assert_eq!(logout_resp.status().as_u16(), 200);

    let rest_poll = client
        .get(format!(
            "{origin}/api/v1/ext/agent/tasks/poll?project_uid={puid}"
        ))
        .header("Authorization", format!("Bearer {rest_raw}"))
        .send()
        .await
        .expect("rest poll");
    assert_eq!(rest_poll.status().as_u16(), 200);
    assert!(rest_poll.headers().get("x-ratelimit-limit").is_some());
    let rest_poll_body = resp_json(rest_poll).await;
    assert_eq!(rest_poll_body["items"][0]["task_uid"], t1_uid);

    let mcp_poll = client
        .post(format!("{origin}/mcp"))
        .header("Authorization", format!("Bearer {mcp_raw}"))
        .header("Content-Type", "application/json")
        .body(
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {
                    "name": "nookrel.agent.tasks.poll",
                    "arguments": { "project_uid": puid }
                }
            })
            .to_string(),
        )
        .send()
        .await
        .expect("mcp poll");
    assert_eq!(mcp_poll.status().as_u16(), 200);
    let mcp_poll_body = resp_json(mcp_poll).await;
    assert_eq!(mcp_poll_body["result"]["isError"], false);
    assert_eq!(
        mcp_poll_body["result"]["structuredContent"]["data"]["items"][0]["task_uid"],
        t1_uid
    );

    // 5. Real concurrent HTTP REST vs MCP claim race (`tokio::join!`) with 1-second TTL!
    let c_rest = client.clone();
    let c_mcp = client.clone();
    let claim_url = format!("{origin}/api/v1/ext/projects/{puid}/tasks/{t1_uid}/claim");
    let mcp_url = format!("{origin}/mcp");
    let (r_rest, r_mcp) = tokio::join!(
        c_rest
            .post(&claim_url)
            .header("Authorization", format!("Bearer {rest_raw}"))
            .header("Content-Type", "application/json")
            .body(json!({ "holder_id": "rest-http-1", "lease_ttl_secs": 1 }).to_string())
            .send(),
        c_mcp
            .post(&mcp_url)
            .header("Authorization", format!("Bearer {mcp_raw}"))
            .header("Content-Type", "application/json")
            .body(
                json!({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "tools/call",
                    "params": {
                        "name": "nookrel.agent.tasks.claim",
                        "arguments": {
                            "project_uid": puid,
                            "task_uid": t1_uid,
                            "holder_id": "mcp-http-1",
                            "lease_ttl_secs": 1
                        }
                    }
                })
                .to_string()
            )
            .send()
    );
    let r_rest = r_rest.expect("rest claim resp");
    let r_mcp = r_mcp.expect("mcp claim resp");
    let rest_status = r_rest.status().as_u16();
    let rest_b = resp_json(r_rest).await;
    let mcp_b = resp_json(r_mcp).await;
    let rest_won = rest_status == 200;
    let mcp_won = mcp_b["result"]["isError"] == false;
    assert_ne!(
        rest_won, mcp_won,
        "strictly 1 channel must win concurrent claim! rest=({rest_status}, {rest_b}) mcp={mcp_b}"
    );

    let (win_channel, win_token, win_gen) = if rest_won {
        assert_eq!(mcp_b["result"]["isError"], true);
        assert_eq!(
            mcp_b["result"]["structuredContent"]["code"],
            "LEASE_ALREADY_HELD"
        );
        (
            "rest",
            rest_b["lease_token"]
                .as_str()
                .expect("rest lease_token")
                .to_owned(),
            rest_b["lease_generation"].as_i64().expect("rest gen"),
        )
    } else {
        assert_eq!(rest_status, 409);
        assert_eq!(rest_b["code"], "LEASE_ALREADY_HELD");
        let data = &mcp_b["result"]["structuredContent"]["data"];
        (
            "mcp",
            data["lease_token"]
                .as_str()
                .expect("mcp lease_token")
                .to_owned(),
            data["lease_generation"].as_i64().expect("mcp gen"),
        )
    };
    assert_eq!(win_gen, 1);

    // 6. Winner renews once (1s TTL), then wait 1.3s for lease expiry -> old renew fails, other channel reclaims & claims!
    if win_channel == "rest" {
        let ren = client
            .post(format!(
                "{origin}/api/v1/ext/projects/{puid}/tasks/{t1_uid}/renew"
            ))
            .header("Authorization", format!("Bearer {rest_raw}"))
            .header("Content-Type", "application/json")
            .body(
                json!({
                    "lease_token": win_token,
                    "lease_generation": win_gen,
                    "lease_ttl_secs": 1
                })
                .to_string(),
            )
            .send()
            .await
            .expect("rest renew");
        assert_eq!(ren.status().as_u16(), 200);
    } else {
        let ren = client
            .post(&mcp_url)
            .header("Authorization", format!("Bearer {mcp_raw}"))
            .header("Content-Type", "application/json")
            .body(
                json!({
                    "jsonrpc": "2.0",
                    "id": 3,
                    "method": "tools/call",
                    "params": {
                        "name": "nookrel.agent.tasks.renew",
                        "arguments": {
                            "project_uid": puid,
                            "task_uid": t1_uid,
                            "lease_token": win_token,
                            "lease_generation": win_gen,
                            "lease_ttl_secs": 1
                        }
                    }
                })
                .to_string(),
            )
            .send()
            .await
            .expect("mcp renew");
        let ren_b = resp_json(ren).await;
        assert_eq!(ren_b["result"]["isError"], false);
    }

    tokio::time::sleep(Duration::from_millis(1300)).await;

    // Stale renew MUST fail 409 LEASE_EXPIRED_OR_STALE!
    let stale_ren = client
        .post(format!(
            "{origin}/api/v1/ext/projects/{puid}/tasks/{t1_uid}/renew"
        ))
        .header("Authorization", format!("Bearer {rest_raw}"))
        .header("Content-Type", "application/json")
        .body(
            json!({
                "lease_token": win_token,
                "lease_generation": win_gen,
                "lease_ttl_secs": 5
            })
            .to_string(),
        )
        .send()
        .await
        .expect("stale renew");
    assert_eq!(stale_ren.status().as_u16(), 409);
    assert_eq!(resp_json(stale_ren).await["code"], "LEASE_EXPIRED_OR_STALE");

    // Re-poll & re-claim via REST preserves original task_uid and advances lease_generation >= 3!
    let repoll = client
        .get(format!(
            "{origin}/api/v1/ext/agent/tasks/poll?project_uid={puid}"
        ))
        .header("Authorization", format!("Bearer {rest_raw}"))
        .send()
        .await
        .expect("repoll");
    assert_eq!(repoll.status().as_u16(), 200);
    let repoll_b = resp_json(repoll).await;
    assert_eq!(repoll_b["items"][0]["task_uid"], t1_uid);
    assert_eq!(repoll_b["items"][0]["execution_state"], "waiting_pickup");

    let reclaim_resp = client
        .post(&claim_url)
        .header("Authorization", format!("Bearer {rest_raw}"))
        .header("Content-Type", "application/json")
        .body(json!({ "holder_id": "rest-takeover", "lease_ttl_secs": 60 }).to_string())
        .send()
        .await
        .expect("reclaim");
    assert_eq!(reclaim_resp.status().as_u16(), 200);
    let reclaim_b = resp_json(reclaim_resp).await;
    assert_eq!(reclaim_b["task_uid"], t1_uid);
    assert!(reclaim_b["lease_generation"].as_i64().expect("gen") >= 3);

    // 7. Re-seed human session, create T2, cancel T2 via HTTP -> poll/remind/claim ALL reject!
    let (root_cookie2, root_csrf2) = seed_session(
        &services,
        root_id,
        "ses-root-140-2",
        "nks_root_t140_tok2",
        "csrf-root-t140-2",
        now_ms + 5000,
    )
    .await;
    let t2_resp = client
        .post(format!("{origin}/api/v1/projects/{puid}/agent-dispatches"))
        .header("Cookie", &root_cookie2)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf2)
        .header("Content-Type", "application/json")
        .body(
            json!({
                "agent_uid": worker_uid,
                "title": "Cancel Me Over HTTP",
                "goal": "Cancelled task verification"
            })
            .to_string(),
        )
        .send()
        .await
        .expect("create t2");
    assert_eq!(t2_resp.status().as_u16(), 201);
    let t2_uid = resp_json(t2_resp).await["task_uid"]
        .as_str()
        .expect("t2 uid")
        .to_owned();

    let cancel_resp = client
        .post(format!(
            "{origin}/api/v1/projects/{puid}/tasks/{t2_uid}/cancel"
        ))
        .header("Cookie", &root_cookie2)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf2)
        .send()
        .await
        .expect("cancel t2");
    assert_eq!(cancel_resp.status().as_u16(), 200);

    let poll_after_c = client
        .get(format!(
            "{origin}/api/v1/ext/agent/tasks/poll?project_uid={puid}"
        ))
        .header("Authorization", format!("Bearer {rest_raw}"))
        .send()
        .await
        .expect("poll after cancel");
    let poll_c_b = resp_json(poll_after_c).await;
    assert!(
        !poll_c_b["items"]
            .as_array()
            .expect("items")
            .iter()
            .any(|it| it["task_uid"] == t2_uid)
    );

    let rem_c = client
        .post(format!(
            "{origin}/api/v1/projects/{puid}/agent-dispatches/{t2_uid}/remind"
        ))
        .header("Cookie", &root_cookie2)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf2)
        .send()
        .await
        .expect("remind cancelled");
    assert_eq!(rem_c.status().as_u16(), 409);
    assert_eq!(resp_json(rem_c).await["code"], "TASK_CANCELLED");

    let claim_c = client
        .post(format!(
            "{origin}/api/v1/ext/projects/{puid}/tasks/{t2_uid}/claim"
        ))
        .header("Authorization", format!("Bearer {rest_raw}"))
        .header("Content-Type", "application/json")
        .body(json!({ "lease_ttl_secs": 30 }).to_string())
        .send()
        .await
        .expect("claim cancelled");
    assert_eq!(claim_c.status().as_u16(), 409);
    assert_eq!(resp_json(claim_c).await["code"], "TASK_CANCELLED");

    // 8. OpenAPI 3.1 parity for all 3 new REST ext routes
    let oa_resp = client
        .get(format!("{origin}/api/v1/openapi.json"))
        .send()
        .await
        .expect("openapi");
    assert_eq!(oa_resp.status().as_u16(), 200);
    let oa = resp_json(oa_resp).await;
    assert!(oa["paths"]["/api/v1/ext/agent/tasks/poll"]["get"].is_object());
    assert!(
        oa["paths"]["/api/v1/ext/projects/{project_uid}/tasks/{task_uid}/claim"]["post"]
            .is_object()
    );
    assert!(
        oa["paths"]["/api/v1/ext/projects/{project_uid}/tasks/{task_uid}/renew"]["post"]
            .is_object()
    );

    server_handle.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn t140_http_poll_rate_limit_enforced_429_on_rest_and_mcp() {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();

    let mut dir: PathBuf = std::env::temp_dir();
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    dir.push(format!("nookrel-t140-rl-{suffix}"));
    std::fs::create_dir_all(&dir).expect("create temp dir");

    let pool = DbPool::open(&dir.join("nookrel.sqlite"), 1, 32).expect("open db pool");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind listener");
    let addr: SocketAddr = listener.local_addr().expect("local addr");
    let origin = format!("http://{addr}");

    let services = Arc::new(
        AppServices::new(
            pool,
            &dir,
            Some("init-secret-t140-rl"),
            false,
            Some(origin.clone()),
            None,
        )
        .await
        .expect("init services")
        .with_external_rate_limit(RateLimitConfig {
            max_requests: 2,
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
            request_id: "req-init-rl".to_owned(),
            init_token: "init-secret-t140-rl".to_owned(),
            team_name: "T140 RL".to_owned(),
            admin_username: "rootrl".to_owned(),
            admin_email: None,
            admin_password: "RootPassword!123".to_owned(),
            visitor_locale: Some("en".to_owned()),
        })
        .await
        .expect("bootstrap");
    let now_ms = OffsetDateTime::now_utc().unix_timestamp() * 1000;
    let proj = services
        .projects
        .create_blank_project(
            init.admin_user.id,
            &init.admin_user.user_uid,
            "req-proj-rl",
            CreateProjectInput {
                name: "RL Project".to_owned(),
                description: String::new(),
                icon: "zap".to_owned(),
                color: "#2563eb".to_owned(),
                owner_user_id: Some(init.admin_user.id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now_ms,
        )
        .await
        .expect("proj");
    let wiz = services
        .agent_management
        .create_agent_wizard(
            &init.admin_user.user_uid,
            nookrel_adapters::agent_management::AgentWizardInput {
                display_name: "RlBot".to_owned(),
                responsibility: "Rate limit check".to_owned(),
                owner_user_uid: init.admin_user.user_uid.clone(),
                avatar_color: "#2563eb".to_owned(),
                avatar_initials: "RL".to_owned(),
                locale: "en".to_owned(),
                project_grants: vec![nookrel_adapters::agent_management::AgentProjectGrantInput {
                    project_uid: proj.project_uid.clone(),
                    role: "editor".to_owned(),
                    granted_actions: vec!["tasks".to_owned()],
                    allow_export: false,
                    allow_delete_own: false,
                }],
                web_login_enabled: false,
                web_username: None,
                web_password: None,
                rest_enabled: true,
                mcp_enabled: true,
                ttl_days: Some(7),
                approval_policy: "preview".to_owned(),
                quota_rpm: 10,
                quota_daily_calls: 100,
                can_create_project: false,
            },
            &origin,
            "req-wiz-rl",
            now_ms,
        )
        .await
        .expect("wiz");
    let rest_raw = wiz
        .issued_tokens_once
        .iter()
        .find(|t| t.channel == "rest")
        .expect("rest")
        .raw_token_once
        .clone();
    let mcp_raw = wiz
        .issued_tokens_once
        .iter()
        .find(|t| t.channel == "mcp")
        .expect("mcp")
        .raw_token_once
        .clone();

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .expect("client");

    // REST poll: 2 succeed, 3rd returns 429 RATE_LIMITED + Retry-After!
    for _ in 0..2 {
        let r = client
            .get(format!("{origin}/api/v1/ext/agent/tasks/poll"))
            .header("Authorization", format!("Bearer {rest_raw}"))
            .send()
            .await
            .expect("rest poll");
        assert_eq!(r.status().as_u16(), 200);
    }
    let rest_429 = client
        .get(format!("{origin}/api/v1/ext/agent/tasks/poll"))
        .header("Authorization", format!("Bearer {rest_raw}"))
        .send()
        .await
        .expect("rest 429");
    assert_eq!(rest_429.status().as_u16(), 429);
    assert!(rest_429.headers().get("retry-after").is_some());
    assert_eq!(resp_json(rest_429).await["code"], "RATE_LIMITED");

    // MCP poll: 1st succeeds (uses 2 slots across HTTP gate + tool), 2nd returns 429 RATE_LIMITED!
    let mcp_ok = client
        .post(format!("{origin}/mcp"))
        .header("Authorization", format!("Bearer {mcp_raw}"))
        .header("Content-Type", "application/json")
        .body(
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": "nookrel.agent.tasks.poll", "arguments": {} }
            })
            .to_string(),
        )
        .send()
        .await
        .expect("mcp ok");
    assert_eq!(mcp_ok.status().as_u16(), 200);
    let mcp_429 = client
        .post(format!("{origin}/mcp"))
        .header("Authorization", format!("Bearer {mcp_raw}"))
        .header("Content-Type", "application/json")
        .body(
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": { "name": "nookrel.agent.tasks.poll", "arguments": {} }
            })
            .to_string(),
        )
        .send()
        .await
        .expect("mcp 429");
    assert_eq!(mcp_429.status().as_u16(), 429);
    assert_eq!(resp_json(mcp_429).await["code"], "RATE_LIMITED");

    server_handle.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

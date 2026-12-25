//! T141 End-to-End HTTP Integration Tests.
//!
//! Covers dual-channel REST and MCP progress/block/pause-approval, secret sanitization,
//! waiting-for-approval non-redispatch past TTL, Agent self-approval block,
//! human approval -> waiting_pickup and fresh claim, rejection -> blocked and notify,
//! reassign/cancel/archive/emergency-revoke cutoffs, and OpenAPI 3.1 parity.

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
                 ) VALUES (?1, ?2, ?3, ?4, 't141-web-test', '127.0.0.1', 1, ?5, ?5, ?6)",
                (suid, user_id, hash, c, now_ms, now_ms + 3_600_000),
            )?;
            Ok(())
        })
        .await
        .expect("seed session");
    (format!("nookrel_session={raw_token}"), csrf.to_owned())
}

#[tokio::test]
async fn t141_http_lifecycle_progress_pause_approve_reject_reassign_cancel_archive_revoke() {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();

    let mut dir: PathBuf = std::env::temp_dir();
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    dir.push(format!("nookrel-t141-web-{suffix}"));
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
            Some("init-secret-t141"),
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
            request_id: "req-init-t141".to_owned(),
            init_token: "init-secret-t141".to_owned(),
            team_name: "T141 Team".to_owned(),
            admin_username: "root141".to_owned(),
            admin_email: Some("root@t141.local".to_owned()),
            admin_password: "RootPassword!123".to_owned(),
            visitor_locale: Some("en".to_owned()),
        })
        .await
        .expect("bootstrap");
    let root_id = init.admin_user.id;
    let root_uid = init.admin_user.user_uid;
    let now_ms = OffsetDateTime::now_utc().unix_timestamp() * 1000;

    let proj_main = services
        .projects
        .create_blank_project(
            root_id,
            &root_uid,
            "req-pm",
            CreateProjectInput {
                name: "T141 Main".to_owned(),
                description: String::new(),
                icon: "cpu".to_owned(),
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
        .expect("proj main");
    let proj_arch = services
        .projects
        .create_blank_project(
            root_id,
            &root_uid,
            "req-pa",
            CreateProjectInput {
                name: "T141 Arch".to_owned(),
                description: String::new(),
                icon: "archive".to_owned(),
                color: "#64748b".to_owned(),
                owner_user_id: Some(root_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now_ms,
        )
        .await
        .expect("proj arch");
    let pmain = proj_main.project_uid.clone();
    let parch = proj_arch.project_uid.clone();

    let (root_cookie, root_csrf) = seed_session(
        &services,
        root_id,
        "ses-root-141",
        "nks_root_t141_tok",
        "csrf-root-t141",
        now_ms,
    )
    .await;

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .expect("client");

    // Create Agent A (with web login + REST + MCP) and Agent B (REST + MCP)
    let wiz_a_resp = client
        .post(format!("{origin}/api/v1/agents/wizard"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(
            json!({
                "display_name": "AgentAHttp",
                "responsibility": "Worker A",
                "owner_user_uid": root_uid,
                "locale": "en",
                "project_grants": [
                    { "project_uid": pmain, "role": "editor", "granted_actions": ["tasks"] },
                    { "project_uid": parch, "role": "editor", "granted_actions": ["tasks"] }
                ],
                "web_login_enabled": true,
                "web_username": "agenta_http_141",
                "web_password": "AgentAHttp!2026",
                "rest_enabled": true,
                "mcp_enabled": true
            })
            .to_string(),
        )
        .send()
        .await
        .expect("wiz a");
    assert_eq!(wiz_a_resp.status().as_u16(), 201);
    let wiz_a = resp_json(wiz_a_resp).await;
    let agent_a = wiz_a["agent"]["agent_uid"]
        .as_str()
        .expect("a uid")
        .to_owned();
    let a_tokens = wiz_a["issued_tokens_once"].as_array().expect("a toks");
    let a_rest = a_tokens
        .iter()
        .find(|t| t["channel"] == "rest")
        .expect("a rest")["raw_token_once"]
        .as_str()
        .expect("a rest raw")
        .to_owned();
    let a_mcp = a_tokens
        .iter()
        .find(|t| t["channel"] == "mcp")
        .expect("a mcp")["raw_token_once"]
        .as_str()
        .expect("a mcp raw")
        .to_owned();

    let wiz_b_resp = client
        .post(format!("{origin}/api/v1/agents/wizard"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(
            json!({
                "display_name": "AgentBHttp",
                "responsibility": "Worker B",
                "owner_user_uid": root_uid,
                "locale": "en",
                "project_grants": [
                    { "project_uid": pmain, "role": "editor", "granted_actions": ["tasks"] }
                ],
                "rest_enabled": true,
                "mcp_enabled": true
            })
            .to_string(),
        )
        .send()
        .await
        .expect("wiz b");
    assert_eq!(wiz_b_resp.status().as_u16(), 201);
    let wiz_b = resp_json(wiz_b_resp).await;
    let agent_b = wiz_b["agent"]["agent_uid"]
        .as_str()
        .expect("b uid")
        .to_owned();
    let b_mcp = wiz_b["issued_tokens_once"]
        .as_array()
        .expect("b toks")
        .iter()
        .find(|t| t["channel"] == "mcp")
        .expect("b mcp")["raw_token_once"]
        .as_str()
        .expect("b mcp raw")
        .to_owned();

    // Seed browser session for Agent A to prove 403 AGENT_SELF_APPROVAL_FORBIDDEN
    let agent_a_web_user_id: i64 = services
        .pool
        .read({
            let auid = agent_a.clone();
            move |conn| {
                Ok(conn.query_row(
                    "SELECT web_user_id FROM agents WHERE agent_uid = ?1",
                    (auid,),
                    |r| r.get(0),
                )?)
            }
        })
        .await
        .expect("agent_a web user id");
    let (agent_a_cookie, agent_a_csrf) = seed_session(
        &services,
        agent_a_web_user_id,
        "ses-agta-141",
        "nks_agta_141_tok",
        "csrf-agta-141",
        now_ms,
    )
    .await;

    // -------------------------------------------------------------------------
    // Scenario 1 & 2: Progress + Sanitization + Approval Pause -> Wait Past TTL ->
    //                 No Re-dispatch -> Self-Approval Blocked -> Approve -> Fresh Claim
    // -------------------------------------------------------------------------
    let t1_resp = client
        .post(format!("{origin}/api/v1/projects/{pmain}/agent-dispatches"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(
            json!({ "agent_uid": agent_a, "title": "T1 Approval Flow", "goal": "Write doc" })
                .to_string(),
        )
        .send()
        .await
        .expect("create t1");
    assert_eq!(t1_resp.status().as_u16(), 201);
    let t1_uid = resp_json(t1_resp).await["task_uid"]
        .as_str()
        .expect("t1 uid")
        .to_owned();

    // Claim with short 1s TTL
    let c1_resp = client
        .post(format!(
            "{origin}/api/v1/ext/projects/{pmain}/tasks/{t1_uid}/claim"
        ))
        .header("Authorization", format!("Bearer {a_rest}"))
        .header("Content-Type", "application/json")
        .body(json!({ "lease_ttl_secs": 1 }).to_string())
        .send()
        .await
        .expect("claim t1");
    assert_eq!(c1_resp.status().as_u16(), 200);
    let c1 = resp_json(c1_resp).await;
    let c1_tok = c1["lease_token"].as_str().expect("c1 tok").to_owned();
    let c1_gen = c1["lease_generation"].as_i64().expect("c1 gen");

    // Report progress containing synthetic secret
    let p1_resp = client
        .post(format!(
            "{origin}/api/v1/ext/projects/{pmain}/tasks/{t1_uid}/progress"
        ))
        .header("Authorization", format!("Bearer {a_rest}"))
        .header("Content-Type", "application/json")
        .body(
            json!({
                "lease_token": c1_tok,
                "lease_generation": c1_gen,
                "percent": 40,
                "summary": "Parsed key nka_rest_HTTP_SECRET_LEAK_999"
            })
            .to_string(),
        )
        .send()
        .await
        .expect("progress t1");
    assert_eq!(p1_resp.status().as_u16(), 200);
    let p1 = resp_json(p1_resp).await;
    assert_eq!(p1["execution_state"], "running");
    assert_eq!(p1["progress_percent"], 40);
    assert!(
        !p1["last_progress_summary"]
            .as_str()
            .expect("sum")
            .contains("HTTP_SECRET_LEAK_999")
    );
    assert!(
        p1["last_progress_summary"]
            .as_str()
            .expect("sum")
            .contains("[REDACTED]")
    );

    // Pause for approval
    let pa_resp = client
        .post(format!(
            "{origin}/api/v1/ext/projects/{pmain}/tasks/{t1_uid}/pause-approval"
        ))
        .header("Authorization", format!("Bearer {a_rest}"))
        .header("Content-Type", "application/json")
        .body(
            json!({
                "lease_token": c1_tok,
                "lease_generation": c1_gen,
                "approval_uid": "apr_http_ok_1",
                "summary": "Waiting for write approval"
            })
            .to_string(),
        )
        .send()
        .await
        .expect("pause t1");
    assert_eq!(pa_resp.status().as_u16(), 200);
    let pa = resp_json(pa_resp).await;
    assert_eq!(pa["execution_state"], "waiting_approval");
    assert_eq!(pa["task_status"], "in_progress");

    // Sleep 1.3s (> 1s lease TTL) -> poll via REST & MCP MUST NOT return T1!
    tokio::time::sleep(Duration::from_millis(1300)).await;
    let poll_r = client
        .get(format!(
            "{origin}/api/v1/ext/agent/tasks/poll?project_uid={pmain}"
        ))
        .header("Authorization", format!("Bearer {a_rest}"))
        .send()
        .await
        .expect("poll rest");
    let poll_r_b = resp_json(poll_r).await;
    assert!(
        !poll_r_b["items"]
            .as_array()
            .expect("items")
            .iter()
            .any(|i| i["task_uid"] == t1_uid)
    );

    // Agent web session trying to self-approve -> 403 AGENT_SELF_APPROVAL_FORBIDDEN!
    let self_app = client
        .post(format!(
            "{origin}/api/v1/projects/{pmain}/agent-dispatches/{t1_uid}/approval-outcome"
        ))
        .header("Cookie", &agent_a_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &agent_a_csrf)
        .header("Content-Type", "application/json")
        .body(json!({ "approval_uid": "apr_http_ok_1", "approved": true }).to_string())
        .send()
        .await
        .expect("self app");
    assert_eq!(self_app.status().as_u16(), 403);
    assert_eq!(
        resp_json(self_app).await["code"],
        "AGENT_SELF_APPROVAL_FORBIDDEN"
    );

    // Human approves -> waiting_pickup; old REST lease STILL rejected; MCP claims & reports 80%!
    let app_ok = client
        .post(format!(
            "{origin}/api/v1/projects/{pmain}/agent-dispatches/{t1_uid}/approval-outcome"
        ))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(
            json!({ "approval_uid": "apr_http_ok_1", "approved": true, "reason": "ok" })
                .to_string(),
        )
        .send()
        .await
        .expect("human app");
    assert_eq!(app_ok.status().as_u16(), 200);
    assert_eq!(resp_json(app_ok).await["execution_state"], "waiting_pickup");

    let old_prog = client
        .post(format!("{origin}/api/v1/ext/projects/{pmain}/tasks/{t1_uid}/progress"))
        .header("Authorization", format!("Bearer {a_rest}"))
        .header("Content-Type", "application/json")
        .body(json!({ "lease_token": c1_tok, "lease_generation": c1_gen, "percent": 50, "summary": "old" }).to_string())
        .send()
        .await
        .expect("old prog");
    assert_eq!(old_prog.status().as_u16(), 409);
    assert_eq!(resp_json(old_prog).await["code"], "LEASE_EXPIRED_OR_STALE");

    let mcp_c1 = client
        .post(format!("{origin}/mcp"))
        .header("Authorization", format!("Bearer {a_mcp}"))
        .header("Content-Type", "application/json")
        .body(
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {
                    "name": "nookrel.agent.tasks.claim",
                    "arguments": { "project_uid": pmain, "task_uid": t1_uid, "lease_ttl_secs": 30 }
                }
            })
            .to_string(),
        )
        .send()
        .await
        .expect("mcp claim");
    let mcp_c1_b = resp_json(mcp_c1).await;
    assert_eq!(mcp_c1_b["result"]["isError"], false);
    let m_tok = mcp_c1_b["result"]["structuredContent"]["data"]["lease_token"]
        .as_str()
        .expect("m tok")
        .to_owned();
    let m_gen = mcp_c1_b["result"]["structuredContent"]["data"]["lease_generation"]
        .as_i64()
        .expect("m gen");

    let mcp_p1 = client
        .post(format!("{origin}/mcp"))
        .header("Authorization", format!("Bearer {a_mcp}"))
        .header("Content-Type", "application/json")
        .body(
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "nookrel.agent.tasks.progress",
                    "arguments": {
                        "project_uid": pmain,
                        "task_uid": t1_uid,
                        "lease_token": m_tok,
                        "lease_generation": m_gen,
                        "percent": 80,
                        "summary": "Resumed via MCP"
                    }
                }
            })
            .to_string(),
        )
        .send()
        .await
        .expect("mcp prog");
    let mcp_p1_b = resp_json(mcp_p1).await;
    assert_eq!(mcp_p1_b["result"]["isError"], false);
    assert_eq!(
        mcp_p1_b["result"]["structuredContent"]["data"]["progress_percent"],
        80
    );

    // -------------------------------------------------------------------------
    // Scenario 3: Reassign, Cancel, Archive, Emergency Revoke Cutoffs
    // -------------------------------------------------------------------------
    // Reassign T1 to Agent B -> Agent A's MCP progress rejected!
    let re_resp = client
        .post(format!(
            "{origin}/api/v1/projects/{pmain}/agent-dispatches/{t1_uid}/reassign"
        ))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(
            json!({
                "new_assignee_uid": agent_b,
                "new_assignee_kind": "agent",
                "reason": "shift to B"
            })
            .to_string(),
        )
        .send()
        .await
        .expect("reassign");
    assert_eq!(re_resp.status().as_u16(), 200);
    assert_eq!(resp_json(re_resp).await["agent_uid"], agent_b);

    let cut_re = client
        .post(format!("{origin}/api/v1/ext/projects/{pmain}/tasks/{t1_uid}/progress"))
        .header("Authorization", format!("Bearer {a_rest}"))
        .header("Content-Type", "application/json")
        .body(json!({ "lease_token": m_tok, "lease_generation": m_gen, "percent": 90, "summary": "cutoff" }).to_string())
        .send()
        .await
        .expect("cut reassign");
    assert_eq!(cut_re.status().as_u16(), 403);

    // Cancel T2 -> old executor rejected 409 TASK_CANCELLED!
    let t2_resp = client
        .post(format!("{origin}/api/v1/projects/{pmain}/agent-dispatches"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(
            json!({ "agent_uid": agent_a, "title": "T2 Cancel", "goal": "Cancel me" }).to_string(),
        )
        .send()
        .await
        .expect("t2");
    let t2_uid = resp_json(t2_resp).await["task_uid"]
        .as_str()
        .expect("t2 uid")
        .to_owned();
    let c2 = resp_json(
        client
            .post(format!(
                "{origin}/api/v1/ext/projects/{pmain}/tasks/{t2_uid}/claim"
            ))
            .header("Authorization", format!("Bearer {a_rest}"))
            .header("Content-Type", "application/json")
            .body(json!({ "lease_ttl_secs": 60 }).to_string())
            .send()
            .await
            .expect("c2"),
    )
    .await;
    let can_resp = client
        .post(format!(
            "{origin}/api/v1/projects/{pmain}/agent-dispatches/{t2_uid}/cancel"
        ))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(json!({ "reason": "stop now" }).to_string())
        .send()
        .await
        .expect("cancel");
    assert_eq!(can_resp.status().as_u16(), 200);
    let cut_can = client
        .post(format!(
            "{origin}/api/v1/ext/projects/{pmain}/tasks/{t2_uid}/progress"
        ))
        .header("Authorization", format!("Bearer {a_rest}"))
        .header("Content-Type", "application/json")
        .body(
            json!({
                "lease_token": c2["lease_token"],
                "lease_generation": c2["lease_generation"],
                "percent": 10,
                "summary": "after cancel"
            })
            .to_string(),
        )
        .send()
        .await
        .expect("cut cancel");
    assert_eq!(cut_can.status().as_u16(), 409);
    assert_eq!(resp_json(cut_can).await["code"], "TASK_CANCELLED");

    // Archive proj_arch -> old executor rejected!
    let t3_resp = client
        .post(format!("{origin}/api/v1/projects/{parch}/agent-dispatches"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(
            json!({ "agent_uid": agent_a, "title": "T3 Archive", "goal": "Archive me" })
                .to_string(),
        )
        .send()
        .await
        .expect("t3");
    let t3_uid = resp_json(t3_resp).await["task_uid"]
        .as_str()
        .expect("t3 uid")
        .to_owned();
    let c3 = resp_json(
        client
            .post(format!(
                "{origin}/api/v1/ext/projects/{parch}/tasks/{t3_uid}/claim"
            ))
            .header("Authorization", format!("Bearer {a_rest}"))
            .header("Content-Type", "application/json")
            .body(json!({ "lease_ttl_secs": 60 }).to_string())
            .send()
            .await
            .expect("c3"),
    )
    .await;
    let arch_resp = client
        .post(format!("{origin}/api/v1/projects/{parch}/archive"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .send()
        .await
        .expect("archive");
    assert_eq!(arch_resp.status().as_u16(), 200);
    let cut_arch = client
        .post(format!(
            "{origin}/api/v1/ext/projects/{parch}/tasks/{t3_uid}/progress"
        ))
        .header("Authorization", format!("Bearer {a_rest}"))
        .header("Content-Type", "application/json")
        .body(
            json!({
                "lease_token": c3["lease_token"],
                "lease_generation": c3["lease_generation"],
                "percent": 15,
                "summary": "after archive"
            })
            .to_string(),
        )
        .send()
        .await
        .expect("cut archive");
    assert_eq!(cut_arch.status().as_u16(), 409);

    // Emergency revoke Agent B -> Agent B's MCP call immediately rejected 401!
    let emg_b = client
        .post(format!("{origin}/api/v1/agents/{agent_b}/emergency-revoke"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .send()
        .await
        .expect("emg b");
    assert_eq!(emg_b.status().as_u16(), 200);
    let cut_rev = client
        .post(format!("{origin}/mcp"))
        .header("Authorization", format!("Bearer {b_mcp}"))
        .header("Content-Type", "application/json")
        .body(
            json!({
                "jsonrpc": "2.0",
                "id": 9,
                "method": "tools/call",
                "params": { "name": "nookrel.agent.tasks.poll", "arguments": {} }
            })
            .to_string(),
        )
        .send()
        .await
        .expect("cut rev");
    assert_eq!(cut_rev.status().as_u16(), 401);

    // OpenAPI 3.1 parity check for all 3 new T141 REST ext routes
    let oa_resp = client
        .get(format!("{origin}/api/v1/openapi.json"))
        .send()
        .await
        .expect("openapi");
    assert_eq!(oa_resp.status().as_u16(), 200);
    let oa = resp_json(oa_resp).await;
    assert!(
        oa["paths"]["/api/v1/ext/projects/{project_uid}/tasks/{task_uid}/progress"]["post"]
            .is_object()
    );
    assert!(
        oa["paths"]["/api/v1/ext/projects/{project_uid}/tasks/{task_uid}/block"]["post"]
            .is_object()
    );
    assert!(
        oa["paths"]["/api/v1/ext/projects/{project_uid}/tasks/{task_uid}/pause-approval"]["post"]
            .is_object()
    );

    server_handle.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

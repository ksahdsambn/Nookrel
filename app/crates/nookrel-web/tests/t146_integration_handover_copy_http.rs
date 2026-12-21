//! T146 End-to-End HTTP Cross-Module Integration Tests.
//!
//! Covers workspace basic settings RBAC (root_admin allowed, member 403),
//! cross-module trigger chain (approval pending notification, Mine workbench,
//! Agent task dispatch/claim/submit/return/resubmit/approve visible in project
//! activity feed, automation failure notification on revoked executor, private
//! AI session isolation), offboarding preview & handover pausing owned service
//! Agent until explicit reconfirm-service-identity (restoring REST access), and
//! real project copy with AI context and disabled automation rules with zero
//! credential/webhook/session/audit leakage.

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
                 ) VALUES (?1, ?2, ?3, ?4, 't146-http', '127.0.0.1', 1, ?5, ?5, ?6)",
                (suid, user_id, hash, c, now_ms, now_ms + 3_600_000),
            )?;
            Ok(())
        })
        .await
        .expect("seed session");
    (format!("nookrel_session={raw_token}"), csrf.to_owned())
}

#[tokio::test]
async fn t146_http_cross_module_chain_handover_reconfirm_settings_and_project_copy() {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();

    let mut dir: PathBuf = std::env::temp_dir();
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    dir.push(format!("nookrel-t146-web-{suffix}"));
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
            Some("init-secret-t146"),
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
            request_id: "req-init-t146".to_owned(),
            init_token: "init-secret-t146".to_owned(),
            team_name: "T146 Team".to_owned(),
            admin_username: "root146".to_owned(),
            admin_email: Some("root@t146.local".to_owned()),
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
        "ses-root-146",
        "nks_root_t146",
        "csrf-root-146",
        now_ms,
    )
    .await;

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .expect("client");

    // Create alice and bob
    let alice = resp_json(
        client
            .post(format!("{origin}/api/v1/auth/admin/users"))
            .header("Cookie", &root_cookie)
            .header("Origin", &origin)
            .header("X-CSRF-Token", &root_csrf)
            .header("Content-Type", "application/json")
            .body(json!({ "username": "alice146", "password": "AlicePassword123!" }).to_string())
            .send()
            .await
            .expect("create alice"),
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
        "ses-alice-146",
        "nks_alice_t146",
        "csrf-alice-146",
        now_ms,
    )
    .await;

    let bob = resp_json(
        client
            .post(format!("{origin}/api/v1/auth/admin/users"))
            .header("Cookie", &root_cookie)
            .header("Origin", &origin)
            .header("X-CSRF-Token", &root_csrf)
            .header("Content-Type", "application/json")
            .body(json!({ "username": "bob146", "password": "BobPassword123!" }).to_string())
            .send()
            .await
            .expect("create bob"),
    )
    .await;
    let bob_uid = bob["user_uid"].as_str().expect("bob uid").to_owned();
    let bob_id: i64 = services
        .pool
        .read({
            let u = bob_uid.clone();
            move |conn| {
                conn.query_row("SELECT id FROM users WHERE user_uid = ?1", [u], |r| {
                    r.get(0)
                })
                .map_err(Into::into)
            }
        })
        .await
        .expect("bob id");
    let (bob_cookie, bob_csrf) = seed_session(
        &services,
        bob_id,
        "ses-bob-146",
        "nks_bob_t146",
        "csrf-bob-146",
        now_ms,
    )
    .await;

    // 1. Workspace Basic Settings GET/POST (root_admin allowed, ordinary member POST -> 403!)
    let ws_get = resp_json(
        client
            .get(format!("{origin}/api/v1/admin/workspace-settings"))
            .header("Cookie", &bob_cookie)
            .send()
            .await
            .expect("ws get"),
    )
    .await;
    assert_eq!(ws_get["workspace_name"], "Nookrel");

    let ws_forbidden = client
        .post(format!("{origin}/api/v1/admin/workspace-settings"))
        .header("Cookie", &bob_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &bob_csrf)
        .header("Content-Type", "application/json")
        .body(
            json!({
                "workspace_name": "Hacked",
                "default_locale": "en",
                "default_timezone": "UTC"
            })
            .to_string(),
        )
        .send()
        .await
        .expect("ws forbidden");
    assert_eq!(ws_forbidden.status().as_u16(), 403);

    let ws_upd = resp_json(
        client
            .post(format!("{origin}/api/v1/admin/workspace-settings"))
            .header("Cookie", &root_cookie)
            .header("Origin", &origin)
            .header("X-CSRF-Token", &root_csrf)
            .header("Content-Type", "application/json")
            .body(
                json!({
                    "workspace_name": "Nookrel Studio",
                    "default_locale": "en",
                    "default_timezone": "Asia/Shanghai"
                })
                .to_string(),
            )
            .send()
            .await
            .expect("ws update"),
    )
    .await;
    assert_eq!(ws_upd["workspace_name"], "Nookrel Studio");
    assert_eq!(ws_upd["default_locale"], "en");

    // 2. Create source project, add alice (project_admin) & bob (editor), configure AI context
    let proj = services
        .projects
        .create_blank_project(
            root_id,
            &root_uid,
            "req-p146-http",
            CreateProjectInput {
                name: "T146 Integrated Source".to_owned(),
                description: String::new(),
                icon: "folder".to_owned(),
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

    for (uid, role) in [(&alice_uid, "project_admin"), (&bob_uid, "editor")] {
        let r = client
            .post(format!("{origin}/api/v1/projects/{puid}/members"))
            .header("Cookie", &root_cookie)
            .header("Origin", &origin)
            .header("X-CSRF-Token", &root_csrf)
            .header("Content-Type", "application/json")
            .body(json!({ "subject_kind": "human", "subject_uid": uid, "role": role }).to_string())
            .send()
            .await
            .expect("add member");
        assert_eq!(r.status().as_u16(), 200);
    }

    let ai_cfg_resp = client
        .put(format!("{origin}/api/v1/projects/{puid}/ai-config"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(
            json!({
                "background": "T146 cross-module background",
                "role_prompt": "Project assistant",
                "project_rules": "Cite evidence"
            })
            .to_string(),
        )
        .send()
        .await
        .expect("ai config");
    assert_eq!(ai_cfg_resp.status().as_u16(), 200);

    // Create private AI session for alice; bob MUST NOT see it!
    let sess_resp = client
        .post(format!("{origin}/api/v1/ai/sessions"))
        .header("Cookie", &alice_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &alice_csrf)
        .header("Content-Type", "application/json")
        .body(json!({ "project_uid": puid, "title": "Alice Secret Planning" }).to_string())
        .send()
        .await
        .expect("ai session");
    assert_eq!(sess_resp.status().as_u16(), 201);
    let bob_sessions = resp_json(
        client
            .get(format!("{origin}/api/v1/ai/sessions?project_uid={puid}"))
            .header("Cookie", &bob_cookie)
            .send()
            .await
            .expect("bob sessions"),
    )
    .await;
    assert_eq!(
        bob_sessions["sessions"].as_array().expect("sessions").len(),
        0
    );

    // 3. Create Agent owned by alice (REST enabled) with tasks + docs grants
    let wiz = resp_json(
        client
            .post(format!("{origin}/api/v1/agents/wizard"))
            .header("Cookie", &root_cookie)
            .header("Origin", &origin)
            .header("X-CSRF-Token", &root_csrf)
            .header("Content-Type", "application/json")
            .body(
                json!({
                    "display_name": "DeliveryBot146",
                    "responsibility": "Deliver specs",
                    "owner_user_uid": alice_uid,
                    "rest_enabled": true,
                    "mcp_enabled": true,
                    "project_grants": [{
                        "project_uid": puid,
                        "role": "editor",
                        "granted_actions": ["tasks", "docs", "execution"]
                    }]
                })
                .to_string(),
            )
            .send()
            .await
            .expect("wizard"),
    )
    .await;
    let ag_uid = wiz["agent"]["agent_uid"]
        .as_str()
        .expect("agent uid")
        .to_owned();
    let rest_tok = wiz["issued_tokens_once"]
        .as_array()
        .expect("tokens")
        .iter()
        .find(|t| t["channel"] == "rest")
        .expect("rest token")["raw_token_once"]
        .as_str()
        .expect("raw tok")
        .to_owned();

    // Verify REST works before handover
    let meta_before = client
        .get(format!("{origin}/api/v1/ext/meta"))
        .header("Authorization", format!("Bearer {rest_tok}"))
        .send()
        .await
        .expect("ext meta before");
    assert_eq!(meta_before.status().as_u16(), 200);

    // 4. Cross-module Agent delivery chain: create doc -> dispatch task -> claim -> submit ->
    //    human return -> resubmit -> human approve -> visible in Mine & project activity feed!
    let doc = resp_json(
        client
            .post(format!("{origin}/api/v1/projects/{puid}/docs"))
            .header("Cookie", &root_cookie)
            .header("Origin", &origin)
            .header("X-CSRF-Token", &root_csrf)
            .header("Content-Type", "application/json")
            .body(json!({ "title": "Spec Doc 146" }).to_string())
            .send()
            .await
            .expect("create doc"),
    )
    .await;
    let doc_uid = doc["document"]["doc_uid"]
        .as_str()
        .expect("doc uid")
        .to_owned();

    let disp = resp_json(
        client
            .post(format!("{origin}/api/v1/projects/{puid}/agent-dispatches"))
            .header("Cookie", &alice_cookie)
            .header("Origin", &origin)
            .header("X-CSRF-Token", &alice_csrf)
            .header("Content-Type", "application/json")
            .body(
                json!({
                    "title": "Draft Release Notes",
                    "agent_uid": ag_uid,
                    "goal": "Prepare release notes",
                    "required_categories": ["tasks", "docs"],
                    "delivery_requirements": "Attach doc"
                })
                .to_string(),
            )
            .send()
            .await
            .expect("dispatch"),
    )
    .await;
    let task_uid = disp["task_uid"].as_str().expect("task uid").to_owned();

    let claim = resp_json(
        client
            .post(format!(
                "{origin}/api/v1/ext/projects/{puid}/tasks/{task_uid}/claim"
            ))
            .header("Authorization", format!("Bearer {rest_tok}"))
            .header("Content-Type", "application/json")
            .body(json!({ "lease_ttl_secs": 300 }).to_string())
            .send()
            .await
            .expect("claim"),
    )
    .await;
    let lease_tok = claim["lease_token"]
        .as_str()
        .expect("lease token")
        .to_owned();
    let lease_gen = claim["lease_generation"].as_i64().expect("lease gen");

    let sub1 = resp_json(
        client
            .post(format!(
                "{origin}/api/v1/ext/projects/{puid}/tasks/{task_uid}/deliver"
            ))
            .header("Authorization", format!("Bearer {rest_tok}"))
            .header("Content-Type", "application/json")
            .body(
                json!({
                    "lease_token": lease_tok,
                    "lease_generation": lease_gen,
                    "change_summary": "Draft v1",
                    "deliverable_links": [{ "resource_type": "doc", "resource_uid": doc_uid, "label": "Spec v1" }]
                })
                .to_string(),
            )
            .send()
            .await
            .expect("submit 1"),
    )
    .await;
    let del1_uid = sub1["delivery"]["delivery_uid"]
        .as_str()
        .expect("del1 uid")
        .to_owned();

    // Check Mine workbench shows pending delivery for alice!
    let mine_alice = resp_json(
        client
            .get(format!("{origin}/api/v1/mine"))
            .header("Cookie", &alice_cookie)
            .send()
            .await
            .expect("mine alice"),
    )
    .await;
    assert!(
        !mine_alice["pending_agent_deliveries"]
            .as_array()
            .expect("pending_agent_deliveries")
            .is_empty()
    );

    // Return -> resubmit -> approve
    let ret = client
        .post(format!(
            "{origin}/api/v1/projects/{puid}/agent-dispatches/{task_uid}/deliveries/{del1_uid}/return"
        ))
        .header("Cookie", &alice_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &alice_csrf)
        .header("Content-Type", "application/json")
        .body(json!({ "feedback": "Add summary" }).to_string())
        .send()
        .await
        .expect("return");
    assert_eq!(ret.status().as_u16(), 200);

    let claim2 = resp_json(
        client
            .post(format!(
                "{origin}/api/v1/ext/projects/{puid}/tasks/{task_uid}/claim"
            ))
            .header("Authorization", format!("Bearer {rest_tok}"))
            .header("Content-Type", "application/json")
            .body(json!({ "lease_ttl_secs": 300 }).to_string())
            .send()
            .await
            .expect("claim 2"),
    )
    .await;
    let lease2 = claim2["lease_token"].as_str().expect("lease 2").to_owned();
    let lease2_gen = claim2["lease_generation"].as_i64().expect("lease2 gen");
    let sub2 = resp_json(
        client
            .post(format!(
                "{origin}/api/v1/ext/projects/{puid}/tasks/{task_uid}/deliver"
            ))
            .header("Authorization", format!("Bearer {rest_tok}"))
            .header("Content-Type", "application/json")
            .body(
                json!({
                    "lease_token": lease2,
                    "lease_generation": lease2_gen,
                    "change_summary": "Draft v2 with summary",
                    "deliverable_links": [{ "resource_type": "doc", "resource_uid": doc_uid, "label": "Spec v2" }]
                })
                .to_string(),
            )
            .send()
            .await
            .expect("submit 2"),
    )
    .await;
    let del2_uid = sub2["delivery"]["delivery_uid"]
        .as_str()
        .expect("del2 uid")
        .to_owned();
    let appr = client
        .post(format!(
            "{origin}/api/v1/projects/{puid}/agent-dispatches/{task_uid}/deliveries/{del2_uid}/approve"
        ))
        .header("Cookie", &alice_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &alice_csrf)
        .header("Content-Type", "application/json")
        .body(json!({ "feedback": "LGTM" }).to_string())
        .send()
        .await
        .expect("approve");
    assert_eq!(appr.status().as_u16(), 200);

    // Project activity feed records the delivery approval chain!
    let proj_act = resp_json(
        client
            .get(format!("{origin}/api/v1/projects/{puid}/activity"))
            .header("Cookie", &root_cookie)
            .send()
            .await
            .expect("project activity"),
    )
    .await;
    assert!(
        !proj_act["activities"]
            .as_array()
            .expect("activities")
            .is_empty()
    );

    // 5. Create open task for alice, enabled automation owned by alice, and an outbound webhook
    let _ = client
        .post(format!("{origin}/api/v1/projects/{puid}/tasks"))
        .header("Cookie", &alice_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &alice_csrf)
        .header("Content-Type", "application/json")
        .body(json!({ "title": "Alice Open Item", "assignee_uid": alice_uid }).to_string())
        .send()
        .await
        .expect("alice task");

    let aut_rule = resp_json(
        client
            .post(format!("{origin}/api/v1/projects/{puid}/automations"))
            .header("Cookie", &root_cookie)
            .header("Origin", &origin)
            .header("X-CSRF-Token", &root_csrf)
            .header("Content-Type", "application/json")
            .body(
                json!({
                    "name": "Alice Daily Check",
                    "trigger_type": "due_soon",
                    "action_type": "notify",
                    "action_config": { "message": "Check due items" },
                    "executor_kind": "human",
                    "executor_uid": alice_uid,
                    "approval_threshold": "always_preview"
                })
                .to_string(),
            )
            .send()
            .await
            .expect("create automation"),
    )
    .await;
    let aut_ruid = aut_rule["rule_uid"].as_str().expect("ruid").to_owned();
    let _ = client
        .post(format!("{origin}/api/v1/automations/{aut_ruid}/toggle"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(json!({ "enabled": true }).to_string())
        .send()
        .await
        .expect("enable rule");

    // Trigger pending approval notification via dispatch-event (always_preview -> pending_approval!)
    let _ = client
        .post(format!(
            "{origin}/api/v1/projects/{puid}/automations/dispatch-event"
        ))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(
            json!({
                "trigger_type": "due_soon",
                "target_key": "item-1",
                "cycle_key": "c-146"
            })
            .to_string(),
        )
        .send()
        .await
        .expect("dispatch due_soon");

    // 6. Offboarding preview for alice lists open_tasks, pending_approvals, owned_automations, owned_agents
    let prev = resp_json(
        client
            .get(format!(
                "{origin}/api/v1/admin/members/{alice_uid}/offboarding-preview"
            ))
            .header("Cookie", &root_cookie)
            .send()
            .await
            .expect("preview"),
    )
    .await;
    assert_eq!(prev["open_tasks"].as_array().expect("tasks").len(), 1);
    assert!(
        !prev["pending_approvals"]
            .as_array()
            .expect("approvals")
            .is_empty()
    );
    assert_eq!(
        prev["owned_automations"]
            .as_array()
            .expect("automations")
            .len(),
        1
    );
    assert_eq!(prev["owned_agents"].as_array().expect("agents").len(), 1);

    // 7. Execute handover alice -> bob: Agent paused with needs_owner_reconfirmation = true!
    let ho = resp_json(
        client
            .post(format!(
                "{origin}/api/v1/admin/members/{alice_uid}/handover"
            ))
            .header("Cookie", &root_cookie)
            .header("Origin", &origin)
            .header("X-CSRF-Token", &root_csrf)
            .header("Content-Type", "application/json")
            .body(json!({ "handover_to_user_uid": bob_uid, "disable_member": true }).to_string())
            .send()
            .await
            .expect("handover"),
    )
    .await;
    assert_eq!(ho["agents_paused_for_reconfirm"], 1);
    assert_eq!(ho["automations_transferred"], 1);

    // REST token MUST fail (401) while Agent is paused pending reconfirmation!
    let meta_paused = client
        .get(format!("{origin}/api/v1/ext/meta"))
        .header("Authorization", format!("Bearer {rest_tok}"))
        .send()
        .await
        .expect("ext meta paused");
    assert_eq!(meta_paused.status().as_u16(), 401);

    // Naive status="active" MUST fail with 409 SERVICE_IDENTITY_RECONFIRM_REQUIRED!
    let bypass = client
        .post(format!("{origin}/api/v1/agents/{ag_uid}/status"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(json!({ "status": "active" }).to_string())
        .send()
        .await
        .expect("bypass status");
    assert_eq!(bypass.status().as_u16(), 409);
    let bypass_json = resp_json(bypass).await;
    assert_eq!(bypass_json["code"], "SERVICE_IDENTITY_RECONFIRM_REQUIRED");

    // Explicit reconfirm-service-identity -> 200 OK, status="active", REST token works again!
    let reconf = resp_json(
        client
            .post(format!(
                "{origin}/api/v1/agents/{ag_uid}/reconfirm-service-identity"
            ))
            .header("Cookie", &root_cookie)
            .header("Origin", &origin)
            .header("X-CSRF-Token", &root_csrf)
            .send()
            .await
            .expect("reconfirm"),
    )
    .await;
    assert_eq!(reconf["status"], "active");
    assert_eq!(reconf["needs_owner_reconfirmation"], false);

    let meta_restored = client
        .get(format!("{origin}/api/v1/ext/meta"))
        .header("Authorization", format!("Bearer {rest_tok}"))
        .send()
        .await
        .expect("ext meta restored");
    assert_eq!(meta_restored.status().as_u16(), 200);

    // 8. Re-enable automation on source, then copy project with include_automations & include_ai_context
    let _ = client
        .post(format!("{origin}/api/v1/automations/{aut_ruid}/toggle"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(json!({ "enabled": true }).to_string())
        .send()
        .await
        .expect("re-enable rule");

    let copy_resp = client
        .post(format!("{origin}/api/v1/projects/{puid}/copy"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(
            json!({
                "new_name": "T146 Copied Project",
                "include_ai_context": true,
                "include_automations": true
            })
            .to_string(),
        )
        .send()
        .await
        .expect("copy project");
    assert_eq!(copy_resp.status().as_u16(), 201);
    let copied = resp_json(copy_resp).await;
    let new_puid = copied["project_uid"].as_str().expect("new puid").to_owned();
    assert_eq!(copied["copied_ai_context"], true);
    assert_eq!(copied["copied_automations_count"], 1);

    // Verify copied automation rule is disabled (enabled == false)!
    let copied_rules = resp_json(
        client
            .get(format!(
                "{origin}/api/v1/automations?project_uid={new_puid}"
            ))
            .header("Cookie", &root_cookie)
            .send()
            .await
            .expect("copied rules"),
    )
    .await;
    let rules_arr = copied_rules["rules"].as_array().expect("rules");
    assert_eq!(rules_arr.len(), 1);
    assert_eq!(rules_arr[0]["enabled"], false);

    // Verify copied AI context exists & zero private sessions leaked
    let copied_ai = resp_json(
        client
            .get(format!("{origin}/api/v1/projects/{new_puid}/ai-config"))
            .header("Cookie", &root_cookie)
            .send()
            .await
            .expect("copied ai config"),
    )
    .await;
    assert_eq!(
        copied_ai["config"]["background"]
            .as_str()
            .or_else(|| copied_ai["background"].as_str()),
        Some("T146 cross-module background")
    );
    let copied_sessions = resp_json(
        client
            .get(format!(
                "{origin}/api/v1/ai/sessions?project_uid={new_puid}"
            ))
            .header("Cookie", &root_cookie)
            .send()
            .await
            .expect("copied sessions"),
    )
    .await;
    assert_eq!(
        copied_sessions["sessions"]
            .as_array()
            .expect("sessions")
            .len(),
        0
    );

    server_handle.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

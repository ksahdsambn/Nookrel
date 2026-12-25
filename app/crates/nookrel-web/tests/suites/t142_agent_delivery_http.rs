//! T142 End-to-End HTTP Integration Tests.
//!
//! Covers dual-channel REST and MCP deliverable submission, server-side readback verification,
//! stale lease rejection (409), pending_review post-TTL non-redispatch, human return preserving
//! immutable rev1 and committed document, MCP re-claim and rev2 resubmission, Agent self-approval
//! block (403), downgraded assigner rejection (403) with project_admin Mine takeover approval,
//! authorized auto-complete gating, and PRD 11.2 7-group REST OpenAPI 3.1 plus MCP parity.

use nookrel_adapters::bootstrap::InitRequest;
use nookrel_adapters::db::DbPool;
use nookrel_adapters::external_ops::RateLimitConfig;
use nookrel_adapters::projects::CreateProjectInput;
use nookrel_domain::sha256_b64url;
use nookrel_web::auth_api::AppServices;
use nookrel_web::{WebState, build_router_with_state};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use time::OffsetDateTime;

async fn resp_json(resp: reqwest::Response) -> Value {
    let txt = resp.text().await.expect("read response text");
    serde_json::from_str(&txt).unwrap_or_else(|e| panic!("invalid JSON ({e}): {txt}"))
}

async fn seed_human_and_session(
    services: &AppServices,
    user_uid: &str,
    username: &str,
    session_uid: &str,
    raw_token: &str,
    csrf: &str,
    now_ms: i64,
) -> (i64, String, String) {
    let uid = user_uid.to_owned();
    let uname = username.to_owned();
    let unorm = username.to_ascii_lowercase();
    let now_s = now_ms.to_string();
    let hash = sha256_b64url(raw_token.as_bytes());
    let suid = session_uid.to_owned();
    let c = csrf.to_owned();
    let user_id: i64 = services
        .pool
        .write(move |conn| {
            conn.execute(
                "INSERT INTO users (
                    user_uid, username_raw, username_norm, email_raw, email_norm,
                    password_hash, locale, account_kind, status, created_at, updated_at
                 ) VALUES (?1, ?2, ?3, NULL, NULL, 'hash', 'en', 'human', 'active', ?4, ?4)",
                (uid, uname, unorm, now_s.clone()),
            )?;
            let id = conn.last_insert_rowid();
            conn.execute(
                "INSERT INTO team_memberships (user_id, team_id, role, can_create_project, joined_at)
                 VALUES (?1, 1, 'member', 0, ?2)",
                (id, now_s),
            )?;
            conn.execute(
                "INSERT INTO sessions (
                    session_uid, user_id, token_hash, csrf_token, device_label, source_ip,
                    auth_generation, last_reauth_at_ms, created_at_ms, expires_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, 't142-web-test', '127.0.0.1', 1, ?5, ?5, ?6)",
                (suid, id, hash, c, now_ms, now_ms + 3_600_000),
            )?;
            Ok(id)
        })
        .await
        .expect("seed human and session");
    (
        user_id,
        format!("nookrel_session={raw_token}"),
        csrf.to_owned(),
    )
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
                 ) VALUES (?1, ?2, ?3, ?4, 't142-web-test', '127.0.0.1', 1, ?5, ?5, ?6)",
                (suid, user_id, hash, c, now_ms, now_ms + 3_600_000),
            )?;
            Ok(())
        })
        .await
        .expect("seed session");
    (format!("nookrel_session={raw_token}"), csrf.to_owned())
}

#[tokio::test]
async fn t142_http_delivery_mine_takeover_autocomplete_and_7_group_parity() {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();

    let mut dir: PathBuf = std::env::temp_dir();
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    dir.push(format!("nookrel-t142-web-{suffix}"));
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
            Some("init-secret-t142"),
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
            request_id: "req-init-t142".to_owned(),
            init_token: "init-secret-t142".to_owned(),
            team_name: "T142 Team".to_owned(),
            admin_username: "root142".to_owned(),
            admin_email: Some("root@t142.local".to_owned()),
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
        "ses-root-142",
        "nks_root_t142_tok",
        "csrf-root-t142",
        now_ms,
    )
    .await;
    let (_assigner_id, assigner_cookie, assigner_csrf) = seed_human_and_session(
        &services,
        "usr-assigner-http-142",
        "assigner_http_142",
        "ses-assigner-142",
        "nks_assigner_t142_tok",
        "csrf-assigner-t142",
        now_ms,
    )
    .await;
    let (_padmin_id, padmin_cookie, padmin_csrf) = seed_human_and_session(
        &services,
        "usr-padmin-http-142",
        "padmin_http_142",
        "ses-padmin-142",
        "nks_padmin_t142_tok",
        "csrf-padmin-t142",
        now_ms,
    )
    .await;

    let proj = services
        .projects
        .create_blank_project(
            root_id,
            &root_uid,
            "req-proj-142",
            CreateProjectInput {
                name: "T142 HTTP Project".to_owned(),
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
        .expect("create project");
    let puid = proj.project_uid.clone();

    // Add assigner (editor) and padmin (project_admin) to project
    services
        .pool
        .write({
            let pid = proj.id;
            move |conn| {
                conn.execute(
                    "INSERT INTO project_memberships (
                        project_id, subject_uid, subject_kind, role,
                        allow_export, allow_delete_own, allow_shared_layout,
                        granted_actions, explicit_deny_actions
                     ) VALUES (?1, 'usr-assigner-http-142', 'human', 'editor', 0, 0, 0, '', '')",
                    (pid,),
                )?;
                conn.execute(
                    "INSERT INTO project_memberships (
                        project_id, subject_uid, subject_kind, role,
                        allow_export, allow_delete_own, allow_shared_layout,
                        granted_actions, explicit_deny_actions
                     ) VALUES (?1, 'usr-padmin-http-142', 'human', 'project_admin', 1, 1, 1, '', '')",
                    (pid,),
                )?;
                Ok(())
            }
        })
        .await
        .expect("seed project memberships");

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .expect("client");

    // Create a real document via HTTP API
    let doc_resp = client
        .post(format!("{origin}/api/v1/projects/{puid}/docs"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(
            json!({
                "title": "T142 Deliverable Spec",
                "blocks": [
                    { "block_type": "paragraph", "content": [{ "type": "text", "text": "Committed deliverable content" }] }
                ]
            })
            .to_string(),
        )
        .send()
        .await
        .expect("create doc");
    assert_eq!(doc_resp.status().as_u16(), 201);
    let doc_json = resp_json(doc_resp).await;
    let doc_uid = doc_json["document"]["doc_uid"]
        .as_str()
        .or_else(|| doc_json["doc"]["doc_uid"].as_str())
        .or_else(|| doc_json["doc_uid"].as_str())
        .expect("doc_uid")
        .to_owned();

    // Create Agent with full 7-group grants + web login + REST + MCP
    let wiz_resp = client
        .post(format!("{origin}/api/v1/agents/wizard"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(
            json!({
                "display_name": "AgentDeliverHttp",
                "responsibility": "Full delivery lifecycle agent",
                "owner_user_uid": root_uid,
                "locale": "en",
                "project_grants": [
                    {
                        "project_uid": puid,
                        "role": "editor",
                        "granted_actions": [
                            "tasks",
                            "docs",
                            "tables",
                            "table_schema",
                            "table_records",
                            "workbooks",
                            "files",
                            "file_upload",
                            "file_download",
                            "member_manage",
                            "execution"
                        ],
                        "allow_export": true
                    }
                ],
                "web_login_enabled": true,
                "web_username": "agent_del_http_142",
                "web_password": "AgentDelHttp!2026",
                "rest_enabled": true,
                "mcp_enabled": true,
                "can_create_project": true
            })
            .to_string(),
        )
        .send()
        .await
        .expect("wiz");
    assert_eq!(wiz_resp.status().as_u16(), 201);
    let wiz = resp_json(wiz_resp).await;
    let agent_uid = wiz["agent"]["agent_uid"].as_str().expect("auid").to_owned();
    let toks = wiz["issued_tokens_once"].as_array().expect("toks");
    let rest_tok = toks.iter().find(|t| t["channel"] == "rest").expect("rest")["raw_token_once"]
        .as_str()
        .expect("rest raw")
        .to_owned();
    let mcp_tok = toks.iter().find(|t| t["channel"] == "mcp").expect("mcp")["raw_token_once"]
        .as_str()
        .expect("mcp raw")
        .to_owned();

    let agent_web_user_id: i64 = services
        .pool
        .read({
            let auid = agent_uid.clone();
            move |conn| {
                Ok(conn.query_row(
                    "SELECT web_user_id FROM agents WHERE agent_uid = ?1",
                    (auid,),
                    |r| r.get(0),
                )?)
            }
        })
        .await
        .expect("agent web user id");
    let (agent_cookie, agent_csrf) = seed_session(
        &services,
        agent_web_user_id,
        "ses-agt-142",
        "nks_agt_142_tok",
        "csrf-agt-142",
        now_ms,
    )
    .await;

    // -------------------------------------------------------------------------
    // Scenario 1: Old lease submit rejected (409), valid REST submit -> pending_review + in_progress
    // -------------------------------------------------------------------------
    let t1_resp = client
        .post(format!("{origin}/api/v1/projects/{puid}/agent-dispatches"))
        .header("Cookie", &assigner_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &assigner_csrf)
        .header("Content-Type", "application/json")
        .body(
            json!({
                "agent_uid": agent_uid,
                "title": "T1 Deliverable Review",
                "goal": "Draft T142 Deliverable Spec",
                "allow_auto_complete": false
            })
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

    // Claim with 1s TTL -> wait 1.2s -> re-claim
    let c1_old = resp_json(
        client
            .post(format!(
                "{origin}/api/v1/ext/projects/{puid}/tasks/{t1_uid}/claim"
            ))
            .header("Authorization", format!("Bearer {rest_tok}"))
            .header("Content-Type", "application/json")
            .body(json!({ "lease_ttl_secs": 1 }).to_string())
            .send()
            .await
            .expect("c1 old"),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(1200)).await;
    let c1_new = resp_json(
        client
            .post(format!(
                "{origin}/api/v1/ext/projects/{puid}/tasks/{t1_uid}/claim"
            ))
            .header("Authorization", format!("Bearer {rest_tok}"))
            .header("Content-Type", "application/json")
            .body(json!({ "lease_ttl_secs": 1 }).to_string())
            .send()
            .await
            .expect("c1 new"),
    )
    .await;

    // Old lease submit -> 409 LEASE_EXPIRED_OR_STALE
    let stale_del = client
        .post(format!("{origin}/api/v1/ext/projects/{puid}/tasks/{t1_uid}/deliver"))
        .header("Authorization", format!("Bearer {rest_tok}"))
        .header("Content-Type", "application/json")
        .body(
            json!({
                "lease_token": c1_old["lease_token"],
                "lease_generation": c1_old["lease_generation"],
                "deliverable_links": [{ "resource_type": "doc", "resource_uid": doc_uid, "label": "Spec" }],
                "change_summary": "Stale submit"
            })
            .to_string(),
        )
        .send()
        .await
        .expect("stale del");
    assert_eq!(stale_del.status().as_u16(), 409);
    assert_eq!(resp_json(stale_del).await["code"], "LEASE_EXPIRED_OR_STALE");

    // Current lease submit -> 200 pending_review + in_progress
    let del1_resp = client
        .post(format!("{origin}/api/v1/ext/projects/{puid}/tasks/{t1_uid}/deliver"))
        .header("Authorization", format!("Bearer {rest_tok}"))
        .header("Content-Type", "application/json")
        .body(
            json!({
                "lease_token": c1_new["lease_token"],
                "lease_generation": c1_new["lease_generation"],
                "deliverable_links": [{ "resource_type": "doc", "resource_uid": doc_uid, "label": "Spec v1" }],
                "change_summary": "Initial verified draft"
            })
            .to_string(),
        )
        .send()
        .await
        .expect("del1");
    assert_eq!(del1_resp.status().as_u16(), 200);
    let del1 = resp_json(del1_resp).await;
    let del1_uid = del1["delivery"]["delivery_uid"]
        .as_str()
        .expect("del1 uid")
        .to_owned();
    assert_eq!(del1["delivery"]["revision_no"], 1);
    assert_eq!(del1["delivery"]["verification_passed"], true);
    assert_eq!(del1["delivery"]["status"], "pending_review");
    assert_eq!(del1["dispatch"]["execution_state"], "pending_review");
    assert_eq!(del1["dispatch"]["task_status"], "in_progress");

    // Wait 1.2s past 1s TTL -> poll MUST NOT re-dispatch T1!
    tokio::time::sleep(Duration::from_millis(1200)).await;
    let poll_after = resp_json(
        client
            .get(format!(
                "{origin}/api/v1/ext/agent/tasks/poll?project_uid={puid}"
            ))
            .header("Authorization", format!("Bearer {rest_tok}"))
            .send()
            .await
            .expect("poll"),
    )
    .await;
    assert!(
        !poll_after["items"]
            .as_array()
            .expect("items")
            .iter()
            .any(|i| i["task_uid"] == t1_uid)
    );

    // -------------------------------------------------------------------------
    // Scenario 2: Human Return -> MCP Re-Claim & Rev2 -> Agent Self-Approval Blocked ->
    //             Downgraded Assigner Blocked -> Project Admin Mine Takeover Approve
    // -------------------------------------------------------------------------
    let ret_resp = client
        .post(format!(
            "{origin}/api/v1/projects/{puid}/agent-dispatches/{t1_uid}/deliveries/{del1_uid}/return"
        ))
        .header("Cookie", &assigner_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &assigner_csrf)
        .header("Content-Type", "application/json")
        .body(json!({ "feedback": "Please add cost breakdown" }).to_string())
        .send()
        .await
        .expect("return");
    assert_eq!(ret_resp.status().as_u16(), 200);
    let ret_b = resp_json(ret_resp).await;
    assert_eq!(ret_b["delivery"]["status"], "returned");
    assert_eq!(ret_b["dispatch"]["execution_state"], "waiting_pickup");
    assert_eq!(ret_b["dispatch"]["task_status"], "in_progress");

    // Verify doc still accessible & intact
    let doc_check = client
        .get(format!("{origin}/api/v1/docs/{doc_uid}"))
        .header("Cookie", &root_cookie)
        .send()
        .await
        .expect("doc check");
    assert_eq!(doc_check.status().as_u16(), 200);

    // Agent re-claims & submits rev2 via MCP
    let mcp_c2 = resp_json(
        client
            .post(format!("{origin}/mcp"))
            .header("Authorization", format!("Bearer {mcp_tok}"))
            .header("Content-Type", "application/json")
            .body(
                json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "tools/call",
                    "params": {
                        "name": "nookrel.agent.tasks.claim",
                        "arguments": { "project_uid": puid, "task_uid": t1_uid, "lease_ttl_secs": 30 }
                    }
                })
                .to_string(),
            )
            .send()
            .await
            .expect("mcp c2"),
    )
    .await;
    let m_tok = mcp_c2["result"]["structuredContent"]["data"]["lease_token"]
        .as_str()
        .expect("m tok")
        .to_owned();
    let m_gen = mcp_c2["result"]["structuredContent"]["data"]["lease_generation"]
        .as_i64()
        .expect("m gen");

    let mcp_del2 = resp_json(
        client
            .post(format!("{origin}/mcp"))
            .header("Authorization", format!("Bearer {mcp_tok}"))
            .header("Content-Type", "application/json")
            .body(
                json!({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "tools/call",
                    "params": {
                        "name": "nookrel.agent.tasks.deliver",
                        "arguments": {
                            "project_uid": puid,
                            "task_uid": t1_uid,
                            "lease_token": m_tok,
                            "lease_generation": m_gen,
                            "deliverable_links": [{ "resource_type": "doc", "resource_uid": doc_uid, "label": "Spec v2" }],
                            "change_summary": "Added cost breakdown"
                        }
                    }
                })
                .to_string(),
            )
            .send()
            .await
            .expect("mcp del2"),
    )
    .await;
    assert_eq!(mcp_del2["result"]["isError"], false);
    let del2_uid = mcp_del2["result"]["structuredContent"]["data"]["delivery"]["delivery_uid"]
        .as_str()
        .expect("del2 uid")
        .to_owned();

    // REST & MCP deliveries.list parity (both return 2 revisions)
    let rest_list = resp_json(
        client
            .get(format!(
                "{origin}/api/v1/ext/projects/{puid}/tasks/{t1_uid}/deliveries"
            ))
            .header("Authorization", format!("Bearer {rest_tok}"))
            .send()
            .await
            .expect("rest list"),
    )
    .await;
    assert_eq!(rest_list["items"].as_array().expect("items").len(), 2);

    let mcp_list = resp_json(
        client
            .post(format!("{origin}/mcp"))
            .header("Authorization", format!("Bearer {mcp_tok}"))
            .header("Content-Type", "application/json")
            .body(
                json!({
                    "jsonrpc": "2.0",
                    "id": 3,
                    "method": "tools/call",
                    "params": {
                        "name": "nookrel.agent.tasks.deliveries.list",
                        "arguments": { "project_uid": puid, "task_uid": t1_uid }
                    }
                })
                .to_string(),
            )
            .send()
            .await
            .expect("mcp list"),
    )
    .await;
    assert_eq!(
        mcp_list["result"]["structuredContent"]["data"]["items"]
            .as_array()
            .expect("mcp items")
            .len(),
        2
    );

    // Agent web session trying to self-approve -> 403 AGENT_SELF_APPROVAL_FORBIDDEN
    let self_app = client
        .post(format!(
            "{origin}/api/v1/projects/{puid}/agent-dispatches/{t1_uid}/deliveries/{del2_uid}/approve"
        ))
        .header("Cookie", &agent_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &agent_csrf)
        .header("Content-Type", "application/json")
        .body(json!({ "feedback": "self" }).to_string())
        .send()
        .await
        .expect("self app");
    assert_eq!(self_app.status().as_u16(), 403);
    assert_eq!(
        resp_json(self_app).await["code"],
        "AGENT_SELF_APPROVAL_FORBIDDEN"
    );

    // Downgrade assigner to viewer -> 403 REVIEWER_PERMISSION_REQUIRED; project_admin Mine shows reviewer_takeover = true!
    services
        .pool
        .write({
            let pid = proj.id;
            move |conn| {
                conn.execute(
                    "UPDATE project_memberships SET role = 'viewer'
                     WHERE project_id = ?1 AND subject_uid = 'usr-assigner-http-142'",
                    (pid,),
                )?;
                Ok(())
            }
        })
        .await
        .expect("downgrade assigner");

    let downgraded_app = client
        .post(format!(
            "{origin}/api/v1/projects/{puid}/agent-dispatches/{t1_uid}/deliveries/{del2_uid}/approve"
        ))
        .header("Cookie", &assigner_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &assigner_csrf)
        .header("Content-Type", "application/json")
        .body(json!({ "feedback": "viewer attempt" }).to_string())
        .send()
        .await
        .expect("downgraded app");
    assert_eq!(downgraded_app.status().as_u16(), 403);
    assert_eq!(
        resp_json(downgraded_app).await["code"],
        "REVIEWER_PERMISSION_REQUIRED"
    );

    let padmin_mine = resp_json(
        client
            .get(format!("{origin}/api/v1/mine"))
            .header("Cookie", &padmin_cookie)
            .send()
            .await
            .expect("padmin mine"),
    )
    .await;
    let padmin_item = padmin_mine["pending_agent_deliveries"]
        .as_array()
        .expect("pending_agent_deliveries")
        .iter()
        .find(|d| d["delivery_uid"] == del2_uid)
        .expect("rev2 in padmin mine");
    assert_eq!(padmin_item["reviewer_takeover"], true);

    let padmin_app = client
        .post(format!(
            "{origin}/api/v1/projects/{puid}/agent-dispatches/{t1_uid}/deliveries/{del2_uid}/approve"
        ))
        .header("Cookie", &padmin_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &padmin_csrf)
        .header("Content-Type", "application/json")
        .body(json!({ "feedback": "Approved by project_admin" }).to_string())
        .send()
        .await
        .expect("padmin app");
    assert_eq!(padmin_app.status().as_u16(), 200);
    let padmin_app_b = resp_json(padmin_app).await;
    assert_eq!(padmin_app_b["delivery"]["status"], "approved");
    assert_eq!(padmin_app_b["dispatch"]["execution_state"], "completed");
    assert_eq!(padmin_app_b["dispatch"]["task_status"], "done");

    // -------------------------------------------------------------------------
    // Scenario 3: Auto-complete gating (broken link stays pending_review; valid link auto-completes)
    // -------------------------------------------------------------------------
    let t2_uid = resp_json(
        client
            .post(format!("{origin}/api/v1/projects/{puid}/agent-dispatches"))
            .header("Cookie", &padmin_cookie)
            .header("Origin", &origin)
            .header("X-CSRF-Token", &padmin_csrf)
            .header("Content-Type", "application/json")
            .body(
                json!({
                    "agent_uid": agent_uid,
                    "title": "T2 Auto Broken",
                    "goal": "Verify broken link does not auto-complete",
                    "allow_auto_complete": true
                })
                .to_string(),
            )
            .send()
            .await
            .expect("t2"),
    )
    .await["task_uid"]
        .as_str()
        .expect("t2 uid")
        .to_owned();
    let c2 = resp_json(
        client
            .post(format!(
                "{origin}/api/v1/ext/projects/{puid}/tasks/{t2_uid}/claim"
            ))
            .header("Authorization", format!("Bearer {rest_tok}"))
            .header("Content-Type", "application/json")
            .body(json!({ "lease_ttl_secs": 30 }).to_string())
            .send()
            .await
            .expect("c2"),
    )
    .await;
    let d2_broken = resp_json(
        client
            .post(format!("{origin}/api/v1/ext/projects/{puid}/tasks/{t2_uid}/deliver"))
            .header("Authorization", format!("Bearer {rest_tok}"))
            .header("Content-Type", "application/json")
            .body(
                json!({
                    "lease_token": c2["lease_token"],
                    "lease_generation": c2["lease_generation"],
                    "deliverable_links": [{ "resource_type": "doc", "resource_uid": "doc_missing_999", "label": "Missing" }],
                    "change_summary": "Broken artifact link"
                })
                .to_string(),
            )
            .send()
            .await
            .expect("d2 broken"),
    )
    .await;
    assert_eq!(d2_broken["delivery"]["verification_passed"], false);
    assert_eq!(d2_broken["dispatch"]["execution_state"], "pending_review");
    assert_eq!(d2_broken["dispatch"]["task_status"], "in_progress");

    let t3_uid = resp_json(
        client
            .post(format!("{origin}/api/v1/projects/{puid}/agent-dispatches"))
            .header("Cookie", &padmin_cookie)
            .header("Origin", &origin)
            .header("X-CSRF-Token", &padmin_csrf)
            .header("Content-Type", "application/json")
            .body(
                json!({
                    "agent_uid": agent_uid,
                    "title": "T3 Auto Verified",
                    "goal": "Verified link auto-completes",
                    "allow_auto_complete": true
                })
                .to_string(),
            )
            .send()
            .await
            .expect("t3"),
    )
    .await["task_uid"]
        .as_str()
        .expect("t3 uid")
        .to_owned();
    let c3 = resp_json(
        client
            .post(format!(
                "{origin}/api/v1/ext/projects/{puid}/tasks/{t3_uid}/claim"
            ))
            .header("Authorization", format!("Bearer {rest_tok}"))
            .header("Content-Type", "application/json")
            .body(json!({ "lease_ttl_secs": 30 }).to_string())
            .send()
            .await
            .expect("c3"),
    )
    .await;
    let d3_auto = resp_json(
        client
            .post(format!("{origin}/api/v1/ext/projects/{puid}/tasks/{t3_uid}/deliver"))
            .header("Authorization", format!("Bearer {rest_tok}"))
            .header("Content-Type", "application/json")
            .body(
                json!({
                    "lease_token": c3["lease_token"],
                    "lease_generation": c3["lease_generation"],
                    "deliverable_links": [{ "resource_type": "doc", "resource_uid": doc_uid, "label": "Verified Spec" }],
                    "change_summary": "Verified low-risk completion"
                })
                .to_string(),
            )
            .send()
            .await
            .expect("d3 auto"),
    )
    .await;
    assert_eq!(d3_auto["delivery"]["verification_passed"], true);
    assert_eq!(d3_auto["delivery"]["status"], "auto_completed");
    assert_eq!(d3_auto["dispatch"]["execution_state"], "completed");
    assert_eq!(d3_auto["dispatch"]["task_status"], "done");

    // -------------------------------------------------------------------------
    // Scenario 4: PRD 11.2 7-Group OpenAPI 3.1 + MCP tools/list Parity Check
    // -------------------------------------------------------------------------
    let oa = resp_json(
        client
            .get(format!("{origin}/api/v1/openapi.json"))
            .send()
            .await
            .expect("openapi"),
    )
    .await;
    let paths = oa["paths"].as_object().expect("paths object");
    for required_path in [
        // 1. Projects & Search
        "/api/v1/ext/projects",
        "/api/v1/ext/search",
        // 2. Tasks & Agent Delivery
        "/api/v1/ext/agent/tasks/poll",
        "/api/v1/ext/projects/{project_uid}/tasks/{task_uid}/claim",
        "/api/v1/ext/projects/{project_uid}/tasks/{task_uid}/progress",
        "/api/v1/ext/projects/{project_uid}/tasks/{task_uid}/deliver",
        "/api/v1/ext/projects/{project_uid}/tasks/{task_uid}/deliveries",
        // 3. Docs
        "/api/v1/ext/projects/{project_uid}/docs",
        // 4. Tables
        "/api/v1/ext/projects/{project_uid}/tables",
        // 5. Workbooks
        "/api/v1/ext/projects/{project_uid}/workbooks",
        // 6. Files
        "/api/v1/ext/projects/{project_uid}/files",
        // 7. Execution & Recovery
        "/api/v1/ext/projects/{project_uid}/ai/change-plans",
        "/api/v1/ext/projects/{project_uid}/ai/runs/{run_uid}",
        "/api/v1/ext/result-refs/{ref_uid}",
    ] {
        assert!(
            paths.contains_key(required_path),
            "missing OpenAPI 3.1 path: {required_path}"
        );
    }

    let mcp_tools_resp = resp_json(
        client
            .post(format!("{origin}/mcp"))
            .header("Authorization", format!("Bearer {mcp_tok}"))
            .header("Content-Type", "application/json")
            .body(
                json!({ "jsonrpc": "2.0", "id": 99, "method": "tools/list", "params": {} })
                    .to_string(),
            )
            .send()
            .await
            .expect("mcp tools/list"),
    )
    .await;
    let mcp_names: HashSet<&str> = mcp_tools_resp["result"]["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    for tool in [
        "nookrel.projects.list",
        "nookrel.search.query",
        "nookrel.agent.tasks.poll",
        "nookrel.agent.tasks.claim",
        "nookrel.agent.tasks.deliver",
        "nookrel.agent.tasks.deliveries.list",
        "nookrel.docs.list",
        "nookrel.tables.list",
        "nookrel.workbooks.list",
        "nookrel.files.list",
        "nookrel.plans.create",
        "nookrel.runs.get",
    ] {
        assert!(mcp_names.contains(tool), "missing MCP tool: {tool}");
    }

    server_handle.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

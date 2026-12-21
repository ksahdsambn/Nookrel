//! T139 End-to-End HTTP Integration Tests:
//! Agent Management Center, API Management Overview, Isolated Token Lifecycle,
//! Allowlisted Project Member Maintenance with Human Confirmation, Browser-Agent
//! Self-Approval Rejection, REST & MCP Parity, and OpenAPI 3.1 Contract.

use nookrel_adapters::bootstrap::InitRequest;
use nookrel_adapters::db::DbPool;
use nookrel_adapters::external_ops::RateLimitConfig;
use nookrel_adapters::oauth_service::{
    OAuthAuthorizeDecisionInput, OAuthCodeExchangeInput, OAuthRegisterClientInput,
};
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
                 ) VALUES (?1, ?2, ?3, ?4, 't139-web-test', '127.0.0.1', 1, ?5, ?5, ?6)",
                (suid, user_id, hash, c, now_ms, now_ms + 3_600_000),
            )?;
            Ok(())
        })
        .await
        .expect("seed session");
    (format!("nookrel_session={raw_token}"), csrf.to_owned())
}

async fn seed_human_member(
    services: &AppServices,
    user_uid: &str,
    username: &str,
    now_ms: i64,
) -> i64 {
    let uid = user_uid.to_owned();
    let uname = username.to_owned();
    let unorm = username.to_ascii_lowercase();
    let now_s = now_ms.to_string();
    services
        .pool
        .write(move |conn| {
            conn.execute(
                "INSERT INTO users (
                    user_uid, username_raw, username_norm, email_raw, email_norm,
                    password_hash, locale, account_kind, status, created_at, updated_at
                 ) VALUES (?1, ?2, ?3, NULL, NULL, 'hash', 'en', 'human', 'active', ?4, ?4)",
                (&uid, &uname, &unorm, &now_s),
            )?;
            let id = conn.last_insert_rowid();
            conn.execute(
                "INSERT INTO team_memberships (user_id, team_id, role, can_create_project, joined_at)
                 VALUES (?1, 1, 'member', 0, ?2)",
                (id, &now_s),
            )?;
            Ok(id)
        })
        .await
        .expect("seed human member")
}

#[tokio::test]
async fn t139_full_http_agent_mgmt_api_overview_and_allowlisted_member_flow() {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();

    let mut dir: PathBuf = std::env::temp_dir();
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    dir.push(format!("nookrel-t139-web-{suffix}"));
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
            Some("init-secret-t139"),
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

    let state = WebState {
        services: Some(services.clone()),
        ..WebState::default()
    };
    let router = build_router_with_state(state);
    let server_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    let init = services
        .bootstrap
        .initialize(InitRequest {
            request_id: "req-init-t139".to_owned(),
            init_token: "init-secret-t139".to_owned(),
            team_name: "T139 Team".to_owned(),
            admin_username: "root139".to_owned(),
            admin_email: Some("root@t139.local".to_owned()),
            admin_password: "RootPassword!123".to_owned(),
            visitor_locale: Some("zh-CN".to_owned()),
        })
        .await
        .expect("bootstrap root");
    let root_id = init.admin_user.id;
    let root_uid = init.admin_user.user_uid;
    let now_ms = OffsetDateTime::now_utc().unix_timestamp() * 1000;

    let padmin_id = seed_human_member(&services, "usr-padmin-web", "padminweb", now_ms).await;
    let _alice_id = seed_human_member(&services, "usr-alice-web", "aliceweb", now_ms).await;
    let _bob_id = seed_human_member(&services, "usr-bob-web", "bobweb", now_ms).await;
    let _charlie_id = seed_human_member(&services, "usr-charlie-web", "charlieweb", now_ms).await;

    let proj_a = services
        .projects
        .create_blank_project(
            root_id,
            &root_uid,
            "req-proj-a",
            CreateProjectInput {
                name: "T139 Alpha".to_owned(),
                description: "Primary project".to_owned(),
                icon: "bot".to_owned(),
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
        .expect("proj_a");
    let proj_b = services
        .projects
        .create_blank_project(
            root_id,
            &root_uid,
            "req-proj-b",
            CreateProjectInput {
                name: "T139 Beta".to_owned(),
                description: "Other project".to_owned(),
                icon: "lock".to_owned(),
                color: "#dc2626".to_owned(),
                owner_user_id: Some(root_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now_ms,
        )
        .await
        .expect("proj_b");

    // Grant usr-padmin-web project_admin ONLY on proj_a
    services
        .pool
        .write({
            let pid_a = proj_a.id;
            move |conn| {
                conn.execute(
                    "INSERT INTO project_memberships (
                        project_id, subject_uid, subject_kind, role,
                        allow_export, allow_delete_own, allow_shared_layout,
                        granted_actions, explicit_deny_actions
                     ) VALUES (?1, 'usr-padmin-web', 'human', 'project_admin', 1, 1, 1, '', '')",
                    (pid_a,),
                )?;
                Ok(())
            }
        })
        .await
        .expect("grant padmin on proj_a");

    let (root_cookie, root_csrf) = seed_session(
        &services,
        root_id,
        "ses-root-139",
        "nks_root_t139_tok",
        "csrf-root-t139",
        now_ms,
    )
    .await;
    let (padmin_cookie, padmin_csrf) = seed_session(
        &services,
        padmin_id,
        "ses-padmin-139",
        "nks_padmin_t139_tok",
        "csrf-padmin-t139",
        now_ms,
    )
    .await;

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .expect("reqwest client");

    // 1. CSRF enforcement: POST /api/v1/agents/wizard without CSRF header -> 403 CSRF_REJECTED
    let no_csrf = client
        .post(format!("{origin}/api/v1/agents/wizard"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("Content-Type", "application/json")
        .body(
            json!({
                "display_name": "ShouldFailCsrf",
                "responsibility": "No CSRF",
                "owner_user_uid": root_uid
            })
            .to_string(),
        )
        .send()
        .await
        .expect("no csrf send");
    assert_eq!(no_csrf.status().as_u16(), 403);
    let no_csrf_body = resp_json(no_csrf).await;
    assert_eq!(no_csrf_body["code"], "CSRF_REJECTED");

    // 2. Create Agent via Wizard (root_admin + CSRF) -> 201 with one-time REST & MCP tokens
    let wiz_resp = client
        .post(format!("{origin}/api/v1/agents/wizard"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(
            json!({
                "display_name": "WebWizardBot",
                "responsibility": "Automated project helper",
                "owner_user_uid": root_uid,
                "avatar_color": "#0f766e",
                "avatar_initials": "WW",
                "locale": "en",
                "project_grants": [{
                    "project_uid": proj_a.project_uid,
                    "role": "viewer",
                    "granted_actions": ["tasks", "docs"]
                }],
                "web_login_enabled": true,
                "web_username": "web_wiz_bot",
                "web_password": "WebWizBotPass!2026",
                "rest_enabled": true,
                "mcp_enabled": true,
                "approval_policy": "preview",
                "quota_rpm": 60,
                "quota_daily_calls": 5000
            })
            .to_string(),
        )
        .send()
        .await
        .expect("wizard send");
    assert_eq!(wiz_resp.status().as_u16(), 201);
    assert_eq!(
        wiz_resp
            .headers()
            .get("cache-control")
            .and_then(|v| v.to_str().ok()),
        Some("private, no-store, max-age=0")
    );
    let wiz_body = resp_json(wiz_resp).await;
    let agent_uid = wiz_body["agent"]["agent_uid"]
        .as_str()
        .expect("agent_uid")
        .to_owned();
    assert_eq!(wiz_body["agent"]["default_ttl_days"], 90);
    assert_eq!(wiz_body["agent"]["project_grants"][0]["role"], "viewer");
    let issued = wiz_body["issued_tokens_once"]
        .as_array()
        .expect("issued_tokens_once");
    assert_eq!(issued.len(), 2);
    let rest_tok_obj = issued
        .iter()
        .find(|t| t["channel"] == "rest")
        .expect("rest");
    let mcp_tok_obj = issued.iter().find(|t| t["channel"] == "mcp").expect("mcp");
    let rest_uid = rest_tok_obj["token_uid"]
        .as_str()
        .expect("rest uid")
        .to_owned();
    let rest_raw = rest_tok_obj["raw_token_once"]
        .as_str()
        .expect("rest raw")
        .to_owned();
    let mcp_raw = mcp_tok_obj["raw_token_once"]
        .as_str()
        .expect("mcp raw")
        .to_owned();

    // 3. Re-read detailed list, single detail, and API overview -> NEVER echo plaintext secrets!
    for url in [
        format!("{origin}/api/v1/agents/detailed"),
        format!("{origin}/api/v1/agents/{agent_uid}/detail"),
        format!("{origin}/api/v1/api-management/overview"),
    ] {
        let r = client
            .get(&url)
            .header("Cookie", &root_cookie)
            .send()
            .await
            .expect("get url");
        assert_eq!(r.status().as_u16(), 200, "url={url}");
        assert_eq!(
            r.headers()
                .get("cache-control")
                .and_then(|v| v.to_str().ok()),
            Some("private, no-store, max-age=0")
        );
        let text = r.text().await.expect("body text");
        assert!(!text.contains(&rest_raw), "REST raw token leaked in {url}");
        assert!(!text.contains(&mcp_raw), "MCP raw token leaked in {url}");
    }

    // Non-root_admin gets 403 on /api/v1/agents/detailed & /api/v1/api-management/overview
    let padmin_list = client
        .get(format!("{origin}/api/v1/agents/detailed"))
        .header("Cookie", &padmin_cookie)
        .send()
        .await
        .expect("padmin detailed");
    assert_eq!(padmin_list.status().as_u16(), 403);
    let padmin_ov = client
        .get(format!("{origin}/api/v1/api-management/overview"))
        .header("Cookie", &padmin_cookie)
        .send()
        .await
        .expect("padmin overview");
    assert_eq!(padmin_ov.status().as_u16(), 403);

    // 4. Update config + test connection
    let cfg_resp = client
        .post(format!("{origin}/api/v1/agents/{agent_uid}/config"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(
            json!({
                "default_ttl_days": 7,
                "approval_policy": "manual_all",
                "quota_rpm": 90
            })
            .to_string(),
        )
        .send()
        .await
        .expect("config send");
    assert_eq!(cfg_resp.status().as_u16(), 200);
    let cfg_body = resp_json(cfg_resp).await;
    assert_eq!(cfg_body["default_ttl_days"], 7);
    assert_eq!(cfg_body["approval_policy"], "manual_all");

    let tc_resp = client
        .post(format!(
            "{origin}/api/v1/agents/{agent_uid}/test-connection"
        ))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .send()
        .await
        .expect("test conn");
    assert_eq!(tc_resp.status().as_u16(), 200);
    let tc_body = resp_json(tc_resp).await;
    assert_eq!(tc_body["overall_ok"], true);

    // 5. project_admin CAN update project-grants on proj_a (adding member_manage),
    //    CANNOT touch proj_b (403), CANNOT issue tokens (403)!
    let pa_grant = client
        .post(format!("{origin}/api/v1/agents/{agent_uid}/project-grants"))
        .header("Cookie", &padmin_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &padmin_csrf)
        .header("Content-Type", "application/json")
        .body(
            json!({
                "project_uid": proj_a.project_uid,
                "role": "editor",
                "granted_actions": ["tasks", "docs", "member_manage"]
            })
            .to_string(),
        )
        .send()
        .await
        .expect("pa grant");
    assert_eq!(pa_grant.status().as_u16(), 200);

    let pa_other = client
        .post(format!("{origin}/api/v1/agents/{agent_uid}/project-grants"))
        .header("Cookie", &padmin_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &padmin_csrf)
        .header("Content-Type", "application/json")
        .body(
            json!({
                "project_uid": proj_b.project_uid,
                "role": "viewer",
                "granted_actions": ["tasks"]
            })
            .to_string(),
        )
        .send()
        .await
        .expect("pa other");
    assert_eq!(pa_other.status().as_u16(), 403);

    let pa_tok = client
        .post(format!("{origin}/api/v1/agents/{agent_uid}/tokens"))
        .header("Cookie", &padmin_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &padmin_csrf)
        .header("Content-Type", "application/json")
        .body(json!({ "channel": "rest", "label": "denied" }).to_string())
        .send()
        .await
        .expect("pa tok");
    assert_eq!(pa_tok.status().as_u16(), 403);

    // 6. Isolated token lifecycle over HTTP: rotate -> single-channel revoke -> reissue
    let rot_resp = client
        .post(format!(
            "{origin}/api/v1/agents/{agent_uid}/tokens/{rest_uid}/rotate"
        ))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(json!({ "ttl_days": 14, "revoke_old_immediately": true }).to_string())
        .send()
        .await
        .expect("rotate");
    assert_eq!(rot_resp.status().as_u16(), 201);
    let rot_body = resp_json(rot_resp).await;
    let rot_uid = rot_body["token_uid"].as_str().expect("rot uid").to_owned();
    let rot_raw = rot_body["raw_token_once"]
        .as_str()
        .expect("rot raw")
        .to_owned();

    // Old REST key -> 401; rotated REST key -> 200
    let old_meta = client
        .get(format!("{origin}/api/v1/ext/meta"))
        .header("Authorization", format!("Bearer {rest_raw}"))
        .send()
        .await
        .expect("old meta");
    assert_eq!(old_meta.status().as_u16(), 401);

    let rot_meta = client
        .get(format!("{origin}/api/v1/ext/meta"))
        .header("Authorization", format!("Bearer {rot_raw}"))
        .send()
        .await
        .expect("rot meta");
    assert_eq!(rot_meta.status().as_u16(), 200);

    // Single-channel revoke of rotated REST key -> REST 401, MCP STILL 200!
    let rev_resp = client
        .post(format!(
            "{origin}/api/v1/agents/{agent_uid}/tokens/{rot_uid}/revoke"
        ))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(json!({ "reason": "isolate_rest_only" }).to_string())
        .send()
        .await
        .expect("revoke");
    assert_eq!(rev_resp.status().as_u16(), 200);

    let rev_meta = client
        .get(format!("{origin}/api/v1/ext/meta"))
        .header("Authorization", format!("Bearer {rot_raw}"))
        .send()
        .await
        .expect("rev meta");
    assert_eq!(rev_meta.status().as_u16(), 401);

    let mcp_still = client
        .post(format!("{origin}/mcp"))
        .header("Authorization", format!("Bearer {mcp_raw}"))
        .header("Content-Type", "application/json")
        .body(
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/list",
                "params": {}
            })
            .to_string(),
        )
        .send()
        .await
        .expect("mcp tools list");
    assert_eq!(mcp_still.status().as_u16(), 200);
    let mcp_list_body = resp_json(mcp_still).await;
    let mcp_tool_names: Vec<&str> = mcp_list_body["result"]["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(mcp_tool_names.contains(&"nookrel.projects.members.request_change"));
    assert!(mcp_tool_names.contains(&"nookrel.projects.members.list_changes"));

    // Lost-key reissue -> brand new working REST key!
    let reiss_resp = client
        .post(format!(
            "{origin}/api/v1/agents/{agent_uid}/tokens/{rot_uid}/reissue"
        ))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(json!({ "ttl_days": 21 }).to_string())
        .send()
        .await
        .expect("reissue");
    assert_eq!(reiss_resp.status().as_u16(), 201);
    let reiss_body = resp_json(reiss_resp).await;
    let active_rest_raw = reiss_body["raw_token_once"]
        .as_str()
        .expect("reissued raw")
        .to_owned();

    // 7. Member allowlist policy + REST/MCP member-changes + Agent self-approval block + Human confirm!
    let pol_resp = client
        .post(format!(
            "{origin}/api/v1/projects/{}/agent-member-policies",
            proj_a.project_uid
        ))
        .header("Cookie", &padmin_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &padmin_csrf)
        .header("Content-Type", "application/json")
        .body(
            json!({
                "agent_uid": agent_uid,
                "enabled": true,
                "allowed_user_uids": ["usr-alice-web", "usr-bob-web"],
                "allowed_roles": ["editor", "viewer"],
                "max_members_per_run": 5,
                "max_total_managed": 10
            })
            .to_string(),
        )
        .send()
        .await
        .expect("upsert policy");
    assert_eq!(pol_resp.status().as_u16(), 200);

    let list_pol = client
        .get(format!(
            "{origin}/api/v1/projects/{}/agent-member-policies",
            proj_a.project_uid
        ))
        .header("Cookie", &padmin_cookie)
        .send()
        .await
        .expect("list policy");
    assert_eq!(list_pol.status().as_u16(), 200);
    let list_pol_body = resp_json(list_pol).await;
    assert_eq!(list_pol_body["policies"].as_array().expect("pols").len(), 1);

    // REST negative: off-list user -> 403 MEMBER_NOT_IN_ALLOWLIST
    let rest_off = client
        .post(format!(
            "{origin}/api/v1/ext/projects/{}/member-changes",
            proj_a.project_uid
        ))
        .header("Authorization", format!("Bearer {active_rest_raw}"))
        .header("Content-Type", "application/json")
        .body(
            json!({
                "action": "add_member",
                "target_user_uid": "usr-charlie-web",
                "target_role": "viewer",
                "reason": "offlist"
            })
            .to_string(),
        )
        .send()
        .await
        .expect("rest offlist");
    assert_eq!(rest_off.status().as_u16(), 403);
    assert_eq!(resp_json(rest_off).await["code"], "MEMBER_NOT_IN_ALLOWLIST");

    // REST negative: role ceiling -> 403 AGENT_ROLE_CEILING_EXCEEDED
    let rest_ceil = client
        .post(format!(
            "{origin}/api/v1/ext/projects/{}/member-changes",
            proj_a.project_uid
        ))
        .header("Authorization", format!("Bearer {active_rest_raw}"))
        .header("Content-Type", "application/json")
        .body(
            json!({
                "action": "add_member",
                "target_user_uid": "usr-alice-web",
                "target_role": "project_admin",
                "reason": "escalate"
            })
            .to_string(),
        )
        .send()
        .await
        .expect("rest ceil");
    assert_eq!(rest_ceil.status().as_u16(), 403);
    assert_eq!(
        resp_json(rest_ceil).await["code"],
        "AGENT_ROLE_CEILING_EXCEEDED"
    );

    // REST negative: self-modify -> 403 AGENT_SELF_OR_AGENT_AUTH_FORBIDDEN
    let rest_self = client
        .post(format!(
            "{origin}/api/v1/ext/projects/{}/member-changes",
            proj_a.project_uid
        ))
        .header("Authorization", format!("Bearer {active_rest_raw}"))
        .header("Content-Type", "application/json")
        .body(
            json!({
                "action": "add_member",
                "target_user_uid": agent_uid,
                "target_role": "editor",
                "reason": "self"
            })
            .to_string(),
        )
        .send()
        .await
        .expect("rest self");
    assert_eq!(rest_self.status().as_u16(), 403);
    assert_eq!(
        resp_json(rest_self).await["code"],
        "AGENT_SELF_OR_AGENT_AUTH_FORBIDDEN"
    );

    // REST valid: request add alice -> 201 pending_confirmation
    let rest_ok = client
        .post(format!(
            "{origin}/api/v1/ext/projects/{}/member-changes",
            proj_a.project_uid
        ))
        .header("Authorization", format!("Bearer {active_rest_raw}"))
        .header("Content-Type", "application/json")
        .body(
            json!({
                "action": "add_member",
                "target_user_uid": "usr-alice-web",
                "target_role": "editor",
                "reason": "Onboard alice via REST"
            })
            .to_string(),
        )
        .send()
        .await
        .expect("rest add alice");
    assert_eq!(rest_ok.status().as_u16(), 201);
    let rest_ok_body = resp_json(rest_ok).await;
    let alice_req_uid = rest_ok_body["request"]["request_uid"]
        .as_str()
        .expect("alice req uid")
        .to_owned();
    assert_eq!(rest_ok_body["request"]["status"], "pending_confirmation");

    // REST GET member-changes lists the request
    let rest_list = client
        .get(format!(
            "{origin}/api/v1/ext/projects/{}/member-changes",
            proj_a.project_uid
        ))
        .header("Authorization", format!("Bearer {active_rest_raw}"))
        .send()
        .await
        .expect("rest list");
    assert_eq!(rest_list.status().as_u16(), 200);
    let rest_list_body = resp_json(rest_list).await;
    assert_eq!(
        rest_list_body["requests"].as_array().expect("reqs").len(),
        1
    );

    // MCP POST /mcp tools/call request_change for bob -> pending_confirmation
    let mcp_add = client
        .post(format!("{origin}/mcp"))
        .header("Authorization", format!("Bearer {mcp_raw}"))
        .header("Content-Type", "application/json")
        .body(
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "nookrel.projects.members.request_change",
                    "arguments": {
                        "project_uid": proj_a.project_uid,
                        "action": "add_member",
                        "target_user_uid": "usr-bob-web",
                        "target_role": "viewer",
                        "reason": "Onboard bob via MCP"
                    }
                }
            })
            .to_string(),
        )
        .send()
        .await
        .expect("mcp add bob");
    assert_eq!(mcp_add.status().as_u16(), 200);
    let mcp_add_body = resp_json(mcp_add).await;
    assert_eq!(mcp_add_body["result"]["isError"], false);
    assert_eq!(
        mcp_add_body["result"]["structuredContent"]["data"]["channel"],
        "mcp"
    );

    // Browser Agent web session attempting to self-approve -> MUST get 403 AGENT_SELF_APPROVAL_FORBIDDEN!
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
        .expect("agent web_user_id");
    let (agent_cookie, agent_csrf) = seed_session(
        &services,
        agent_web_user_id,
        "ses-agt-web-139",
        "nks_agent_web_139",
        "csrf-agent-web-139",
        now_ms,
    )
    .await;

    let self_app = client
        .post(format!(
            "{origin}/api/v1/projects/agent-member-changes/{alice_req_uid}/decide"
        ))
        .header("Cookie", &agent_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &agent_csrf)
        .header("Content-Type", "application/json")
        .body(json!({ "approve": true, "note": "agent trying self-approval" }).to_string())
        .send()
        .await
        .expect("agent self approve");
    assert_eq!(self_app.status().as_u16(), 403);
    let self_app_body = resp_json(self_app).await;
    assert_eq!(self_app_body["code"], "AGENT_SELF_APPROVAL_FORBIDDEN");

    // Human project_admin lists & approves alice's request -> 200 approved!
    let pa_changes = client
        .get(format!(
            "{origin}/api/v1/projects/{}/agent-member-changes",
            proj_a.project_uid
        ))
        .header("Cookie", &padmin_cookie)
        .send()
        .await
        .expect("pa changes");
    assert_eq!(pa_changes.status().as_u16(), 200);
    let pa_changes_body = resp_json(pa_changes).await;
    assert_eq!(
        pa_changes_body["requests"].as_array().expect("reqs").len(),
        2
    );

    let human_app = client
        .post(format!(
            "{origin}/api/v1/projects/agent-member-changes/{alice_req_uid}/decide"
        ))
        .header("Cookie", &padmin_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &padmin_csrf)
        .header("Content-Type", "application/json")
        .body(json!({ "approve": true, "note": "Human approved" }).to_string())
        .send()
        .await
        .expect("human approve");
    assert_eq!(human_app.status().as_u16(), 200);
    let human_app_body = resp_json(human_app).await;
    assert_eq!(human_app_body["status"], "approved");

    // Verify API overview now shows recent_calls (both rest and mcp) and last_used_at_ms!
    let ov_after = client
        .get(format!("{origin}/api/v1/api-management/overview"))
        .header("Cookie", &root_cookie)
        .send()
        .await
        .expect("ov after");
    assert_eq!(ov_after.status().as_u16(), 200);
    let ov_after_body = resp_json(ov_after).await;
    let recent_calls = ov_after_body["recent_calls"]
        .as_array()
        .expect("recent_calls");
    assert!(recent_calls.iter().any(|c| c["channel"] == "rest"));
    assert!(recent_calls.iter().any(|c| c["channel"] == "mcp"));

    // 8. Seed OAuth delegation, then emergency revoke via HTTP -> kills REST, MCP, Web session, OAuth!
    let reg = services
        .oauth
        .register_client(
            OAuthRegisterClientInput {
                client_id: None,
                client_name: "WebT139OAuth".to_owned(),
                registration_kind: Some("dynamic".to_owned()),
                redirect_uris: vec!["http://127.0.0.1:9998/cb".to_owned()],
                allowed_scopes: vec!["mcp:read".to_owned()],
                linked_agent_uid: Some(agent_uid.clone()),
            },
            Some(now_ms),
        )
        .await
        .expect("oauth reg");
    let verifier = "v_t139_web_verifier_123456789012345678901234567890";
    let challenge = sha256_b64url(verifier.as_bytes());
    let code = services
        .oauth
        .decide_authorization(
            &root_uid,
            "req-web-oauth-auth",
            OAuthAuthorizeDecisionInput {
                client_id: reg.client_id.clone(),
                redirect_uri: "http://127.0.0.1:9998/cb".to_owned(),
                response_type: "code".to_owned(),
                scope: Some("mcp:read".to_owned()),
                state: Some("st".to_owned()),
                code_challenge: challenge,
                code_challenge_method: "S256".to_owned(),
                resource: Some(format!("{origin}/mcp")),
                project_uids: Some(vec![proj_a.project_uid.clone()]),
                decision: "approve".to_owned(),
            },
            &origin,
            Some(now_ms),
        )
        .await
        .expect("oauth auth")
        .code
        .expect("code");
    let oauth_tok = services
        .oauth
        .exchange_authorization_code(
            "req-web-oauth-exch",
            OAuthCodeExchangeInput {
                client_id: reg.client_id.clone(),
                code,
                redirect_uri: "http://127.0.0.1:9998/cb".to_owned(),
                code_verifier: verifier.to_owned(),
                resource: Some(format!("{origin}/mcp")),
            },
            Some(now_ms),
        )
        .await
        .expect("oauth exch");

    let emg_resp = client
        .post(format!(
            "{origin}/api/v1/agents/{agent_uid}/emergency-revoke"
        ))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .send()
        .await
        .expect("emg revoke");
    assert_eq!(emg_resp.status().as_u16(), 200);

    // REST, MCP, OAuth MCP, and Agent web session ALL return 401!
    let dead_rest = client
        .get(format!("{origin}/api/v1/ext/meta"))
        .header("Authorization", format!("Bearer {active_rest_raw}"))
        .send()
        .await
        .expect("dead rest");
    assert_eq!(dead_rest.status().as_u16(), 401);

    let dead_mcp = client
        .post(format!("{origin}/mcp"))
        .header("Authorization", format!("Bearer {mcp_raw}"))
        .header("Content-Type", "application/json")
        .body(json!({ "jsonrpc": "2.0", "id": 9, "method": "ping", "params": {} }).to_string())
        .send()
        .await
        .expect("dead mcp");
    assert_eq!(dead_mcp.status().as_u16(), 401);

    let dead_oauth = client
        .post(format!("{origin}/mcp"))
        .header(
            "Authorization",
            format!("Bearer {}", oauth_tok.access_token),
        )
        .header("Content-Type", "application/json")
        .body(json!({ "jsonrpc": "2.0", "id": 10, "method": "ping", "params": {} }).to_string())
        .send()
        .await
        .expect("dead oauth");
    assert_eq!(dead_oauth.status().as_u16(), 401);

    let dead_web = client
        .get(format!("{origin}/api/v1/projects"))
        .header("Cookie", &agent_cookie)
        .send()
        .await
        .expect("dead web");
    assert_eq!(dead_web.status().as_u16(), 401);

    // 9. OpenAPI 3.1 parity check for the new REST ext member-changes routes
    let oa_resp = client
        .get(format!("{origin}/api/v1/openapi.json"))
        .send()
        .await
        .expect("openapi");
    assert_eq!(oa_resp.status().as_u16(), 200);
    let oa = resp_json(oa_resp).await;
    let mc_path = &oa["paths"]["/api/v1/ext/projects/{project_uid}/member-changes"];
    assert!(mc_path["get"].is_object());
    assert!(mc_path["post"].is_object());

    server_handle.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

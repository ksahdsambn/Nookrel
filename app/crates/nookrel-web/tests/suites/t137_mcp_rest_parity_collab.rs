//! T137: Dual-Channel REST (`/api/v1/ext/**`) vs Remote MCP (`/mcp`) Parity Integration Tests
//! across all 20 T130 + T131 collaboration operations (Projects, Search, Progress, Activity,
//! Normal Tasks, Comments, and Block-Scoped Documents).
//!
//! Runs against a SINGLE live TCP Axum port (`second_listen_port: false`) with real SQLite,
//! verifying identical-permission return scopes, persisted state & versions, untouched-block
//! preservation, stale `VERSION_CONFLICT`, unapproved zero-write `APPROVAL_REQUIRED`,
//! `AGENT_TASK_REQUIRES_DELIVERY_FLOW` on Agent-assigned tasks, unauthorized-project `404`,
//! dynamic hiding + direct-call denial + audit, bilingual `zh-CN`/`en` invariance,
//! `activity_entries` (`rest` vs `mcp`) attribution, and OAuth `user_delegated` live ceiling.

use nookrel_adapters::agent_identity::AgentIdentityService;
use nookrel_adapters::bootstrap::InitRequest;
use nookrel_adapters::credentials::TokenChannel;
use nookrel_adapters::db::DbPool;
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

async fn rest_call(
    client: &reqwest::Client,
    method: reqwest::Method,
    url: &str,
    token: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let mut req = client
        .request(method, url)
        .header("authorization", format!("Bearer {token}"))
        .header("x-nookrel-locale", "en");
    if let Some(b) = body {
        req = req
            .header("content-type", "application/json")
            .body(b.to_string());
    }
    let resp = req.send().await.expect("send rest");
    let status = resp.status().as_u16();
    let txt = resp.text().await.expect("read rest body");
    let val = serde_json::from_str(&txt).unwrap_or_else(|_| json!({ "raw": txt }));
    (status, val)
}

async fn mcp_rpc(
    client: &reqwest::Client,
    mcp_url: &str,
    token: &str,
    locale: &str,
    body: &Value,
) -> (u16, Value) {
    let resp = client
        .post(mcp_url)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream")
        .header("x-nookrel-locale", locale)
        .body(body.to_string())
        .send()
        .await
        .expect("send mcp");
    let status = resp.status().as_u16();
    let txt = resp.text().await.expect("read mcp body");
    let val = serde_json::from_str(&txt).unwrap_or_else(|_| json!({ "raw": txt }));
    (status, val)
}

async fn mcp_call_tool(
    client: &reqwest::Client,
    mcp_url: &str,
    token: &str,
    id: u64,
    name: &str,
    arguments: Value,
) -> (bool, Value) {
    let (st, resp) = mcp_rpc(
        client,
        mcp_url,
        token,
        "en",
        &json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": { "name": name, "arguments": arguments }
        }),
    )
    .await;
    assert_eq!(st, 200, "MCP HTTP status for {name}: {resp}");
    let is_err = resp["result"]["isError"].as_bool().unwrap_or(false);
    let sc = resp["result"]["structuredContent"].clone();
    (is_err, sc)
}

async fn seed_preauth(
    pool: &Arc<DbPool>,
    project_id: i64,
    project_uid: &str,
    agent_uid: &str,
    owner_uid: &str,
    preauth_uid: &str,
    now: i64,
) {
    let puid = project_uid.to_owned();
    let auid = agent_uid.to_owned();
    let ouid = owner_uid.to_owned();
    let pre = preauth_uid.to_owned();
    pool.write(move |conn| {
        conn.execute(
            "INSERT INTO ai_pre_authorizations (
                preauth_uid, project_id, project_uid, subject_uid, subject_kind,
                allowed_channels_json, allowed_actions_json, max_per_run, max_cumulative,
                window_secs, status, granted_by_uid, expires_at_ms, created_at_ms, updated_at_ms
             ) VALUES (
                ?1, ?2, ?3, ?4, 'agent',
                '[\"rest\",\"mcp\"]', '[\"tasks\",\"docs\"]', 50, 100,
                3600, 'active', ?5, ?6, ?7, ?7
             )",
            (&pre, project_id, &puid, &auid, &ouid, now + 3_600_000, now),
        )?;
        Ok(())
    })
    .await
    .expect("seed preauth");
}

#[tokio::test]
async fn t137_dual_channel_rest_vs_mcp_collab_parity_all_20_ops() {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();

    let mut dir: PathBuf = std::env::temp_dir();
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    dir.push(format!("nookrel-t137-parity-{suffix}"));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let _dir_guard = crate::test_support::TempDirGuard::from_existing(dir.clone());

    let pool = DbPool::open(&dir.join("nookrel.sqlite"), 1, 64).expect("open db pool");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind single-port listener");
    let addr: SocketAddr = listener.local_addr().expect("local addr");
    let origin = format!("http://{addr}");

    let services = Arc::new(
        AppServices::new(
            pool,
            &dir,
            Some("init-secret-t137"),
            false,
            Some(origin.clone()),
            None,
        )
        .await
        .expect("init services"),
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
            request_id: "req-init-137".to_owned(),
            init_token: "init-secret-t137".to_owned(),
            team_name: "T137 Parity Team".to_owned(),
            admin_username: "rootadmin137".to_owned(),
            admin_email: Some("root@t137.local".to_owned()),
            admin_password: "RootPassword!123".to_owned(),
            visitor_locale: Some("zh-CN".to_owned()),
        })
        .await
        .expect("bootstrap root");
    let owner_id = init.admin_user.id;
    let owner_uid = init.admin_user.user_uid;
    let now_ms = OffsetDateTime::now_utc().unix_timestamp() * 1000;

    let proj_auth = services
        .projects
        .create_blank_project(
            owner_id,
            &owner_uid,
            "req-p1-137",
            CreateProjectInput {
                name: "Parity Authorized Project".to_owned(),
                description: "Shared across REST and MCP".to_owned(),
                icon: "folder".to_owned(),
                color: "#2563eb".to_owned(),
                owner_user_id: Some(owner_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now_ms,
        )
        .await
        .expect("create proj_auth");

    let proj_priv = services
        .projects
        .create_blank_project(
            owner_id,
            &owner_uid,
            "req-p2-137",
            CreateProjectInput {
                name: "Parity Private Project".to_owned(),
                description: "Unshared private project".to_owned(),
                icon: "lock".to_owned(),
                color: "#dc2626".to_owned(),
                owner_user_id: Some(owner_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now_ms + 1,
        )
        .await
        .expect("create proj_priv");

    // Create bot_full (tasks + docs + can_create_project) and bot_limited (tasks only)
    let agents = AgentIdentityService::new(
        services.pool.clone(),
        services.hasher.clone(),
        services.sessions.clone(),
    );
    let bot_full = agents
        .create_agent(owner_id, "ParityFullBot", "REST+MCP full collab", now_ms)
        .await
        .expect("bot_full");
    agents
        .set_api_channels(bot_full.id, true, true, now_ms)
        .await
        .expect("enable rest+mcp on bot_full");
    services
        .external_ops
        .update_agent_ext_settings(&bot_full.agent_uid, Some(true), Some("en"))
        .await
        .expect("enable can_create_project on bot_full");

    let bot_limited = agents
        .create_agent(
            owner_id,
            "ParityTasksOnlyBot",
            "REST+MCP tasks only",
            now_ms,
        )
        .await
        .expect("bot_limited");
    agents
        .set_api_channels(bot_limited.id, true, true, now_ms)
        .await
        .expect("enable rest+mcp on bot_limited");

    let pid = proj_auth.id;
    let b1 = bot_full.agent_uid.clone();
    let b2 = bot_limited.agent_uid.clone();
    services
        .pool
        .write(move |conn| {
            conn.execute(
                "INSERT INTO project_memberships (
                    project_id, subject_uid, subject_kind, role,
                    allow_export, allow_delete_own, allow_shared_layout,
                    granted_actions, explicit_deny_actions
                 ) VALUES
                 (?1, ?2, 'agent', 'editor', 1, 0, 0, '[\"tasks\",\"docs\"]', '[]'),
                 (?1, ?3, 'agent', 'editor', 0, 0, 0, '[\"tasks\"]', '[]')",
                (pid, b1, b2),
            )?;
            Ok(())
        })
        .await
        .expect("grant project memberships");

    let tok_rest = services
        .credentials
        .issue_agent_token(bot_full.id, TokenChannel::Rest, None, 3_600_000, now_ms)
        .await
        .expect("tok_rest")
        .raw_token_once;
    let tok_mcp = services
        .credentials
        .issue_agent_token(bot_full.id, TokenChannel::Mcp, None, 3_600_000, now_ms)
        .await
        .expect("tok_mcp")
        .raw_token_once;
    let tok_lim_rest = services
        .credentials
        .issue_agent_token(bot_limited.id, TokenChannel::Rest, None, 3_600_000, now_ms)
        .await
        .expect("tok_lim_rest")
        .raw_token_once;
    let tok_lim_mcp = services
        .credentials
        .issue_agent_token(bot_limited.id, TokenChannel::Mcp, None, 3_600_000, now_ms)
        .await
        .expect("tok_lim_mcp")
        .raw_token_once;

    // Also mint a read-only OAuth 2.1 `user_delegated` token (`mcp:read tasks:read docs:read`)
    let mcp_url = format!("{origin}/mcp");
    let oauth_client = services
        .oauth
        .register_client(
            OAuthRegisterClientInput {
                client_id: None,
                client_name: "T137 OAuth Parity Client".to_owned(),
                registration_kind: Some("dynamic".to_owned()),
                redirect_uris: vec!["http://127.0.0.1:19997/cb".to_owned()],
                allowed_scopes: vec![
                    "mcp:read".to_owned(),
                    "tasks:read".to_owned(),
                    "docs:read".to_owned(),
                ],
                linked_agent_uid: Some(bot_full.agent_uid.clone()),
            },
            Some(now_ms),
        )
        .await
        .expect("register oauth client");
    let verifier = "t137_oauth_pkce_verifier_0123456789abcdef0123456789";
    let challenge = sha256_b64url(verifier.as_bytes());
    let dec = services
        .oauth
        .decide_authorization(
            &owner_uid,
            "req-oauth-dec-137",
            OAuthAuthorizeDecisionInput {
                client_id: oauth_client.client_id.clone(),
                redirect_uri: "http://127.0.0.1:19997/cb".to_owned(),
                response_type: "code".to_owned(),
                scope: Some("mcp:read tasks:read docs:read".to_owned()),
                state: Some("st-137".to_owned()),
                code_challenge: challenge,
                code_challenge_method: "S256".to_owned(),
                resource: Some(mcp_url.clone()),
                project_uids: Some(vec![proj_auth.project_uid.clone()]),
                decision: "approve".to_owned(),
            },
            &origin,
            Some(now_ms),
        )
        .await
        .expect("approve oauth");
    let tok_oauth = services
        .oauth
        .exchange_authorization_code(
            "req-oauth-ex-137",
            OAuthCodeExchangeInput {
                client_id: oauth_client.client_id,
                code: dec.code.expect("code"),
                redirect_uri: "http://127.0.0.1:19997/cb".to_owned(),
                code_verifier: verifier.to_owned(),
                resource: Some(mcp_url.clone()),
            },
            Some(now_ms),
        )
        .await
        .expect("exchange oauth")
        .access_token;

    let preauth_uid = "pre-t137-parity";

    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(10))
        .build()
        .expect("http client");
    let puid = &proj_auth.project_uid;
    let priv_puid = &proj_priv.project_uid;

    // -------------------------------------------------------------------------
    // 1. Dynamic Tool Discovery & Bilingual Invariance (all 20 T137 tools)
    // -------------------------------------------------------------------------
    let list_req = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} });
    let (st_zh, zh_body) = mcp_rpc(&client, &mcp_url, &tok_mcp, "zh-CN", &list_req).await;
    let (st_en, en_body) = mcp_rpc(&client, &mcp_url, &tok_mcp, "en", &list_req).await;
    assert_eq!(st_zh, 200);
    assert_eq!(st_en, 200);
    let tools_zh = zh_body["result"]["tools"].as_array().unwrap();
    let tools_en = en_body["result"]["tools"].as_array().unwrap();
    let names_zh: Vec<&str> = tools_zh
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    let names_en: Vec<&str> = tools_en
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(names_zh, names_en);

    let all_20_tools = [
        "nookrel.projects.list",
        "nookrel.projects.get",
        "nookrel.projects.request_create",
        "nookrel.projects.progress",
        "nookrel.projects.activity",
        "nookrel.search.query",
        "nookrel.tasks.list",
        "nookrel.tasks.get",
        "nookrel.tasks.create",
        "nookrel.tasks.update",
        "nookrel.tasks.complete",
        "nookrel.tasks.comments.list",
        "nookrel.tasks.comments.create",
        "nookrel.docs.list",
        "nookrel.docs.get",
        "nookrel.docs.read_blocks",
        "nookrel.docs.create",
        "nookrel.docs.local_edit",
        "nookrel.docs.diff_preview",
        "nookrel.docs.versions",
    ];
    for tname in all_20_tools {
        assert!(
            names_en.contains(&tname),
            "missing tool {tname} in {names_en:?}"
        );
        let tz = tools_zh.iter().find(|t| t["name"] == tname).unwrap();
        let te = tools_en.iter().find(|t| t["name"] == tname).unwrap();
        assert_ne!(
            tz["description"], te["description"],
            "unlocalized description for {tname}"
        );
        assert_eq!(
            tz["inputSchema"], te["inputSchema"],
            "schema changed across locales for {tname}"
        );
    }

    // Limited bot (tasks only, !can_create_project) MUST NOT discover docs.* or projects.request_create
    let (st_lim, lim_body) = mcp_rpc(&client, &mcp_url, &tok_lim_mcp, "en", &list_req).await;
    assert_eq!(st_lim, 200);
    let lim_names: Vec<&str> = lim_body["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(lim_names.contains(&"nookrel.tasks.list"));
    assert!(!lim_names.contains(&"nookrel.docs.list"));
    assert!(!lim_names.contains(&"nookrel.projects.request_create"));

    // Direct call parity for unauthorized category & project creation forbidden
    let (lim_rest_docs_st, lim_rest_docs_b) = rest_call(
        &client,
        reqwest::Method::GET,
        &format!("{origin}/api/v1/ext/projects/{puid}/docs"),
        &tok_lim_rest,
        None,
    )
    .await;
    assert_eq!(lim_rest_docs_st, 403);
    assert_eq!(lim_rest_docs_b["code"], "FORBIDDEN");

    let (lim_mcp_docs_err, lim_mcp_docs_sc) = mcp_call_tool(
        &client,
        &mcp_url,
        &tok_lim_mcp,
        2,
        "nookrel.docs.list",
        json!({ "project_uid": puid }),
    )
    .await;
    assert!(lim_mcp_docs_err);
    assert_eq!(lim_mcp_docs_sc["code"], "FORBIDDEN");

    let (lim_rest_cr_st, lim_rest_cr_b) = rest_call(
        &client,
        reqwest::Method::POST,
        &format!("{origin}/api/v1/ext/projects/creation-requests"),
        &tok_lim_rest,
        Some(&json!({ "name": "Denied Proj", "owner_user_uid": owner_uid })),
    )
    .await;
    assert_eq!(lim_rest_cr_st, 403);
    assert_eq!(lim_rest_cr_b["code"], "PROJECT_CREATE_FORBIDDEN");

    let (lim_mcp_cr_err, lim_mcp_cr_sc) = mcp_call_tool(
        &client,
        &mcp_url,
        &tok_lim_mcp,
        3,
        "nookrel.projects.request_create",
        json!({ "name": "Denied Proj", "owner_user_uid": owner_uid }),
    )
    .await;
    assert!(lim_mcp_cr_err);
    assert!(
        lim_mcp_cr_sc["code"] == "FORBIDDEN" || lim_mcp_cr_sc["code"] == "PROJECT_CREATE_FORBIDDEN"
    );

    // -------------------------------------------------------------------------
    // 2. Projects, Request-Create, Progress, Activity, Search Parity
    // -------------------------------------------------------------------------
    let (r_pl_st, r_pl) = rest_call(
        &client,
        reqwest::Method::GET,
        &format!("{origin}/api/v1/ext/projects"),
        &tok_rest,
        None,
    )
    .await;
    assert_eq!(r_pl_st, 200);
    let (m_pl_err, m_pl) = mcp_call_tool(
        &client,
        &mcp_url,
        &tok_mcp,
        10,
        "nookrel.projects.list",
        json!({}),
    )
    .await;
    assert!(!m_pl_err);
    assert_eq!(m_pl["channel"], "mcp");
    assert_eq!(r_pl["items"].as_array().unwrap().len(), 1);
    assert_eq!(m_pl["data"]["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        r_pl["items"][0]["project_uid"],
        m_pl["data"]["items"][0]["project_uid"]
    );
    assert_eq!(r_pl["items"][0]["project_uid"], *puid);

    // projects.get on authorized project + 404 parity on private project
    let (r_pg_st, r_pg) = rest_call(
        &client,
        reqwest::Method::GET,
        &format!("{origin}/api/v1/ext/projects/{puid}"),
        &tok_rest,
        None,
    )
    .await;
    assert_eq!(r_pg_st, 200);
    let (m_pg_err, m_pg) = mcp_call_tool(
        &client,
        &mcp_url,
        &tok_mcp,
        11,
        "nookrel.projects.get",
        json!({ "project_uid": puid }),
    )
    .await;
    assert!(!m_pg_err);
    assert_eq!(r_pg["project"]["name"], m_pg["data"]["name"]);

    let (r_priv_st, r_priv) = rest_call(
        &client,
        reqwest::Method::GET,
        &format!("{origin}/api/v1/ext/projects/{priv_puid}"),
        &tok_rest,
        None,
    )
    .await;
    assert_eq!(r_priv_st, 404);
    let (m_priv_err, m_priv) = mcp_call_tool(
        &client,
        &mcp_url,
        &tok_mcp,
        12,
        "nookrel.projects.get",
        json!({ "project_uid": priv_puid }),
    )
    .await;
    assert!(m_priv_err);
    assert_eq!(r_priv["code"], "NOT_FOUND");
    assert_eq!(m_priv["code"], "NOT_FOUND");

    // projects.request_create parity (both produce pending_human_confirmation)
    let (r_cr_st, r_cr) = rest_call(
        &client,
        reqwest::Method::POST,
        &format!("{origin}/api/v1/ext/projects/creation-requests"),
        &tok_rest,
        Some(&json!({
            "name": "REST Requested Proj",
            "owner_user_uid": owner_uid,
            "idempotency_key": "idem-rest-cr-137",
        })),
    )
    .await;
    assert_eq!(r_cr_st, 201, "r_cr={r_cr}");
    assert_eq!(r_cr["request"]["status"], "pending_human_confirmation");

    let (m_cr_err, m_cr) = mcp_call_tool(
        &client,
        &mcp_url,
        &tok_mcp,
        13,
        "nookrel.projects.request_create",
        json!({
            "name": "MCP Requested Proj",
            "owner_user_uid": owner_uid,
            "idempotency_key": "idem-mcp-cr-137",
        }),
    )
    .await;
    assert!(!m_cr_err, "m_cr={m_cr}");
    assert_eq!(m_cr["data"]["status"], "pending_human_confirmation");

    // -------------------------------------------------------------------------
    // 3. Normal Tasks & Comments Parity (Unapproved, Create, Update, Conflict,
    //    Complete, Agent-Assigned Delivery Guard, Comments)
    // -------------------------------------------------------------------------
    // Unapproved write -> 403 APPROVAL_REQUIRED zero-write parity
    let (r_unapp_st, r_unapp) = rest_call(
        &client,
        reqwest::Method::POST,
        &format!("{origin}/api/v1/ext/projects/{puid}/tasks"),
        &tok_rest,
        Some(&json!({ "title": "Unapproved REST Task" })),
    )
    .await;
    assert_eq!(r_unapp_st, 403);
    assert_eq!(r_unapp["code"], "APPROVAL_REQUIRED");

    let (m_unapp_err, m_unapp) = mcp_call_tool(
        &client,
        &mcp_url,
        &tok_mcp,
        20,
        "nookrel.tasks.create",
        json!({ "project_uid": puid, "title": "Unapproved MCP Task" }),
    )
    .await;
    assert!(m_unapp_err);
    assert_eq!(m_unapp["code"], "APPROVAL_REQUIRED");

    // Seed active pre-authorization AFTER unapproved zero-write verification
    seed_preauth(
        &services.pool,
        proj_auth.id,
        &proj_auth.project_uid,
        &bot_full.agent_uid,
        &owner_uid,
        preauth_uid,
        now_ms,
    )
    .await;

    // Approved task creation on BOTH channels
    let (r_tc_st, r_tc) = rest_call(
        &client,
        reqwest::Method::POST,
        &format!("{origin}/api/v1/ext/projects/{puid}/tasks"),
        &tok_rest,
        Some(&json!({
            "title": "ParityKeyword REST Task",
            "description": "Created via REST",
            "preauth_uid": preauth_uid,
        })),
    )
    .await;
    assert_eq!(r_tc_st, 201, "r_tc={r_tc}");
    let t_rest_uid = r_tc["task"]["task_uid"].as_str().unwrap().to_owned();

    let (m_tc_err, m_tc) = mcp_call_tool(
        &client,
        &mcp_url,
        &tok_mcp,
        21,
        "nookrel.tasks.create",
        json!({
            "project_uid": puid,
            "title": "ParityKeyword MCP Task",
            "description": "Created via MCP",
            "preauth_uid": preauth_uid,
        }),
    )
    .await;
    assert!(!m_tc_err, "m_tc={m_tc}");
    let t_mcp_uid = m_tc["data"]["task_uid"].as_str().unwrap().to_owned();

    // Cross-channel list & get parity
    let (r_tl_st, r_tl) = rest_call(
        &client,
        reqwest::Method::GET,
        &format!("{origin}/api/v1/ext/projects/{puid}/tasks"),
        &tok_rest,
        None,
    )
    .await;
    assert_eq!(r_tl_st, 200);
    let (m_tl_err, m_tl) = mcp_call_tool(
        &client,
        &mcp_url,
        &tok_mcp,
        22,
        "nookrel.tasks.list",
        json!({ "project_uid": puid }),
    )
    .await;
    assert!(!m_tl_err);
    assert_eq!(r_tl["items"].as_array().unwrap().len(), 2);
    assert_eq!(m_tl["data"]["items"].as_array().unwrap().len(), 2);

    let (r_tg_st, r_tg) = rest_call(
        &client,
        reqwest::Method::GET,
        &format!("{origin}/api/v1/ext/projects/{puid}/tasks/{t_mcp_uid}"),
        &tok_rest,
        None,
    )
    .await;
    assert_eq!(r_tg_st, 200);
    let (m_tg_err, m_tg) = mcp_call_tool(
        &client,
        &mcp_url,
        &tok_mcp,
        23,
        "nookrel.tasks.get",
        json!({ "project_uid": puid, "task_uid": t_mcp_uid }),
    )
    .await;
    assert!(!m_tg_err);
    assert_eq!(r_tg["task"]["title"], m_tg["data"]["title"]);

    // Cross-channel update + stale VERSION_CONFLICT parity
    let (m_tu_err, m_tu) = mcp_call_tool(
        &client,
        &mcp_url,
        &tok_mcp,
        24,
        "nookrel.tasks.update",
        json!({
            "project_uid": puid,
            "task_uid": t_rest_uid,
            "expected_version": 1,
            "title": "ParityKeyword REST Task Updated via MCP",
            "preauth_uid": preauth_uid,
        }),
    )
    .await;
    assert!(!m_tu_err, "m_tu={m_tu}");
    assert_eq!(m_tu["data"]["version"], 2);

    let (r_stale_st, r_stale) = rest_call(
        &client,
        reqwest::Method::PATCH,
        &format!("{origin}/api/v1/ext/projects/{puid}/tasks/{t_rest_uid}"),
        &tok_rest,
        Some(&json!({
            "expected_version": 1,
            "title": "Stale REST Update",
            "preauth_uid": preauth_uid,
        })),
    )
    .await;
    assert_eq!(r_stale_st, 409);
    assert_eq!(r_stale["code"], "VERSION_CONFLICT");

    let (m_stale_err, m_stale) = mcp_call_tool(
        &client,
        &mcp_url,
        &tok_mcp,
        25,
        "nookrel.tasks.update",
        json!({
            "project_uid": puid,
            "task_uid": t_rest_uid,
            "expected_version": 1,
            "title": "Stale MCP Update",
            "preauth_uid": preauth_uid,
        }),
    )
    .await;
    assert!(m_stale_err);
    assert_eq!(m_stale["code"], "VERSION_CONFLICT");
    assert_eq!(m_stale["current_version"], 2);

    // Normal complete parity on human/unassigned tasks
    let (r_comp_st, r_comp) = rest_call(
        &client,
        reqwest::Method::POST,
        &format!("{origin}/api/v1/ext/projects/{puid}/tasks/{t_rest_uid}/complete"),
        &tok_rest,
        Some(&json!({ "expected_version": 2, "preauth_uid": preauth_uid })),
    )
    .await;
    assert_eq!(r_comp_st, 200, "r_comp={r_comp}");
    assert_eq!(r_comp["task"]["status"], "done");

    let (m_comp_err, m_comp) = mcp_call_tool(
        &client,
        &mcp_url,
        &tok_mcp,
        26,
        "nookrel.tasks.complete",
        json!({
            "project_uid": puid,
            "task_uid": t_mcp_uid,
            "expected_version": 1,
            "preauth_uid": preauth_uid,
        }),
    )
    .await;
    assert!(!m_comp_err, "m_comp={m_comp}");
    assert_eq!(m_comp["data"]["status"], "done");

    // Agent-assigned task MUST fail AGENT_TASK_REQUIRES_DELIVERY_FLOW on BOTH REST & MCP!
    let (m_ag_task_err, m_ag_task) = mcp_call_tool(
        &client,
        &mcp_url,
        &tok_mcp,
        27,
        "nookrel.tasks.create",
        json!({
            "project_uid": puid,
            "title": "Agent Assigned Task (T140-T142 delivery boundary)",
            "assignee_uid": bot_full.agent_uid,
            "preauth_uid": preauth_uid,
        }),
    )
    .await;
    assert!(!m_ag_task_err, "m_ag_task={m_ag_task}");
    let ag_task_uid = m_ag_task["data"]["task_uid"].as_str().unwrap().to_owned();

    let (r_ag_comp_st, r_ag_comp) = rest_call(
        &client,
        reqwest::Method::POST,
        &format!("{origin}/api/v1/ext/projects/{puid}/tasks/{ag_task_uid}/complete"),
        &tok_rest,
        Some(&json!({ "expected_version": 1, "preauth_uid": preauth_uid })),
    )
    .await;
    assert_eq!(r_ag_comp_st, 409);
    assert_eq!(r_ag_comp["code"], "AGENT_TASK_REQUIRES_DELIVERY_FLOW");

    let (m_ag_comp_err, m_ag_comp) = mcp_call_tool(
        &client,
        &mcp_url,
        &tok_mcp,
        28,
        "nookrel.tasks.complete",
        json!({
            "project_uid": puid,
            "task_uid": ag_task_uid,
            "expected_version": 1,
            "preauth_uid": preauth_uid,
        }),
    )
    .await;
    assert!(m_ag_comp_err);
    assert_eq!(m_ag_comp["code"], "AGENT_TASK_REQUIRES_DELIVERY_FLOW");

    // Comments create & list parity
    let (r_cc_st, _) = rest_call(
        &client,
        reqwest::Method::POST,
        &format!("{origin}/api/v1/ext/projects/{puid}/tasks/{t_rest_uid}/comments"),
        &tok_rest,
        Some(&json!({ "body": "REST parity comment", "preauth_uid": preauth_uid })),
    )
    .await;
    assert_eq!(r_cc_st, 201);

    let (m_cc_err, _) = mcp_call_tool(
        &client,
        &mcp_url,
        &tok_mcp,
        29,
        "nookrel.tasks.comments.create",
        json!({
            "project_uid": puid,
            "task_uid": t_rest_uid,
            "body": "MCP parity comment",
            "preauth_uid": preauth_uid,
        }),
    )
    .await;
    assert!(!m_cc_err);

    let (r_cl_st, r_cl) = rest_call(
        &client,
        reqwest::Method::GET,
        &format!("{origin}/api/v1/ext/projects/{puid}/tasks/{t_rest_uid}/comments"),
        &tok_rest,
        None,
    )
    .await;
    assert_eq!(r_cl_st, 200);
    let (m_cl_err, m_cl) = mcp_call_tool(
        &client,
        &mcp_url,
        &tok_mcp,
        30,
        "nookrel.tasks.comments.list",
        json!({ "project_uid": puid, "task_uid": t_rest_uid }),
    )
    .await;
    assert!(!m_cl_err);
    assert_eq!(r_cl["items"].as_array().unwrap().len(), 2);
    assert_eq!(m_cl["data"]["items"].as_array().unwrap().len(), 2);

    // -------------------------------------------------------------------------
    // 4. Block-Scoped Documents Parity (Create, List, Get, Read Blocks,
    //    Zero-Write Diff Preview, Local Edit Preserving Untouched Block,
    //    Stale Conflict & Versions)
    // -------------------------------------------------------------------------
    let (m_dc_err, m_dc) = mcp_call_tool(
        &client,
        &mcp_url,
        &tok_mcp,
        40,
        "nookrel.docs.create",
        json!({
            "project_uid": puid,
            "title": "ParityKeyword Block Doc",
            "blocks": [
                {
                    "block_uid": "blk-1",
                    "block_type": "paragraph",
                    "content": [{ "type": "text", "text": "Original block 1" }]
                },
                {
                    "block_uid": "blk-2",
                    "block_type": "paragraph",
                    "content": [{ "type": "text", "text": "Untouched block 2" }]
                }
            ],
            "preauth_uid": preauth_uid,
        }),
    )
    .await;
    assert!(!m_dc_err, "m_dc={m_dc}");
    let doc_uid = m_dc["data"]["doc_uid"].as_str().unwrap().to_owned();

    // docs.list, docs.get, docs.read_blocks parity
    let (r_dl_st, r_dl) = rest_call(
        &client,
        reqwest::Method::GET,
        &format!("{origin}/api/v1/ext/projects/{puid}/docs"),
        &tok_rest,
        None,
    )
    .await;
    assert_eq!(r_dl_st, 200);
    let (m_dl_err, m_dl) = mcp_call_tool(
        &client,
        &mcp_url,
        &tok_mcp,
        41,
        "nookrel.docs.list",
        json!({ "project_uid": puid }),
    )
    .await;
    assert!(!m_dl_err);
    assert_eq!(
        r_dl["items"].as_array().unwrap().len(),
        m_dl["data"]["items"].as_array().unwrap().len()
    );

    let (r_dg_st, r_dg) = rest_call(
        &client,
        reqwest::Method::GET,
        &format!("{origin}/api/v1/ext/projects/{puid}/docs/{doc_uid}"),
        &tok_rest,
        None,
    )
    .await;
    assert_eq!(r_dg_st, 200);
    let (m_dg_err, m_dg) = mcp_call_tool(
        &client,
        &mcp_url,
        &tok_mcp,
        42,
        "nookrel.docs.get",
        json!({ "project_uid": puid, "doc_uid": doc_uid }),
    )
    .await;
    assert!(!m_dg_err);
    assert_eq!(r_dg["doc"]["title"], m_dg["data"]["title"]);

    let (r_db_st, r_db) = rest_call(
        &client,
        reqwest::Method::GET,
        &format!("{origin}/api/v1/ext/projects/{puid}/docs/{doc_uid}/blocks"),
        &tok_rest,
        None,
    )
    .await;
    assert_eq!(r_db_st, 200);
    let (m_db_err, m_db) = mcp_call_tool(
        &client,
        &mcp_url,
        &tok_mcp,
        43,
        "nookrel.docs.read_blocks",
        json!({ "project_uid": puid, "doc_uid": doc_uid }),
    )
    .await;
    assert!(!m_db_err);
    assert_eq!(r_db["blocks"], m_db["data"]["blocks"]);

    // Zero-write diff_preview parity
    let diff_ops = json!([{
        "op": "update",
        "block_uid": "blk-1",
        "content": [{ "type": "text", "text": "Edited block 1" }]
    }]);
    let (r_dp_st, r_dp) = rest_call(
        &client,
        reqwest::Method::POST,
        &format!("{origin}/api/v1/ext/projects/{puid}/docs/{doc_uid}/diff-preview"),
        &tok_rest,
        Some(&json!({ "expected_version": 1, "ops": diff_ops })),
    )
    .await;
    assert_eq!(r_dp_st, 200, "r_dp={r_dp}");
    let (m_dp_err, m_dp) = mcp_call_tool(
        &client,
        &mcp_url,
        &tok_mcp,
        44,
        "nookrel.docs.diff_preview",
        json!({ "project_uid": puid, "doc_uid": doc_uid, "expected_version": 1, "ops": diff_ops }),
    )
    .await;
    assert!(!m_dp_err, "m_dp={m_dp}");
    assert_eq!(r_dp["diff"]["base_version"], 1);
    assert_eq!(m_dp["data"]["base_version"], 1);
    assert_eq!(
        r_dp["diff"]["untouched_block_uids"],
        m_dp["data"]["untouched_block_uids"]
    );

    // local_edit via MCP mutates ONLY blk-1 and preserves blk-2 verbatim!
    let (m_le_err, m_le) = mcp_call_tool(
        &client,
        &mcp_url,
        &tok_mcp,
        45,
        "nookrel.docs.local_edit",
        json!({
            "project_uid": puid,
            "doc_uid": doc_uid,
            "expected_version": 1,
            "ops": diff_ops,
            "preauth_uid": preauth_uid,
        }),
    )
    .await;
    assert!(!m_le_err, "m_le={m_le}");
    assert_eq!(m_le["data"]["current_version"], 2);

    let (r_db2_st, r_db2) = rest_call(
        &client,
        reqwest::Method::GET,
        &format!("{origin}/api/v1/ext/projects/{puid}/docs/{doc_uid}/blocks"),
        &tok_rest,
        None,
    )
    .await;
    assert_eq!(r_db2_st, 200);
    let blocks_after = r_db2["blocks"].as_array().unwrap();
    assert_eq!(blocks_after[0]["plain_text"], "Edited block 1");
    assert_eq!(blocks_after[1]["plain_text"], "Untouched block 2");

    // Stale expected_version: 1 fails VERSION_CONFLICT on BOTH REST & MCP
    let (r_doc_stale_st, r_doc_stale) = rest_call(
        &client,
        reqwest::Method::POST,
        &format!("{origin}/api/v1/ext/projects/{puid}/docs/{doc_uid}/local-edit"),
        &tok_rest,
        Some(&json!({ "expected_version": 1, "ops": diff_ops, "preauth_uid": preauth_uid })),
    )
    .await;
    assert_eq!(r_doc_stale_st, 409);
    assert_eq!(r_doc_stale["code"], "VERSION_CONFLICT");

    let (m_doc_stale_err, m_doc_stale) = mcp_call_tool(
        &client,
        &mcp_url,
        &tok_mcp,
        46,
        "nookrel.docs.local_edit",
        json!({
            "project_uid": puid,
            "doc_uid": doc_uid,
            "expected_version": 1,
            "ops": diff_ops,
            "preauth_uid": preauth_uid,
        }),
    )
    .await;
    assert!(m_doc_stale_err);
    assert_eq!(m_doc_stale["code"], "VERSION_CONFLICT");
    assert_eq!(m_doc_stale["current_version"], 2);

    // docs.versions parity
    let (r_dv_st, r_dv) = rest_call(
        &client,
        reqwest::Method::GET,
        &format!("{origin}/api/v1/ext/projects/{puid}/docs/{doc_uid}/versions"),
        &tok_rest,
        None,
    )
    .await;
    assert_eq!(r_dv_st, 200);
    let (m_dv_err, m_dv) = mcp_call_tool(
        &client,
        &mcp_url,
        &tok_mcp,
        47,
        "nookrel.docs.versions",
        json!({ "project_uid": puid, "doc_uid": doc_uid }),
    )
    .await;
    assert!(!m_dv_err);
    assert_eq!(
        r_dv["versions"].as_array().unwrap().len(),
        m_dv["data"]["versions"].as_array().unwrap().len()
    );

    // -------------------------------------------------------------------------
    // 5. Progress, Activity & Search Parity + OAuth user_delegated Ceiling
    // -------------------------------------------------------------------------
    let (r_prog_st, r_prog) = rest_call(
        &client,
        reqwest::Method::GET,
        &format!("{origin}/api/v1/ext/projects/{puid}/progress?as_of_ms={now_ms}"),
        &tok_rest,
        None,
    )
    .await;
    assert_eq!(r_prog_st, 200);
    let (m_prog_err, m_prog) = mcp_call_tool(
        &client,
        &mcp_url,
        &tok_mcp,
        50,
        "nookrel.projects.progress",
        json!({ "project_uid": puid, "as_of_ms": now_ms }),
    )
    .await;
    assert!(!m_prog_err, "m_prog={m_prog}");
    assert_eq!(r_prog["progress"], m_prog["data"]);

    let (r_act_st, r_act) = rest_call(
        &client,
        reqwest::Method::GET,
        &format!("{origin}/api/v1/ext/projects/{puid}/activity"),
        &tok_rest,
        None,
    )
    .await;
    assert_eq!(r_act_st, 200);
    let (m_act_err, m_act) = mcp_call_tool(
        &client,
        &mcp_url,
        &tok_mcp,
        51,
        "nookrel.projects.activity",
        json!({ "project_uid": puid }),
    )
    .await;
    assert!(!m_act_err);
    assert_eq!(
        r_act["items"].as_array().unwrap().len(),
        m_act["data"]["items"].as_array().unwrap().len()
    );

    // Verify distinct `rest` and `mcp` channel attributions exist in activity_entries
    let channels_seen: (i64, i64) = services
        .pool
        .read(|conn| {
            let rest_c: i64 = conn.query_row(
                "SELECT COUNT(*) FROM activity_entries WHERE channel = 'rest'",
                (),
                |r| r.get(0),
            )?;
            let mcp_c: i64 = conn.query_row(
                "SELECT COUNT(*) FROM activity_entries WHERE channel = 'mcp'",
                (),
                |r| r.get(0),
            )?;
            Ok((rest_c, mcp_c))
        })
        .await
        .expect("check activity channels");
    assert!(
        channels_seen.0 >= 1 && channels_seen.1 >= 1,
        "expected both rest & mcp activity entries: {channels_seen:?}"
    );

    let (r_srch_st, r_srch) = rest_call(
        &client,
        reqwest::Method::GET,
        &format!("{origin}/api/v1/ext/search?q=ParityKeyword"),
        &tok_rest,
        None,
    )
    .await;
    assert_eq!(r_srch_st, 200);
    let (m_srch_err, m_srch) = mcp_call_tool(
        &client,
        &mcp_url,
        &tok_mcp,
        52,
        "nookrel.search.query",
        json!({ "q": "ParityKeyword" }),
    )
    .await;
    assert!(!m_srch_err);
    assert_eq!(
        r_srch["items"].as_array().unwrap().len(),
        m_srch["data"]["items"].as_array().unwrap().len()
    );

    // OAuth read-only `user_delegated` token sees read tools & hides/denies write tools!
    let (st_oa_list, oa_list_body) = mcp_rpc(&client, &mcp_url, &tok_oauth, "en", &list_req).await;
    assert_eq!(st_oa_list, 200);
    let oa_names: Vec<&str> = oa_list_body["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(oa_names.contains(&"nookrel.tasks.list"));
    assert!(oa_names.contains(&"nookrel.docs.list"));
    assert!(!oa_names.contains(&"nookrel.tasks.create"));

    let (oa_read_err, oa_read_sc) = mcp_call_tool(
        &client,
        &mcp_url,
        &tok_oauth,
        60,
        "nookrel.tasks.list",
        json!({ "project_uid": puid }),
    )
    .await;
    assert!(!oa_read_err);
    assert_eq!(oa_read_sc["identity_mode"], "user_delegated");
    assert_eq!(oa_read_sc["data"]["items"].as_array().unwrap().len(), 3);

    let (oa_write_err, oa_write_sc) = mcp_call_tool(
        &client,
        &mcp_url,
        &tok_oauth,
        61,
        "nookrel.tasks.create",
        json!({ "project_uid": puid, "title": "Should Be Denied", "preauth_uid": preauth_uid }),
    )
    .await;
    assert!(oa_write_err);
    assert_eq!(oa_write_sc["code"], "FORBIDDEN");

    server_handle.abort();
}

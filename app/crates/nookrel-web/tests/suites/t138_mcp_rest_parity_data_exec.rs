//! T138: Dual-Channel REST (`/api/v1/ext/**`) vs Remote MCP (`/mcp`) Parity Integration Tests
//! across all 45 remaining PRD §11.2 operations:
//! 1. Structured Tables (15 tools): schema, fields, relations, views, formulas (incl. cycle
//!    rejection), batch mutations, query/aggregate, `FieldAccessChannel::Agent` sensitive-column
//!    redaction parity, approval-gated autofill, and sanitized CSV export.
//! 2. Headless Workbooks (14 tools): full T133 checklist with zero web sessions, recalc, verify,
//!    versions, and editable `calamine_verified` XLSX export with SHA-256 parity against REST.
//! 3. Files (7 tools): v1 + v2 chunked upload, list/versions/parse-status parity, byte-exact
//!    REST vs MCP download parity, and immediate denial upon MCP & OAuth token revocation.
//! 4. Execution & Recovery (9 tools): zero-write change plans, read-only approvals, paginated
//!    runs + expiring `ext_result_refs`, idempotent cancel & failed-only retry, unified resource
//!    versions, and human-approval-gated `request_restore` (`direct_mutation_performed == false`).

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use nookrel_adapters::agent_identity::AgentIdentityService;
use nookrel_adapters::ai_autofill::ConfigureAutofillInput;
use nookrel_adapters::bootstrap::InitRequest;
use nookrel_adapters::credentials::TokenChannel;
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

async fn rest_json(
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

async fn mcp_call(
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
                '[\"rest\",\"mcp\"]', '[\"*\"]', 200, 500,
                3600, 'active', ?5, ?6, ?7, ?7
             )",
            (&pre, project_id, &puid, &auid, &ouid, now + 3_600_000, now),
        )?;
        Ok(())
    })
    .await
    .expect("seed preauth");
}

async fn seed_approval(
    pool: &Arc<DbPool>,
    project_id: i64,
    project_uid: &str,
    plan_uid: &str,
    approval_uid: &str,
    owner_uid: &str,
    now: i64,
) {
    let puid = project_uid.to_owned();
    let pl = plan_uid.to_owned();
    let ap = approval_uid.to_owned();
    let ou = owner_uid.to_owned();
    pool.write(move |conn| {
        conn.execute(
            "INSERT OR IGNORE INTO ai_change_plans (
                plan_uid, project_id, project_uid, channel, initiator_uid, executor_uid,
                title, scope_json, status, plan_hash, expires_at_ms, created_at_ms, updated_at_ms
             ) VALUES (?1, ?2, ?3, 'mcp', ?4, ?4, 'T138 Autofill Plan', '{}', 'approved', 'hash-138', ?5, ?6, ?6)",
            (&pl, project_id, &puid, &ou, now + 3_600_000, now),
        )?;
        conn.execute(
            "INSERT INTO ai_approvals (
                approval_uid, plan_uid, project_id, project_uid, channel,
                initiator_uid, initiator_kind, executor_uid, executor_kind,
                bound_plan_hash, status, decided_by_uid, decided_by_kind,
                expires_at_ms, created_at_ms, updated_at_ms, decided_at_ms
             ) VALUES (
                ?1, ?2, ?3, ?4, 'mcp',
                ?5, 'human', ?5, 'human',
                'hash-138', 'approved', ?5, 'human',
                ?6, ?7, ?7, ?7
             )",
            (&ap, &pl, project_id, &puid, &ou, now + 3_600_000, now),
        )?;
        Ok(())
    })
    .await
    .expect("seed approval");
}

#[tokio::test]
async fn t138_dual_channel_rest_vs_mcp_tables_workbooks_files_and_exec_parity() {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();

    let mut dir: PathBuf = std::env::temp_dir();
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    dir.push(format!("nookrel-t138-parity-{suffix}"));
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
            Some("init-secret-t138"),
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
            request_id: "req-init-138".to_owned(),
            init_token: "init-secret-t138".to_owned(),
            team_name: "T138 Parity Team".to_owned(),
            admin_username: "rootadmin138".to_owned(),
            admin_email: Some("root@t138.local".to_owned()),
            admin_password: "RootPassword!123".to_owned(),
            visitor_locale: Some("zh-CN".to_owned()),
        })
        .await
        .expect("bootstrap root");
    let owner_id = init.admin_user.id;
    let owner_uid = init.admin_user.user_uid;
    let now_ms = OffsetDateTime::now_utc().unix_timestamp() * 1000;

    let proj = services
        .projects
        .create_blank_project(
            owner_id,
            &owner_uid,
            "req-p1-138",
            CreateProjectInput {
                name: "T138 Data & Exec Parity Project".to_owned(),
                description: "Tables, Workbooks, Files & Execution parity".to_owned(),
                icon: "database".to_owned(),
                color: "#0284c7".to_owned(),
                owner_user_id: Some(owner_id),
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

    let agents = AgentIdentityService::new(
        services.pool.clone(),
        services.hasher.clone(),
        services.sessions.clone(),
    );
    let bot_full = agents
        .create_agent(owner_id, "T138HttpFullBot", "Full REST+MCP", now_ms)
        .await
        .expect("bot_full");
    agents
        .set_api_channels(bot_full.id, true, true, now_ms)
        .await
        .expect("enable rest+mcp");

    let bot_wb_only = agents
        .create_agent(owner_id, "T138HttpWbOnlyBot", "Workbooks only", now_ms)
        .await
        .expect("bot_wb_only");
    agents
        .set_api_channels(bot_wb_only.id, true, true, now_ms)
        .await
        .expect("enable rest+mcp wb");

    let pid = proj.id;
    let full_uid = bot_full.agent_uid.clone();
    let wb_uid_bot = bot_wb_only.agent_uid.clone();
    services
        .pool
        .write(move |conn| {
            conn.execute(
                "INSERT INTO project_memberships (
                    project_id, subject_uid, subject_kind, role,
                    allow_export, allow_delete_own, allow_shared_layout,
                    granted_actions, explicit_deny_actions
                 ) VALUES
                 (?1, ?2, 'agent', 'editor', 1, 1, 0, '*', ''),
                 (?1, ?3, 'agent', 'editor', 1, 0, 0, 'workbooks', '')",
                (pid, full_uid, wb_uid_bot),
            )?;
            Ok(())
        })
        .await
        .expect("grant memberships");

    let preauth_uid = "pre-t138-http";
    seed_preauth(
        &services.pool,
        proj.id,
        &puid,
        &bot_full.agent_uid,
        &owner_uid,
        preauth_uid,
        now_ms,
    )
    .await;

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
    let tok_mcp_rev = services
        .credentials
        .issue_agent_token(bot_full.id, TokenChannel::Mcp, None, 3_600_000, now_ms)
        .await
        .expect("tok_mcp_rev");
    let tok_wb_mcp = services
        .credentials
        .issue_agent_token(bot_wb_only.id, TokenChannel::Mcp, None, 3_600_000, now_ms)
        .await
        .expect("tok_wb_mcp")
        .raw_token_once;

    // Mint a read-only OAuth 2.1 `user_delegated` token (tables/workbooks/files read)
    let mcp_url = format!("{origin}/mcp");
    let oauth_client = services
        .oauth
        .register_client(
            OAuthRegisterClientInput {
                client_id: None,
                client_name: "T138 OAuth Read Client".to_owned(),
                registration_kind: Some("dynamic".to_owned()),
                redirect_uris: vec!["http://127.0.0.1:19996/cb".to_owned()],
                allowed_scopes: vec![
                    "mcp:read".to_owned(),
                    "tables:read".to_owned(),
                    "workbooks:read".to_owned(),
                    "files:read".to_owned(),
                ],
                linked_agent_uid: Some(bot_full.agent_uid.clone()),
            },
            Some(now_ms),
        )
        .await
        .expect("register oauth client");
    let verifier = "t138_oauth_pkce_verifier_0123456789abcdef0123456789";
    let challenge = sha256_b64url(verifier.as_bytes());
    let dec = services
        .oauth
        .decide_authorization(
            &owner_uid,
            "req-oa-dec-138",
            OAuthAuthorizeDecisionInput {
                client_id: oauth_client.client_id.clone(),
                redirect_uri: "http://127.0.0.1:19996/cb".to_owned(),
                response_type: "code".to_owned(),
                scope: Some("mcp:read tables:read workbooks:read files:read".to_owned()),
                state: Some("st-138".to_owned()),
                code_challenge: challenge,
                code_challenge_method: "S256".to_owned(),
                resource: Some(mcp_url.clone()),
                project_uids: Some(vec![puid.clone()]),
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
            "req-oa-ex-138",
            OAuthCodeExchangeInput {
                client_id: oauth_client.client_id,
                code: dec.code.expect("code"),
                redirect_uri: "http://127.0.0.1:19996/cb".to_owned(),
                code_verifier: verifier.to_owned(),
                resource: Some(mcp_url.clone()),
            },
            Some(now_ms),
        )
        .await
        .expect("exchange oauth")
        .access_token;

    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(15))
        .build()
        .expect("http client");

    // -------------------------------------------------------------------------
    // 1. Dynamic Discovery & Bilingual Invariance across ALL 45 T138 Tools
    // -------------------------------------------------------------------------
    let list_req = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} });
    let (st_zh, zh_body) = mcp_rpc(&client, &mcp_url, &tok_mcp, "zh-CN", &list_req).await;
    let (st_en, en_body) = mcp_rpc(&client, &mcp_url, &tok_mcp, "en", &list_req).await;
    assert_eq!(st_zh, 200);
    assert_eq!(st_en, 200);
    let tools_zh = zh_body["result"]["tools"].as_array().unwrap();
    let tools_en = en_body["result"]["tools"].as_array().unwrap();
    assert_eq!(tools_zh.len(), tools_en.len());

    let expected_45 = [
        "nookrel.tables.list",
        "nookrel.tables.create",
        "nookrel.tables.schema.get",
        "nookrel.tables.fields.create",
        "nookrel.tables.fields.update",
        "nookrel.tables.relations.create",
        "nookrel.tables.formulas.validate",
        "nookrel.tables.formulas.set",
        "nookrel.tables.views.list",
        "nookrel.tables.views.create",
        "nookrel.tables.records.query",
        "nookrel.tables.records.aggregate",
        "nookrel.tables.records.batch",
        "nookrel.tables.autofill.run",
        "nookrel.tables.export",
        "nookrel.workbooks.list",
        "nookrel.workbooks.create",
        "nookrel.workbooks.sheets.list",
        "nookrel.workbooks.sheets.create",
        "nookrel.workbooks.ranges.read",
        "nookrel.workbooks.ranges.write",
        "nookrel.workbooks.ranges.append",
        "nookrel.workbooks.ranges.format",
        "nookrel.workbooks.ranges.formula",
        "nookrel.workbooks.recalc",
        "nookrel.workbooks.verify",
        "nookrel.workbooks.versions.list",
        "nookrel.workbooks.versions.save",
        "nookrel.workbooks.export",
        "nookrel.files.list",
        "nookrel.files.versions",
        "nookrel.files.upload.create",
        "nookrel.files.upload.chunk",
        "nookrel.files.upload.complete",
        "nookrel.files.download",
        "nookrel.files.parse_status",
        "nookrel.plans.create",
        "nookrel.plans.submit",
        "nookrel.approvals.get",
        "nookrel.runs.get",
        "nookrel.runs.cancel",
        "nookrel.runs.retry",
        "nookrel.runs.request_restore",
        "nookrel.resources.versions",
        "nookrel.result_refs.get",
    ];
    for tname in expected_45 {
        let tz = tools_zh
            .iter()
            .find(|t| t["name"] == tname)
            .unwrap_or_else(|| panic!("missing zh tool {tname}"));
        let te = tools_en
            .iter()
            .find(|t| t["name"] == tname)
            .unwrap_or_else(|| panic!("missing en tool {tname}"));
        assert_eq!(tz["inputSchema"], te["inputSchema"]);
        assert_ne!(tz["description"], te["description"]);
    }

    let af_tool = tools_en
        .iter()
        .find(|t| t["name"] == "nookrel.tables.autofill.run")
        .expect("autofill tool");
    assert!(
        af_tool["inputSchema"]["properties"]
            .get("mock_outputs")
            .is_none(),
        "MCP autofill schema must never expose mock_outputs"
    );

    // Workbooks-only agent hides tables.* & files.*; direct call denied FORBIDDEN
    let (st_wb, wb_list_body) = mcp_rpc(&client, &mcp_url, &tok_wb_mcp, "en", &list_req).await;
    assert_eq!(st_wb, 200);
    let wb_names: Vec<&str> = wb_list_body["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(wb_names.contains(&"nookrel.workbooks.list"));
    assert!(!wb_names.contains(&"nookrel.tables.list"));
    assert!(!wb_names.contains(&"nookrel.files.download"));
    let (deny_err, deny_sc) = mcp_call(
        &client,
        &mcp_url,
        &tok_wb_mcp,
        2,
        "nookrel.tables.list",
        json!({ "project_uid": puid }),
    )
    .await;
    assert!(deny_err);
    assert_eq!(deny_sc["code"], "FORBIDDEN");

    // -------------------------------------------------------------------------
    // 2. Group 1 — Structured Tables (15 ops) + Sensitive Redaction Parity
    // -------------------------------------------------------------------------
    let (e_c1, c1) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        10,
        "nookrel.tables.create",
        json!({ "project_uid": puid, "name": "Customers", "preauth_uid": preauth_uid }),
    )
    .await;
    assert!(!e_c1, "c1={c1}");
    let cust_uid = c1["data"]["table_uid"].as_str().unwrap().to_owned();

    let (e_c2, c2) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        11,
        "nookrel.tables.create",
        json!({
            "project_uid": puid,
            "name": "Orders",
            "initial_fields": [
                { "name": "Order Code", "field_type": "text", "is_primary": true },
                { "name": "Qty", "field_type": "integer" },
                { "name": "Price", "field_type": "decimal" },
                {
                    "name": "Secret Margin",
                    "field_type": "decimal",
                    "config": {
                        "sensitive_policy": {
                            "enabled": true,
                            "allow_view_roles": ["project_admin"],
                            "allow_edit_roles": ["project_admin"],
                            "allow_agent": false
                        }
                    }
                }
            ],
            "preauth_uid": preauth_uid
        }),
    )
    .await;
    assert!(!e_c2, "c2={c2}");
    let orders_uid = c2["data"]["table_uid"].as_str().unwrap().to_owned();
    let f_code = c2["data"]["fields"][0]["field_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let f_qty = c2["data"]["fields"][1]["field_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let f_price = c2["data"]["fields"][2]["field_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let f_secret = c2["data"]["fields"][3]["field_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    // tables.list & schema.get REST vs MCP parity
    let (r_tl_st, r_tl) = rest_json(
        &client,
        reqwest::Method::GET,
        &format!("{origin}/api/v1/ext/projects/{puid}/tables"),
        &tok_rest,
        None,
    )
    .await;
    assert_eq!(r_tl_st, 200);
    let (e_tl, m_tl) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        12,
        "nookrel.tables.list",
        json!({ "project_uid": puid }),
    )
    .await;
    assert!(!e_tl);
    assert_eq!(
        r_tl["items"].as_array().unwrap().len(),
        m_tl["data"]["items"].as_array().unwrap().len()
    );

    let (r_sc_st, r_sc) = rest_json(
        &client,
        reqwest::Method::GET,
        &format!("{origin}/api/v1/ext/projects/{puid}/tables/{orders_uid}"),
        &tok_rest,
        None,
    )
    .await;
    assert_eq!(r_sc_st, 200);
    let (e_sc, m_sc) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        13,
        "nookrel.tables.schema.get",
        json!({ "project_uid": puid, "table_uid": orders_uid }),
    )
    .await;
    assert!(!e_sc);
    assert_eq!(r_sc["table"], m_sc["data"]);
    assert_eq!(
        m_sc["data"]["redacted_sensitive_field_uids"],
        json!([f_secret])
    );

    // fields.create, fields.update, relations.create, views.create/list, formulas.validate (incl. cycle)/set
    let (e_fc, fc) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        14,
        "nookrel.tables.fields.create",
        json!({
            "project_uid": puid,
            "table_uid": orders_uid,
            "name": "Subtotal",
            "field_type": "formula",
            "preauth_uid": preauth_uid
        }),
    )
    .await;
    assert!(!e_fc, "fc={fc}");
    let f_total = fc["data"]["field"]["field_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (e_fu, fu) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        15,
        "nookrel.tables.fields.update",
        json!({
            "project_uid": puid,
            "table_uid": orders_uid,
            "field_uid": f_total,
            "description": "Computed subtotal",
            "preauth_uid": preauth_uid
        }),
    )
    .await;
    assert!(!e_fu, "fu={fu}");

    let (e_rel, _) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        16,
        "nookrel.tables.relations.create",
        json!({
            "project_uid": puid,
            "table_uid": orders_uid,
            "name": "Customer",
            "target_table_uid": cust_uid,
            "cardinality": "many_to_one",
            "preauth_uid": preauth_uid
        }),
    )
    .await;
    assert!(!e_rel);

    let (e_vc, _) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        17,
        "nookrel.tables.views.create",
        json!({
            "project_uid": puid,
            "table_uid": orders_uid,
            "name": "Orders Grid",
            "view_type": "grid",
            "preauth_uid": preauth_uid
        }),
    )
    .await;
    assert!(!e_vc);

    let (e_vl, vl) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        18,
        "nookrel.tables.views.list",
        json!({ "project_uid": puid, "table_uid": orders_uid }),
    )
    .await;
    assert!(!e_vl);
    assert!(!vl["data"]["views"].as_array().unwrap().is_empty());

    let expr = format!("{{{f_qty}}} * {{{f_price}}}");
    let (e_fv_cyc, fv_cyc) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        19,
        "nookrel.tables.formulas.validate",
        json!({
            "project_uid": puid,
            "table_uid": orders_uid,
            "field_uid": f_total,
            "expression": format!("{{{f_total}}} + 1")
        }),
    )
    .await;
    assert!(!e_fv_cyc);
    assert_eq!(fv_cyc["data"]["valid"], false);

    let (e_fs, _) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        20,
        "nookrel.tables.formulas.set",
        json!({
            "project_uid": puid,
            "table_uid": orders_uid,
            "field_uid": f_total,
            "expression": expr,
            "preauth_uid": preauth_uid
        }),
    )
    .await;
    assert!(!e_fs);

    // records.batch + inject sensitive canary 9999.88 + query/aggregate/export parity!
    let mut r1_vals = serde_json::Map::new();
    r1_vals.insert(f_code.clone(), json!("=CMD|' /C calc'!A0"));
    r1_vals.insert(f_qty.clone(), json!(4));
    r1_vals.insert(f_price.clone(), json!(25));
    let mut r2_vals = serde_json::Map::new();
    r2_vals.insert(f_code.clone(), json!("ORD-002"));
    r2_vals.insert(f_qty.clone(), json!(2));
    r2_vals.insert(f_price.clone(), json!(50));

    let (e_bat, bat) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        21,
        "nookrel.tables.records.batch",
        json!({
            "project_uid": puid,
            "table_uid": orders_uid,
            "ops": [
                { "op": "create", "values": Value::Object(r1_vals) },
                { "op": "create", "values": Value::Object(r2_vals) }
            ],
            "preauth_uid": preauth_uid
        }),
    )
    .await;
    assert!(!e_bat, "bat={bat}");
    let rec1_uid = bat["data"]["created"][0]["record_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let sec_k = f_secret.clone();
    let rec1_c = rec1_uid.clone();
    services
        .pool
        .write(move |conn| {
            let cur: String = conn.query_row(
                "SELECT values_json FROM tbl_records WHERE record_uid = ?1",
                (&rec1_c,),
                |r| r.get(0),
            )?;
            let mut obj: serde_json::Map<String, Value> =
                serde_json::from_str(&cur).unwrap_or_default();
            obj.insert(sec_k, json!(9999.88));
            conn.execute(
                "UPDATE tbl_records SET values_json = ?1 WHERE record_uid = ?2",
                (Value::Object(obj).to_string(), &rec1_c),
            )?;
            Ok(())
        })
        .await
        .expect("inject sensitive canary");

    let (r_rq_st, r_rq) = rest_json(
        &client,
        reqwest::Method::POST,
        &format!("{origin}/api/v1/ext/projects/{puid}/tables/{orders_uid}/records/query"),
        &tok_rest,
        Some(&json!({})),
    )
    .await;
    assert_eq!(r_rq_st, 200);
    let (e_mq, m_mq) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        22,
        "nookrel.tables.records.query",
        json!({ "project_uid": puid, "table_uid": orders_uid }),
    )
    .await;
    assert!(!e_mq);
    assert_eq!(r_rq, m_mq["data"]);
    assert!(!r_rq.to_string().contains("9999.88"));
    assert!(!m_mq.to_string().contains("9999.88"));

    let (r_agg_st, r_agg) = rest_json(
        &client,
        reqwest::Method::POST,
        &format!("{origin}/api/v1/ext/projects/{puid}/tables/{orders_uid}/records/aggregate"),
        &tok_rest,
        Some(&json!({ "op": "sum", "field_uid": f_qty })),
    )
    .await;
    assert_eq!(r_agg_st, 200);
    let (e_magg, m_agg) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        23,
        "nookrel.tables.records.aggregate",
        json!({ "project_uid": puid, "table_uid": orders_uid, "op": "sum", "field_uid": f_qty }),
    )
    .await;
    assert!(!e_magg);
    assert_eq!(r_agg["aggregate"], m_agg["data"]);
    assert_eq!(m_agg["data"]["value"], 6.0);

    // autofill.run (requires human approval!)
    let (e_fai, fai) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        24,
        "nookrel.tables.fields.create",
        json!({
            "project_uid": puid,
            "table_uid": orders_uid,
            "name": "AI Tier",
            "field_type": "text",
            "preauth_uid": preauth_uid
        }),
    )
    .await;
    assert!(!e_fai);
    let f_ai = fai["data"]["field"]["field_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    services
        .ai_autofill
        .configure_autofill_field(
            &owner_uid,
            true,
            "req-cfg-ai138-http",
            &puid,
            &orders_uid,
            &f_ai,
            ConfigureAutofillInput {
                input_field_uids: vec![f_code.clone()],
                prompt_template: "Classify {{Order Code}}".to_owned(),
                output_type: "text".to_owned(),
                ..Default::default()
            },
        )
        .await
        .expect("configure autofill");
    seed_approval(
        &services.pool,
        proj.id,
        &puid,
        "pl-af-138",
        "apr-af-138",
        &owner_uid,
        now_ms,
    )
    .await;
    let (e_af, af) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        25,
        "nookrel.tables.autofill.run",
        json!({
            "project_uid": puid,
            "table_uid": orders_uid,
            "field_uid": f_ai,
            "record_uids": [rec1_uid],
            "mode": "manual",
            "approval_uid": "apr-af-138"
        }),
    )
    .await;
    assert!(!e_af, "af={af}");

    // tables.export CSV parity + formula injection sanitization + zero secret leak
    let (r_exp_st, r_exp) = rest_json(
        &client,
        reqwest::Method::GET,
        &format!("{origin}/api/v1/ext/projects/{puid}/tables/{orders_uid}/export?format=csv"),
        &tok_rest,
        None,
    )
    .await;
    assert_eq!(r_exp_st, 200);
    let (e_mexp, m_exp) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        26,
        "nookrel.tables.export",
        json!({ "project_uid": puid, "table_uid": orders_uid, "format": "csv" }),
    )
    .await;
    assert!(!e_mexp);
    assert_eq!(r_exp["export"]["content"], m_exp["data"]["content"]);
    let csv_str = m_exp["data"]["content"].as_str().unwrap();
    assert!(!csv_str.contains("9999.88"));
    assert!(csv_str.contains("'=CMD"));

    // -------------------------------------------------------------------------
    // 3. Group 2 — Headless Workbooks (14 ops) + Editable XLSX Parity (0 web sessions!)
    // -------------------------------------------------------------------------
    let (e_wbc, wbc) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        30,
        "nookrel.workbooks.create",
        json!({ "project_uid": puid, "name": "T138 Headless Budget", "preauth_uid": preauth_uid }),
    )
    .await;
    assert!(!e_wbc, "wbc={wbc}");
    let wb_uid = wbc["data"]["workbook_uid"].as_str().unwrap().to_owned();

    let (e_wbl, wbl) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        31,
        "nookrel.workbooks.list",
        json!({ "project_uid": puid }),
    )
    .await;
    assert!(!e_wbl);
    assert_eq!(wbl["data"]["items"].as_array().unwrap().len(), 1);

    let (e_shc, shc) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        32,
        "nookrel.workbooks.sheets.create",
        json!({ "project_uid": puid, "workbook_uid": wb_uid, "name": "Q4", "preauth_uid": preauth_uid }),
    )
    .await;
    assert!(!e_shc, "shc={shc}");
    let sh_uid = shc["data"]["sheet"]["sheet_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (e_shl, shl) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        33,
        "nookrel.workbooks.sheets.list",
        json!({ "project_uid": puid, "workbook_uid": wb_uid }),
    )
    .await;
    assert!(!e_shl);
    assert!(shl["data"]["sheets"].as_array().unwrap().len() >= 2);

    let (e_wr, _) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        34,
        "nookrel.workbooks.ranges.write",
        json!({
            "project_uid": puid,
            "workbook_uid": wb_uid,
            "sheet_uid": sh_uid,
            "range": "A1:B2",
            "values": [["Item", "Amount"], ["Infra", 1200]],
            "preauth_uid": preauth_uid
        }),
    )
    .await;
    assert!(!e_wr);

    let (e_ap, _) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        35,
        "nookrel.workbooks.ranges.append",
        json!({
            "project_uid": puid,
            "workbook_uid": wb_uid,
            "sheet_uid": sh_uid,
            "rows": [["Compute", 800]],
            "preauth_uid": preauth_uid
        }),
    )
    .await;
    assert!(!e_ap);

    let (e_fmt, _) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        36,
        "nookrel.workbooks.ranges.format",
        json!({
            "project_uid": puid,
            "workbook_uid": wb_uid,
            "sheet_uid": sh_uid,
            "range": "B2:B4",
            "number_format": "$#,##0.00",
            "preauth_uid": preauth_uid
        }),
    )
    .await;
    assert!(!e_fmt);

    let (e_frm, _) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        37,
        "nookrel.workbooks.ranges.formula",
        json!({
            "project_uid": puid,
            "workbook_uid": wb_uid,
            "sheet_uid": sh_uid,
            "formulas": [{ "address": "B4", "formula": "=SUM(B2:B3)" }],
            "preauth_uid": preauth_uid
        }),
    )
    .await;
    assert!(!e_frm);

    let (e_rec, rec) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        38,
        "nookrel.workbooks.recalc",
        json!({ "project_uid": puid, "workbook_uid": wb_uid, "preauth_uid": preauth_uid }),
    )
    .await;
    assert!(!e_rec);
    assert_eq!(rec["data"]["status"], "succeeded");

    // ranges.read REST vs MCP parity + verify + versions save/list + editable XLSX SHA-256 parity
    let (r_rng_st, r_rng) = rest_json(
        &client,
        reqwest::Method::POST,
        &format!("{origin}/api/v1/ext/projects/{puid}/workbooks/{wb_uid}/ranges/read"),
        &tok_rest,
        Some(&json!({ "sheet_uid": sh_uid, "range": "A1:B4" })),
    )
    .await;
    assert_eq!(r_rng_st, 200);
    let (e_mrng, m_rng) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        39,
        "nookrel.workbooks.ranges.read",
        json!({ "project_uid": puid, "workbook_uid": wb_uid, "sheet_uid": sh_uid, "range": "A1:B4" }),
    )
    .await;
    assert!(!e_mrng);
    assert_eq!(r_rng["range"], m_rng["data"]);

    let (e_ver, ver) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        40,
        "nookrel.workbooks.verify",
        json!({
            "project_uid": puid,
            "workbook_uid": wb_uid,
            "checks": [{ "sheet_uid": sh_uid, "address": "B4", "expected_number": 2000.0, "expected_formula": "=SUM(B2:B3)" }],
            "fail_on_formula_errors": true
        }),
    )
    .await;
    assert!(!e_ver);
    assert_eq!(ver["data"]["ok"], true);

    let (e_wbsv, _) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        41,
        "nookrel.workbooks.versions.save",
        json!({ "project_uid": puid, "workbook_uid": wb_uid, "label": "Q4 Verified", "preauth_uid": preauth_uid }),
    )
    .await;
    assert!(!e_wbsv);

    let (e_wbvl, wbvl) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        42,
        "nookrel.workbooks.versions.list",
        json!({ "project_uid": puid, "workbook_uid": wb_uid }),
    )
    .await;
    assert!(!e_wbvl);
    assert!(!wbvl["data"]["versions"].as_array().unwrap().is_empty());

    let (r_xlsx_st, r_xlsx) = rest_json(
        &client,
        reqwest::Method::POST,
        &format!("{origin}/api/v1/ext/projects/{puid}/workbooks/{wb_uid}/export"),
        &tok_rest,
        Some(&json!({ "format": "xlsx" })),
    )
    .await;
    assert_eq!(r_xlsx_st, 200);
    let (e_mxlsx, m_xlsx) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        43,
        "nookrel.workbooks.export",
        json!({ "project_uid": puid, "workbook_uid": wb_uid, "format": "xlsx" }),
    )
    .await;
    assert!(!e_mxlsx);
    assert_eq!(m_xlsx["data"]["calamine_verified"], true);
    assert_eq!(m_xlsx["data"]["sha256"], r_xlsx["export"]["sha256"]);
    let xlsx_bytes = B64
        .decode(m_xlsx["data"]["content_base64"].as_str().unwrap())
        .expect("decode xlsx b64");
    assert_eq!(&xlsx_bytes[..2], b"PK", "XLSX must be valid ZIP archive");

    // Zero web sessions required for headless workbook operations!
    let web_sessions: i64 = services
        .pool
        .read(|conn| Ok(conn.query_row("SELECT COUNT(*) FROM sessions", (), |r| r.get(0))?))
        .await
        .expect("count sessions");
    assert_eq!(web_sessions, 0);

    // -------------------------------------------------------------------------
    // 4. Group 3 — Files (7 ops): v1+v2 Chunked Upload, Byte-Exact Download & Live Revocation
    // -------------------------------------------------------------------------
    let v1_bytes = b"Nookrel T138 HTTP File V1 payload -- exact bytes!";
    let (e_u1, u1) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        50,
        "nookrel.files.upload.create",
        json!({
            "project_uid": puid,
            "file_name": "spec-t138.txt",
            "declared_mime": "text/plain",
            "total_size_bytes": v1_bytes.len(),
            "chunk_size_bytes": 32,
            "preauth_uid": preauth_uid
        }),
    )
    .await;
    assert!(!e_u1, "u1={u1}");
    let s1_uid = u1["data"]["session_uid"].as_str().unwrap().to_owned();

    let (e_c0, _) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        51,
        "nookrel.files.upload.chunk",
        json!({
            "project_uid": puid,
            "session_uid": s1_uid,
            "chunk_index": 0,
            "content_base64": B64.encode(&v1_bytes[..32])
        }),
    )
    .await;
    assert!(!e_c0);
    let (e_c1b, _) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        52,
        "nookrel.files.upload.chunk",
        json!({
            "project_uid": puid,
            "session_uid": s1_uid,
            "chunk_index": 1,
            "content_base64": B64.encode(&v1_bytes[32..])
        }),
    )
    .await;
    assert!(!e_c1b);
    let (e_fcomp1, fcomp1) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        53,
        "nookrel.files.upload.complete",
        json!({ "project_uid": puid, "session_uid": s1_uid }),
    )
    .await;
    assert!(!e_fcomp1);
    let file_uid = fcomp1["data"]["file_uid"].as_str().unwrap().to_owned();
    let v1_uid = fcomp1["data"]["version_uid"].as_str().unwrap().to_owned();

    // Upload immutable v2
    let v2_bytes = b"Nookrel T138 HTTP File V2 updated payload";
    let (e_u2, u2) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        54,
        "nookrel.files.upload.create",
        json!({
            "project_uid": puid,
            "target_file_uid": file_uid,
            "file_name": "spec-t138.txt",
            "declared_mime": "text/plain",
            "total_size_bytes": v2_bytes.len(),
            "preauth_uid": preauth_uid
        }),
    )
    .await;
    assert!(!e_u2);
    let s2_uid = u2["data"]["session_uid"].as_str().unwrap().to_owned();
    let (e_c2b, _) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        55,
        "nookrel.files.upload.chunk",
        json!({
            "project_uid": puid,
            "session_uid": s2_uid,
            "chunk_index": 0,
            "content_base64": B64.encode(v2_bytes)
        }),
    )
    .await;
    assert!(!e_c2b);
    let (e_fcomp2, _) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        56,
        "nookrel.files.upload.complete",
        json!({ "project_uid": puid, "session_uid": s2_uid }),
    )
    .await;
    assert!(!e_fcomp2);

    // files.list, files.versions, files.parse_status, files.download (v2 + immutable v1) parity
    let (e_fl, fl) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        57,
        "nookrel.files.list",
        json!({ "project_uid": puid }),
    )
    .await;
    assert!(!e_fl);
    assert_eq!(fl["data"]["items"].as_array().unwrap().len(), 1);

    let (e_fv, fv) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        58,
        "nookrel.files.versions",
        json!({ "project_uid": puid, "file_uid": file_uid }),
    )
    .await;
    assert!(!e_fv);
    assert_eq!(fv["data"]["versions"].as_array().unwrap().len(), 2);

    let (e_fp, fp) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        59,
        "nookrel.files.parse_status",
        json!({ "project_uid": puid, "file_uid": file_uid }),
    )
    .await;
    assert!(!e_fp);
    assert_eq!(fp["data"]["file_uid"], file_uid);

    // Byte-exact REST raw download vs MCP base64 download parity
    let rest_dl_resp = client
        .get(format!(
            "{origin}/api/v1/ext/projects/{puid}/files/{file_uid}/download"
        ))
        .header("authorization", format!("Bearer {tok_rest}"))
        .send()
        .await
        .expect("rest download v2");
    assert_eq!(rest_dl_resp.status().as_u16(), 200);
    assert_eq!(
        rest_dl_resp
            .headers()
            .get("x-content-type-options")
            .and_then(|v| v.to_str().ok()),
        Some("nosniff")
    );
    let rest_blake3 = rest_dl_resp
        .headers()
        .get("x-file-blake3")
        .and_then(|v| v.to_str().ok())
        .unwrap()
        .to_owned();
    let rest_bytes = rest_dl_resp.bytes().await.expect("rest dl bytes");
    assert_eq!(rest_bytes.as_ref(), v2_bytes);

    let (e_dl2, dl2) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        60,
        "nookrel.files.download",
        json!({ "project_uid": puid, "file_uid": file_uid }),
    )
    .await;
    assert!(!e_dl2);
    assert_eq!(dl2["data"]["blake3_hex"], rest_blake3);
    assert_eq!(
        B64.decode(dl2["data"]["content_base64"].as_str().unwrap())
            .unwrap(),
        v2_bytes
    );

    let (e_dl1, dl1) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        61,
        "nookrel.files.download",
        json!({ "project_uid": puid, "file_uid": file_uid, "version_uid": v1_uid }),
    )
    .await;
    assert!(!e_dl1);
    assert_eq!(
        B64.decode(dl1["data"]["content_base64"].as_str().unwrap())
            .unwrap(),
        v1_bytes
    );

    // Revoking MCP token IMMEDIATELY blocks file download (401 TOKEN_REVOKED)!
    let (e_rev_ok, _) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp_rev.raw_token_once,
        62,
        "nookrel.files.download",
        json!({ "project_uid": puid, "file_uid": file_uid }),
    )
    .await;
    assert!(!e_rev_ok);
    let rev_tuid = tok_mcp_rev.token_uid.clone();
    services
        .pool
        .write(move |conn| {
            conn.execute(
                "UPDATE agent_tokens SET revoked_at_ms = ?1 WHERE token_uid = ?2",
                (now_ms, rev_tuid),
            )?;
            Ok(())
        })
        .await
        .expect("revoke mcp token");
    let (st_rev_dl, rev_dl_body) = mcp_rpc(
        &client,
        &mcp_url,
        &tok_mcp_rev.raw_token_once,
        "en",
        &json!({
            "jsonrpc": "2.0",
            "id": 63,
            "method": "tools/call",
            "params": {
                "name": "nookrel.files.download",
                "arguments": { "project_uid": puid, "file_uid": file_uid }
            }
        }),
    )
    .await;
    assert_eq!(st_rev_dl, 401);
    assert_eq!(rev_dl_body["code"], "TOKEN_REVOKED");

    // -------------------------------------------------------------------------
    // 5. Group 4 — Execution & Recovery (9 ops): Plans, Approvals, Runs,
    //    Expiring Result Refs, Cancel/Retry, Resource Versions & Restore Request
    // -------------------------------------------------------------------------
    let (e_pl, pl) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        70,
        "nookrel.plans.create",
        json!({
            "project_uid": puid,
            "title": "T138 Zero-Write Change Plan",
            "items": [{
                "action_kind": "create_task",
                "resource_kind": "task",
                "payload": { "title": "Must Not Exist Yet" }
            }]
        }),
    )
    .await;
    assert!(!e_pl, "pl={pl}");
    let plan_uid = pl["data"]["plan_uid"].as_str().unwrap().to_owned();
    assert_eq!(pl["data"]["status"], "draft");

    let (e_sub, sub) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        71,
        "nookrel.plans.submit",
        json!({ "project_uid": puid, "plan_uid": plan_uid }),
    )
    .await;
    assert!(!e_sub, "sub={sub}");
    let apr_uid = sub["data"]["approval"]["approval_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(sub["data"]["approval"]["status"], "pending");

    // Read-only approvals.get REST vs MCP parity
    let (r_apr_st, r_apr) = rest_json(
        &client,
        reqwest::Method::GET,
        &format!("{origin}/api/v1/ext/projects/{puid}/ai/approvals/{apr_uid}"),
        &tok_rest,
        None,
    )
    .await;
    assert_eq!(r_apr_st, 200);
    let (e_mapr, m_apr) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        72,
        "nookrel.approvals.get",
        json!({ "project_uid": puid, "approval_uid": apr_uid }),
    )
    .await;
    assert!(!e_mapr);
    assert_eq!(r_apr["approval"], m_apr["data"]);

    // Create a real task + seed 2 runs (running 3 steps + partial_failed 2 steps)
    let (r_t_st, r_t) = rest_json(
        &client,
        reqwest::Method::POST,
        &format!("{origin}/api/v1/ext/projects/{puid}/tasks"),
        &tok_rest,
        Some(&json!({ "title": "Immutable Restore Target", "preauth_uid": preauth_uid })),
    )
    .await;
    assert_eq!(r_t_st, 201);
    let target_task_uid = r_t["task"]["task_uid"].as_str().unwrap().to_owned();

    let puid_s = puid.clone();
    let pl_s = plan_uid.clone();
    let auid_s = bot_full.agent_uid.clone();
    let tuid_s = target_task_uid.clone();
    services
        .pool
        .write(move |conn| {
            conn.execute(
                "INSERT INTO ai_runs (
                    run_uid, project_id, project_uid, plan_uid, batch_uid, channel,
                    initiator_uid, initiator_kind, executor_uid, executor_kind,
                    status, total_steps, succeeded_steps, failed_steps, skipped_steps,
                    cancel_requested, created_at_ms, updated_at_ms
                 ) VALUES (
                    'run-t138-http-live', ?1, ?2, ?3, 'bat-h-138-a', 'mcp',
                    ?4, 'agent', ?4, 'agent',
                    'running', 3, 1, 0, 0, 0, ?5, ?5
                 )",
                (pid, &puid_s, &pl_s, &auid_s, now_ms),
            )?;
            for seq in 1..=3i64 {
                let st = if seq == 1 { "succeeded" } else { "pending" };
                conn.execute(
                    "INSERT INTO ai_run_steps (
                        step_uid, run_uid, plan_item_uid, seq_no, resource_kind, resource_uid,
                        action_kind, status, applied_version, readback_verified, attempt_count, updated_at_ms
                     ) VALUES (?1, 'run-t138-http-live', ?2, ?3, 'task', ?4, 'update_task', ?5, 1, 1, 1, ?6)",
                    (format!("stp-hl-{seq}"), format!("pit-hl-{seq}"), seq, &tuid_s, st, now_ms),
                )?;
            }
            conn.execute(
                "INSERT INTO ai_runs (
                    run_uid, project_id, project_uid, plan_uid, batch_uid, channel,
                    initiator_uid, initiator_kind, executor_uid, executor_kind,
                    status, total_steps, succeeded_steps, failed_steps, skipped_steps,
                    cancel_requested, created_at_ms, updated_at_ms
                 ) VALUES (
                    'run-t138-http-part', ?1, ?2, ?3, 'bat-h-138-b', 'mcp',
                    ?4, 'agent', ?4, 'agent',
                    'partial_failed', 2, 1, 1, 0, 0, ?5, ?5
                 )",
                (pid, &puid_s, &pl_s, &auid_s, now_ms),
            )?;
            conn.execute(
                "INSERT INTO ai_run_steps (
                    step_uid, run_uid, plan_item_uid, seq_no, resource_kind, resource_uid,
                    action_kind, status, applied_version, readback_verified, attempt_count, updated_at_ms
                 ) VALUES
                 ('stp-hp-1', 'run-t138-http-part', 'pit-hp-1', 1, 'task', ?1, 'update_task', 'succeeded', 1, 1, 1, ?2),
                 ('stp-hp-2', 'run-t138-http-part', 'pit-hp-2', 2, 'task', ?1, 'update_task', 'failed', NULL, 0, 1, ?2)",
                (&tuid_s, now_ms),
            )?;
            Ok(())
        })
        .await
        .expect("seed runs");

    // runs.get pagination + expiring result_refs.get REST vs MCP parity
    let (e_rg, rg) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        73,
        "nookrel.runs.get",
        json!({
            "project_uid": puid,
            "run_uid": "run-t138-http-live",
            "step_limit": 2,
            "create_result_ref": true,
            "result_ref_ttl_secs": 120
        }),
    )
    .await;
    assert!(!e_rg, "rg={rg}");
    assert_eq!(rg["data"]["steps"].as_array().unwrap().len(), 2);
    assert_eq!(rg["data"]["has_more_steps"], true);
    let ref_uid = rg["data"]["result_ref_uid"].as_str().unwrap().to_owned();

    let (r_ref_st, r_ref) = rest_json(
        &client,
        reqwest::Method::GET,
        &format!("{origin}/api/v1/ext/result-refs/{ref_uid}"),
        &tok_rest,
        None,
    )
    .await;
    assert_eq!(r_ref_st, 200);
    let (e_mref, m_ref) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        74,
        "nookrel.result_refs.get",
        json!({ "ref_uid": ref_uid }),
    )
    .await;
    assert!(!e_mref);
    assert_eq!(r_ref["ref_uid"], m_ref["data"]["ref_uid"]);

    // Idempotent runs.cancel & failed-only runs.retry
    let (e_c1, c1_res) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        75,
        "nookrel.runs.cancel",
        json!({ "project_uid": puid, "run_uid": "run-t138-http-live" }),
    )
    .await;
    assert!(!e_c1);
    assert_eq!(c1_res["data"]["already_canceled"], false);
    let (e_c2, c2_res) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        76,
        "nookrel.runs.cancel",
        json!({ "project_uid": puid, "run_uid": "run-t138-http-live" }),
    )
    .await;
    assert!(!e_c2);
    assert_eq!(c2_res["data"]["already_canceled"], true);

    let (e_rt1, rt1) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        77,
        "nookrel.runs.retry",
        json!({
            "project_uid": puid,
            "run_uid": "run-t138-http-part",
            "idempotency_key": "idem-http-retry-138"
        }),
    )
    .await;
    assert!(!e_rt1);
    assert_eq!(rt1["data"]["retried_step_uids"], json!(["stp-hp-2"]));
    assert_eq!(
        rt1["data"]["untouched_succeeded_step_uids"],
        json!(["stp-hp-1"])
    );

    // resources.versions parity
    let (r_rv_st, r_rv) = rest_json(
        &client,
        reqwest::Method::GET,
        &format!("{origin}/api/v1/ext/projects/{puid}/resources/file/{file_uid}/versions"),
        &tok_rest,
        None,
    )
    .await;
    assert_eq!(r_rv_st, 200);
    let (e_mrv, m_rv) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        78,
        "nookrel.resources.versions",
        json!({ "project_uid": puid, "kind": "file", "resource_uid": file_uid }),
    )
    .await;
    assert!(!e_mrv);
    assert_eq!(
        r_rv["versions"].as_array().unwrap().len(),
        m_rv["data"]["versions"].as_array().unwrap().len()
    );

    // Approval-gated runs.request_restore on BOTH REST and MCP (NEVER bypasses approval!)
    let (r_rst_st, r_rst) = rest_json(
        &client,
        reqwest::Method::POST,
        &format!("{origin}/api/v1/ext/projects/{puid}/ai/runs/run-t138-http-part/restore-request"),
        &tok_rest,
        Some(&json!({ "reason": "REST restore check" })),
    )
    .await;
    assert_eq!(r_rst_st, 201);
    assert_eq!(r_rst["restore_request"]["direct_mutation_performed"], false);
    assert_eq!(r_rst["restore_request"]["approval_status"], "pending");

    let (e_mrst, m_rst) = mcp_call(
        &client,
        &mcp_url,
        &tok_mcp,
        79,
        "nookrel.runs.request_restore",
        json!({ "project_uid": puid, "run_uid": "run-t138-http-part", "reason": "MCP restore check" }),
    )
    .await;
    assert!(!e_mrst);
    assert_eq!(m_rst["data"]["direct_mutation_performed"], false);
    assert_eq!(m_rst["data"]["approval_status"], "pending");

    // Target task remains untouched at version 1!
    let (r_chk_st, r_chk) = rest_json(
        &client,
        reqwest::Method::GET,
        &format!("{origin}/api/v1/ext/projects/{puid}/tasks/{target_task_uid}"),
        &tok_rest,
        None,
    )
    .await;
    assert_eq!(r_chk_st, 200);
    assert_eq!(r_chk["task"]["version"], 1);
    assert_eq!(r_chk["task"]["title"], "Immutable Restore Target");

    // -------------------------------------------------------------------------
    // 6. Live OAuth 2.1 `user_delegated` Ceiling (read allowed, write denied,
    //    and RFC 7009 revoke immediately blocks MCP file download!)
    // -------------------------------------------------------------------------
    let (e_oa_dl, oa_dl) = mcp_call(
        &client,
        &mcp_url,
        &tok_oauth,
        80,
        "nookrel.files.download",
        json!({ "project_uid": puid, "file_uid": file_uid }),
    )
    .await;
    assert!(!e_oa_dl);
    assert_eq!(oa_dl["identity_mode"], "user_delegated");

    let (e_oa_w, oa_w) = mcp_call(
        &client,
        &mcp_url,
        &tok_oauth,
        81,
        "nookrel.tables.create",
        json!({ "project_uid": puid, "name": "Must Be Denied", "preauth_uid": preauth_uid }),
    )
    .await;
    assert!(e_oa_w);
    assert_eq!(oa_w["code"], "FORBIDDEN");

    // Revoke OAuth access token via /oauth/revoke -> immediate 401 on /mcp files.download!
    let rev_oa = client
        .post(format!("{origin}/oauth/revoke"))
        .header("content-type", "application/json")
        .body(json!({ "token": tok_oauth }).to_string())
        .send()
        .await
        .expect("revoke oauth");
    assert_eq!(rev_oa.status().as_u16(), 200);

    let (st_oa_dead, _) = mcp_rpc(
        &client,
        &mcp_url,
        &tok_oauth,
        "en",
        &json!({
            "jsonrpc": "2.0",
            "id": 82,
            "method": "tools/call",
            "params": {
                "name": "nookrel.files.download",
                "arguments": { "project_uid": puid, "file_uid": file_uid }
            }
        }),
    )
    .await;
    assert_eq!(st_oa_dead, 401);

    server_handle.abort();
}

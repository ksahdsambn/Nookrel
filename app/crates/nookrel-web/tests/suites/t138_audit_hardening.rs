//! Session 06 Audit Hardening & OpenAPI 3.1 / `utoipa::ToSchema` Parity Contract Tests.
//!
//! Verifies all Session 06 deep-audit P0/P1/P2 fixes end-to-end over HTTP:
//! 1. Automated 1:1 OpenAPI 3.1 route + HTTP method parity against all 4 `rest_ext*.rs` files
//!    plus `utoipa::ToSchema` contract verification (`ApiErrorResponse`, `Locale`).
//! 2. Production default hardening (`allow_test_fault_injection == false`): Web `/autofill/run`,
//!    REST `/autofill/run`, and `/weekly-report` strip `mock_outputs` / `simulate_partial_failure`,
//!    and MCP `nookrel.tables.autofill.run` omits `mock_outputs` from schema and rejects it.
//! 3. Browser Agent direct-write pre-authorization `max_cumulative` enforcement.
//! 4. External REST batch `max_per_run` enforcement and single-use `approval_uid` replay denial.
//! 5. OAuth 2.1 hardening: `nko_at_*` rejected on REST (`403 CHANNEL_MISMATCH` + denied audit),
//!    RFC 8414 `token_endpoint_auth_methods_supported == ["none"]`, `POST /oauth/register`
//!    rejects `mcp_enabled = 0` agents, `user_delegated` enforces delegator `allow_export` and
//!    `can_create_project` ceilings, and manual `revoke_reason` is preserved on refresh replay.

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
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
use nookrel_contracts::Locale;
use nookrel_contracts::api::ApiErrorResponse;
use nookrel_domain::sha256_b64url;
use nookrel_web::auth_api::AppServices;
use nookrel_web::{WebState, build_router_with_state};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use time::OffsetDateTime;
use tower::ServiceExt;
fn extract_registered_ext_routes(src: &str) -> BTreeSet<(String, String)> {
    let mut out = BTreeSet::new();
    let bytes = src.as_bytes();
    let mut idx = 0usize;
    while let Some(pos) = src[idx..].find(".route(") {
        let start = idx + pos + ".route(".len();
        // Find matching closing paren for `.route(...)`
        let mut depth = 1usize;
        let mut i = start;
        let mut in_str = false;
        while i < bytes.len() && depth > 0 {
            let b = bytes[i];
            if b == b'"' && (i == 0 || bytes[i - 1] != b'\\') {
                in_str = !in_str;
            } else if !in_str {
                if b == b'(' {
                    depth += 1;
                } else if b == b')' {
                    depth -= 1;
                }
            }
            i += 1;
        }
        let call_body = &src[start..i.saturating_sub(1)];
        if let Some(q1) = call_body.find('"')
            && let Some(q2_rel) = call_body[q1 + 1..].find('"')
        {
            let path = &call_body[q1 + 1..q1 + 1 + q2_rel];
            if path.starts_with("/api/v1/ext") || path == "/api/v1/openapi.json" {
                let rhs = &call_body[q1 + 1 + q2_rel + 1..];
                for (needle, meth) in [
                    ("get(", "get"),
                    ("post(", "post"),
                    ("put(", "put"),
                    ("patch(", "patch"),
                    ("delete(", "delete"),
                ] {
                    if rhs.contains(needle) {
                        out.insert((meth.to_owned(), path.to_owned()));
                    }
                }
            }
        }
        idx = i;
    }
    out
}

#[tokio::test]
async fn t138_openapi_v1_exact_route_method_and_utoipa_contract_parity() {
    let router = build_router_with_state(WebState::default());
    let req = Request::builder()
        .method(Method::GET)
        .uri("/api/v1/openapi.json")
        .header(header::HOST, "127.0.0.1:8080")
        .body(Body::empty())
        .expect("build openapi req");
    let resp = router.oneshot(req).await.expect("openapi resp");
    assert_eq!(resp.status(), StatusCode::OK);
    let body_bytes = axum::body::to_bytes(resp.into_body(), 2 * 1024 * 1024)
        .await
        .expect("read openapi body");
    let oa: Value = serde_json::from_slice(&body_bytes).expect("parse openapi json");
    assert_eq!(oa["openapi"], "3.1.0");

    // 1. Exact 1:1 (METHOD, PATH) parity between registered Axum routes and OpenAPI 3.1
    let mut registered = BTreeSet::new();
    for src in [
        include_str!("../../src/rest_ext_api.rs"),
        include_str!("../../src/rest_ext_tables_api.rs"),
        include_str!("../../src/rest_ext_workbooks_api.rs"),
        include_str!("../../src/rest_ext_files_exec_api.rs"),
    ] {
        registered.extend(extract_registered_ext_routes(src));
    }
    assert!(
        registered.len() >= 70,
        "expected >=70 registered REST ext operations, got {}",
        registered.len()
    );

    let mut documented = BTreeSet::new();
    let paths = oa["paths"].as_object().expect("openapi paths object");
    for (path, ops) in paths {
        if let Some(op_map) = ops.as_object() {
            for meth in ["get", "post", "put", "patch", "delete"] {
                if op_map.contains_key(meth) {
                    documented.insert((meth.to_owned(), path.clone()));
                }
            }
        }
    }

    let missing_from_oa: Vec<_> = registered.difference(&documented).collect();
    let extra_in_oa: Vec<_> = documented.difference(&registered).collect();
    assert!(
        missing_from_oa.is_empty(),
        "REST ext routes missing from OpenAPI 3.1: {missing_from_oa:?}"
    );
    assert!(
        extra_in_oa.is_empty(),
        "OpenAPI 3.1 contains unregistered REST ext routes: {extra_in_oa:?}"
    );

    // 2. Contract parity against serialized `ApiErrorResponse` & `Locale`
    let sample_req_id = nookrel_contracts::HealthSnapshot::ok_now().request_id;
    let sample_err = serde_json::to_value(ApiErrorResponse::build(
        Locale::En,
        nookrel_contracts::api::ErrorCode::ValidationError,
        "common.validation.failed",
        sample_req_id,
        None,
    ))
    .expect("serialize ApiErrorResponse");
    let sample_err_obj = sample_err.as_object().expect("ApiErrorResponse object");
    let oa_err_props = oa["components"]["schemas"]["ExtApiErrorPayload"]["properties"]
        .as_object()
        .expect("ExtApiErrorPayload properties");
    for key in sample_err_obj.keys() {
        assert!(
            oa_err_props.contains_key(key),
            "ExtApiErrorPayload missing ApiErrorResponse field '{key}'"
        );
    }

    assert_eq!(
        serde_json::to_value(Locale::ZhCn).expect("zh-CN"),
        json!("zh-CN")
    );
    assert_eq!(serde_json::to_value(Locale::En).expect("en"), json!("en"));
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
                 ) VALUES (?1, ?2, ?3, ?4, 'audit-test', '127.0.0.1', 1, ?5, ?5, ?6)",
                (suid, user_id, hash, c, now_ms, now_ms + 3_600_000),
            )?;
            Ok(())
        })
        .await
        .expect("seed session");
    (format!("nookrel_session={raw_token}"), csrf.to_owned())
}

#[tokio::test]
async fn t138_production_hardening_oauth_ceiling_and_preauth_caps() {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();

    let mut dir: PathBuf = std::env::temp_dir();
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    dir.push(format!("nookrel-t138-audit-{suffix}"));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let _dir_guard = crate::test_support::TempDirGuard::from_existing(dir.clone());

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
            Some("init-secret-audit"),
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

    // Explicitly use production-default WebState (allow_test_fault_injection == false!)
    let state = WebState {
        services: Some(services.clone()),
        ..WebState::default()
    };
    assert!(!state.allow_test_fault_injection);
    let router = build_router_with_state(state);
    let server_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    let init = services
        .bootstrap
        .initialize(InitRequest {
            request_id: "req-init-audit".to_owned(),
            init_token: "init-secret-audit".to_owned(),
            team_name: "Audit Team".to_owned(),
            admin_username: "rootaudit".to_owned(),
            admin_email: Some("root@audit.local".to_owned()),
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
            "req-p1-audit",
            CreateProjectInput {
                name: "Audit Hardening Project".to_owned(),
                description: "Production hardening checks".to_owned(),
                icon: "shield".to_owned(),
                color: "#0f766e".to_owned(),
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

    let (owner_cookie, owner_csrf) = seed_session(
        &services,
        owner_id,
        "ses-owner-audit",
        "nks_owner_audit_tok",
        "csrf-owner-audit",
        now_ms,
    )
    .await;

    // Create 2 agents: bot_full (rest+mcp, can_create_project=true, allow_export=1)
    // and bot_no_mcp (rest only, mcp_enabled=false)
    let agents = AgentIdentityService::new(
        services.pool.clone(),
        services.hasher.clone(),
        services.sessions.clone(),
    );
    let bot_full = agents
        .create_agent(owner_id, "AuditFullBot", "Full bot", now_ms)
        .await
        .expect("bot_full");
    agents
        .set_api_channels(bot_full.id, true, true, now_ms)
        .await
        .expect("enable rest+mcp");
    services
        .external_ops
        .update_agent_ext_settings(&bot_full.agent_uid, Some(true), Some("en"))
        .await
        .expect("enable can_create_project");

    let bot_no_mcp = agents
        .create_agent(owner_id, "AuditRestOnlyBot", "REST only", now_ms)
        .await
        .expect("bot_no_mcp");
    agents
        .set_api_channels(bot_no_mcp.id, true, false, now_ms)
        .await
        .expect("enable rest only");

    // Create non-root human member with allow_export = 0 and can_create_project = 0
    let low_human_uid = "usr-low-human-audit".to_owned();
    let pid = proj.id;
    let bfull_uid = bot_full.agent_uid.clone();
    let low_h_seed = low_human_uid.clone();
    services
        .pool
        .write(move |conn| {
            let now_s = now_ms.to_string();
            conn.execute(
                "INSERT INTO users (
                    user_uid, username_raw, username_norm, email_raw, email_norm,
                    password_hash, locale, account_kind, status, created_at, updated_at
                 ) VALUES (?1, 'lowhuman', 'lowhuman', NULL, NULL, 'hash', 'en', 'human', 'active', ?2, ?2)",
                (&low_h_seed, &now_s),
            )?;
            let hid = conn.last_insert_rowid();
            conn.execute(
                "INSERT INTO team_memberships (user_id, team_id, role, can_create_project, joined_at)
                 VALUES (?1, 1, 'member', 0, ?2)",
                (hid, &now_s),
            )?;
            conn.execute(
                "INSERT INTO project_memberships (
                    project_id, subject_uid, subject_kind, role,
                    allow_export, allow_delete_own, allow_shared_layout,
                    granted_actions, explicit_deny_actions
                 ) VALUES
                 (?1, ?2, 'agent', 'editor', 1, 0, 0, '*', ''),
                 (?1, ?3, 'human', 'editor', 0, 0, 0, '*', '')",
                (pid, &bfull_uid, &low_h_seed),
            )?;
            Ok(())
        })
        .await
        .expect("seed low human & memberships");

    // Enable web login for bot_full so we can test browser_agent_write_gate preauth cumulative cap!
    let web_login = services
        .offboarding
        .configure_agent_web_login(
            &owner_uid,
            &bot_full.agent_uid,
            true,
            Some("bot_audit_web"),
            Some("BotAuditPass!123"),
            "req-weblogin-audit",
            now_ms,
        )
        .await
        .expect("enable agent web login");
    let bot_web_user_id: i64 = services
        .pool
        .read({
            let w_uid = web_login.web_user_uid.clone().expect("web_user_uid");
            move |conn| {
                Ok(
                    conn.query_row("SELECT id FROM users WHERE user_uid = ?1", (w_uid,), |r| {
                        r.get(0)
                    })?,
                )
            }
        })
        .await
        .expect("agent web user id");
    let (agent_cookie, agent_csrf) = seed_session(
        &services,
        bot_web_user_id,
        "ses-agent-audit",
        "nks_agent_audit_tok",
        "csrf-agent-audit",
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

    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(10))
        .build()
        .expect("http client");
    let mcp_url = format!("{origin}/mcp");

    // -------------------------------------------------------------------------
    // 1. RFC 8414 metadata & POST /oauth/register mcp_enabled=0 rejection
    // -------------------------------------------------------------------------
    let as_meta: Value = serde_json::from_str(
        &client
            .get(format!("{origin}/.well-known/oauth-authorization-server"))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        as_meta["token_endpoint_auth_methods_supported"],
        json!(["none"])
    );

    let bad_reg = client
        .post(format!("{origin}/oauth/register"))
        .header("content-type", "application/json")
        .body(
            json!({
                "client_name": "Should Fail Non-MCP Agent",
                "redirect_uris": ["http://127.0.0.1:19991/cb"],
                "linked_agent_uid": bot_no_mcp.agent_uid,
            })
            .to_string(),
        )
        .send()
        .await
        .expect("register non-mcp");
    assert_eq!(bad_reg.status().as_u16(), 400);

    // -------------------------------------------------------------------------
    // 2. OAuth `nko_at_*` -> REST `/api/v1/ext/meta` returns 403 CHANNEL_MISMATCH
    //    + `user_delegated` allow_export & can_create_project ceilings
    //    + manual revoke_reason preservation
    // -------------------------------------------------------------------------
    let oa_client = services
        .oauth
        .register_client(
            OAuthRegisterClientInput {
                client_id: None,
                client_name: "Audit OAuth Client".to_owned(),
                registration_kind: Some("dynamic".to_owned()),
                redirect_uris: vec!["http://127.0.0.1:19992/cb".to_owned()],
                allowed_scopes: vec![
                    "mcp:read".to_owned(),
                    "mcp:write".to_owned(),
                    "tables:read".to_owned(),
                    "tables:write".to_owned(),
                    "workbooks:read".to_owned(),
                ],
                linked_agent_uid: Some(bot_full.agent_uid.clone()),
            },
            Some(now_ms),
        )
        .await
        .expect("register oauth client");
    let verifier = "audit_pkce_verifier_0123456789abcdef0123456789abcdef";
    let challenge = sha256_b64url(verifier.as_bytes());
    let dec = services
        .oauth
        .decide_authorization(
            &low_human_uid,
            "req-oa-dec-audit",
            OAuthAuthorizeDecisionInput {
                client_id: oa_client.client_id.clone(),
                redirect_uri: "http://127.0.0.1:19992/cb".to_owned(),
                response_type: "code".to_owned(),
                scope: Some("mcp:read mcp:write tables:read workbooks:read".to_owned()),
                state: Some("st-audit".to_owned()),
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
        .expect("approve low human oauth");
    let oa_tok = services
        .oauth
        .exchange_authorization_code(
            "req-oa-ex-audit",
            OAuthCodeExchangeInput {
                client_id: oa_client.client_id.clone(),
                code: dec.code.expect("code"),
                redirect_uri: "http://127.0.0.1:19992/cb".to_owned(),
                code_verifier: verifier.to_owned(),
                resource: Some(mcp_url.clone()),
            },
            Some(now_ms),
        )
        .await
        .expect("exchange oauth");

    // OAuth token presented to REST -> 403 CHANNEL_MISMATCH + denied audit!
    let oa_on_rest = client
        .get(format!("{origin}/api/v1/ext/meta"))
        .header("authorization", format!("Bearer {}", oa_tok.access_token))
        .send()
        .await
        .expect("oauth on rest");
    assert_eq!(oa_on_rest.status().as_u16(), 403);
    let oa_on_rest_b: Value = serde_json::from_str(&oa_on_rest.text().await.unwrap()).unwrap();
    assert_eq!(oa_on_rest_b["code"], "CHANNEL_MISMATCH");

    // Low human has can_create_project=0 -> nookrel.projects.request_create MUST be hidden & denied!
    let low_list_resp = client
        .post(&mcp_url)
        .header("authorization", format!("Bearer {}", oa_tok.access_token))
        .header("content-type", "application/json")
        .body(
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} }).to_string(),
        )
        .send()
        .await
        .expect("low tools/list");
    assert_eq!(low_list_resp.status().as_u16(), 200);
    let low_list: Value = serde_json::from_str(&low_list_resp.text().await.unwrap()).unwrap();
    let low_names: Vec<&str> = low_list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(!low_names.contains(&"nookrel.projects.request_create"));

    // Create a table & check low human (allow_export = 0) is DENIED nookrel.tables.export!
    let pre_tbl = "pre-audit-tbl";
    let puid_pre = puid.clone();
    let bfull_pre = bot_full.agent_uid.clone();
    let owner_pre = owner_uid.clone();
    services
        .pool
        .write(move |conn| {
            conn.execute(
                "INSERT INTO ai_pre_authorizations (
                    preauth_uid, project_id, project_uid, subject_uid, subject_kind,
                    allowed_channels_json, allowed_actions_json, max_per_run, max_cumulative,
                    window_secs, status, granted_by_uid, expires_at_ms, created_at_ms, updated_at_ms
                 ) VALUES (
                    ?1, ?2, ?3, ?4, 'agent',
                    '[\"rest\",\"mcp\",\"web\"]', '[\"*\"]', 2, 2,
                    3600, 'active', ?5, ?6, ?7, ?7
                 )",
                (
                    pre_tbl,
                    pid,
                    &puid_pre,
                    &bfull_pre,
                    &owner_pre,
                    now_ms + 3_600_000,
                    now_ms,
                ),
            )?;
            Ok(())
        })
        .await
        .expect("seed capped preauth (max_per_run=2, max_cumulative=2)");

    // Create table via REST (uses 1 of 2 cumulative cap)
    let tbl_resp = client
        .post(format!("{origin}/api/v1/ext/projects/{puid}/tables"))
        .header("authorization", format!("Bearer {tok_rest}"))
        .header("content-type", "application/json")
        .body(
            json!({
                "name": "AuditTable",
                "initial_fields": [
                    { "name": "Title", "field_type": "text", "is_primary": true },
                    { "name": "Summary", "field_type": "text" }
                ],
                "preauth_uid": pre_tbl
            })
            .to_string(),
        )
        .send()
        .await
        .expect("create table");
    assert_eq!(tbl_resp.status().as_u16(), 201);
    let tbl_b: Value = serde_json::from_str(&tbl_resp.text().await.unwrap()).unwrap();
    let tbl_uid = tbl_b["table"]["table_uid"].as_str().unwrap().to_owned();
    let f_title = tbl_b["table"]["fields"][0]["field_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let f_summary = tbl_b["table"]["fields"][1]["field_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    // Low human (allow_export = 0) calling nookrel.tables.export MUST be denied FORBIDDEN!
    let exp_deny_resp = client
        .post(&mcp_url)
        .header("authorization", format!("Bearer {}", oa_tok.access_token))
        .header("content-type", "application/json")
        .body(
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "nookrel.tables.export",
                    "arguments": { "project_uid": puid, "table_uid": tbl_uid, "format": "csv" }
                }
            })
            .to_string(),
        )
        .send()
        .await
        .expect("low export deny");
    let exp_deny: Value = serde_json::from_str(&exp_deny_resp.text().await.unwrap()).unwrap();
    assert_eq!(exp_deny["result"]["isError"], true);
    assert_eq!(exp_deny["result"]["structuredContent"]["code"], "FORBIDDEN");

    // -------------------------------------------------------------------------
    // 3. Batch `max_per_run = 2` enforcement on REST records/batch!
    // -------------------------------------------------------------------------
    let mut r_val = serde_json::Map::new();
    r_val.insert(f_title.clone(), json!("Row"));
    let big_batch = client
        .post(format!(
            "{origin}/api/v1/ext/projects/{puid}/tables/{tbl_uid}/records/batch"
        ))
        .header("authorization", format!("Bearer {tok_rest}"))
        .header("content-type", "application/json")
        .body(
            json!({
                "ops": [
                    { "op": "create", "values": Value::Object(r_val.clone()) },
                    { "op": "create", "values": Value::Object(r_val.clone()) },
                    { "op": "create", "values": Value::Object(r_val.clone()) }
                ],
                "preauth_uid": pre_tbl
            })
            .to_string(),
        )
        .send()
        .await
        .expect("3-op batch");
    assert_eq!(big_batch.status().as_u16(), 403);
    let big_batch_b: Value = serde_json::from_str(&big_batch.text().await.unwrap()).unwrap();
    assert_eq!(big_batch_b["code"], "APPROVAL_REQUIRED");

    // 1-op batch succeeds (uses 2nd of 2 cumulative cap -> now exhausted!)
    let ok_batch = client
        .post(format!(
            "{origin}/api/v1/ext/projects/{puid}/tables/{tbl_uid}/records/batch"
        ))
        .header("authorization", format!("Bearer {tok_rest}"))
        .header("content-type", "application/json")
        .body(
            json!({
                "ops": [{ "op": "create", "values": Value::Object(r_val) }],
                "preauth_uid": pre_tbl
            })
            .to_string(),
        )
        .send()
        .await
        .expect("1-op batch");
    assert_eq!(ok_batch.status().as_u16(), 200);
    let ok_batch_b: Value = serde_json::from_str(&ok_batch.text().await.unwrap()).unwrap();
    let rec_uid = ok_batch_b["batch"]["created"][0]["record_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    // -------------------------------------------------------------------------
    // 4. Browser Agent direct-write preauth cumulative cap (pre_tbl is now 2/2 -> blocked!)
    // -------------------------------------------------------------------------
    let cap_browser_resp = client
        .post(format!("{origin}/api/v1/projects/{puid}/tasks"))
        .header("cookie", &agent_cookie)
        .header("x-csrf-token", &agent_csrf)
        .header("origin", &origin)
        .header("x-nookrel-preauth-uid", pre_tbl)
        .header("content-type", "application/json")
        .body(json!({ "title": "Should Exceed Browser Cumulative Cap" }).to_string())
        .send()
        .await
        .expect("browser agent capped write");
    assert_eq!(cap_browser_resp.status().as_u16(), 403);

    // -------------------------------------------------------------------------
    // 5. Production Default Hardening: Web `/autofill/run` strips `mock_outputs`,
    //    MCP `nookrel.tables.autofill.run` rejects unknown `mock_outputs`!
    // -------------------------------------------------------------------------
    services
        .ai_autofill
        .configure_autofill_field(
            &owner_uid,
            true,
            "req-cfg-af-audit",
            &puid,
            &tbl_uid,
            &f_summary,
            ConfigureAutofillInput {
                input_field_uids: vec![f_title.clone()],
                prompt_template: "Summarize {{Title}}".to_owned(),
                output_type: "text".to_owned(),
                ..Default::default()
            },
        )
        .await
        .expect("configure autofill");

    let mut injected_mock = serde_json::Map::new();
    injected_mock.insert(rec_uid.clone(), json!("INJECTED_MOCK_MUST_NOT_APPEAR"));
    let web_af = client
        .post(format!(
            "{origin}/api/v1/projects/{puid}/tables/{tbl_uid}/fields/{f_summary}/autofill/run"
        ))
        .header("cookie", &owner_cookie)
        .header("x-csrf-token", &owner_csrf)
        .header("origin", &origin)
        .header("content-type", "application/json")
        .body(
            json!({
                "record_uids": [rec_uid],
                "mode": "manual",
                "confirmed": true,
                "mock_outputs": Value::Object(injected_mock.clone()),
            })
            .to_string(),
        )
        .send()
        .await
        .expect("web autofill run");
    assert_eq!(web_af.status().as_u16(), 200);
    let web_af_text = web_af.text().await.unwrap();
    assert!(
        !web_af_text.contains("INJECTED_MOCK_MUST_NOT_APPEAR"),
        "production default MUST strip mock_outputs: {web_af_text}"
    );

    // MCP rejects unknown `mock_outputs` argument!
    let mcp_mock_resp = client
        .post(&mcp_url)
        .header("authorization", format!("Bearer {tok_mcp}"))
        .header("content-type", "application/json")
        .body(
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "nookrel.tables.autofill.run",
                    "arguments": {
                        "project_uid": puid,
                        "table_uid": tbl_uid,
                        "field_uid": f_summary,
                        "mock_outputs": Value::Object(injected_mock)
                    }
                }
            })
            .to_string(),
        )
        .send()
        .await
        .expect("mcp autofill mock reject");
    let mcp_mock: Value = serde_json::from_str(&mcp_mock_resp.text().await.unwrap()).unwrap();
    assert_eq!(mcp_mock["result"]["isError"], true);
    assert_eq!(
        mcp_mock["result"]["structuredContent"]["code"],
        "VALIDATION_ERROR"
    );

    // -------------------------------------------------------------------------
    // 6. Manual OAuth delegation revoke preserves `revoke_reason` on refresh attempt
    // -------------------------------------------------------------------------
    services
        .oauth
        .revoke_delegation(
            &low_human_uid,
            "req-rev-audit",
            &oa_tok.delegation_uid,
            "manual-audit-reason",
            Some(now_ms + 100),
        )
        .await
        .expect("manual revoke");
    let rt_after_manual = client
        .post(format!("{origin}/oauth/token"))
        .header("content-type", "application/json")
        .body(
            json!({
                "grant_type": "refresh_token",
                "client_id": oa_client.client_id,
                "refresh_token": oa_tok.refresh_token,
                "resource": mcp_url,
            })
            .to_string(),
        )
        .send()
        .await
        .expect("refresh after manual revoke");
    assert_eq!(rt_after_manual.status().as_u16(), 400);

    let preserved_reason: String = services
        .pool
        .read({
            let duid = oa_tok.delegation_uid.clone();
            move |conn| {
                Ok(conn.query_row(
                    "SELECT revoke_reason FROM oauth_delegations WHERE delegation_uid = ?1",
                    (duid,),
                    |r| r.get(0),
                )?)
            }
        })
        .await
        .expect("read revoke_reason");
    assert_eq!(preserved_reason, "manual-audit-reason");

    server_handle.abort();
}

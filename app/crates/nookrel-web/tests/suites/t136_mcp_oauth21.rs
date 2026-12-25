//! T136: OAuth 2.1 + PKCE `S256`, RFC 9728/8414 Metadata, Human Consent API,
//! RFC 8707 Audience Binding, Rotating Refresh Reuse Detection, RFC 7009 Revocation,
//! Live Delegator Ceiling, and `user_delegated` vs `independent_service` HTTP Integration Tests.

use nookrel_adapters::agent_identity::AgentIdentityService;
use nookrel_adapters::bootstrap::InitRequest;
use nookrel_adapters::credentials::TokenChannel;
use nookrel_adapters::db::DbPool;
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

fn pkce_pair(seed: &str) -> (String, String) {
    let verifier = format!("{seed}_verifier_0123456789abcdef0123456789abcdef");
    let challenge = sha256_b64url(verifier.as_bytes());
    (verifier, challenge)
}

fn form_encode(pairs: &[(&str, &str)]) -> String {
    fn enc(s: &str) -> String {
        let mut out = String::with_capacity(s.len());
        for b in s.bytes() {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
                out.push(b as char);
            } else {
                out.push_str(&format!("%{b:02X}"));
            }
        }
        out
    }
    pairs
        .iter()
        .map(|(k, v)| format!("{}={}", enc(k), enc(v)))
        .collect::<Vec<_>>()
        .join("&")
}

async fn seed_session_cookie(
    services: &AppServices,
    user_id: i64,
    session_uid: &str,
    raw_token: &str,
    csrf_token: &str,
    now_ms: i64,
) -> (String, String) {
    let tok_hash = sha256_b64url(raw_token.as_bytes());
    let suid = session_uid.to_owned();
    let csrf = csrf_token.to_owned();
    services
        .pool
        .write(move |conn| {
            conn.execute(
                "INSERT INTO sessions (
                    session_uid, user_id, token_hash, csrf_token, device_label, source_ip,
                    auth_generation, last_reauth_at_ms, created_at_ms, expires_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, 't136-test', '127.0.0.1', 1, ?5, ?5, ?6)",
                (suid, user_id, tok_hash, csrf, now_ms, now_ms + 3_600_000),
            )?;
            Ok(())
        })
        .await
        .expect("seed session");
    (
        format!("nookrel_session={raw_token}"),
        csrf_token.to_owned(),
    )
}

async fn post_mcp(
    client: &reqwest::Client,
    mcp_url: &str,
    token: &str,
    body: &Value,
) -> (u16, Value) {
    let resp = client
        .post(mcp_url)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream")
        .header("x-nookrel-locale", "en")
        .body(body.to_string())
        .send()
        .await
        .expect("send mcp");
    let status = resp.status().as_u16();
    let text = resp.text().await.expect("read mcp body");
    let val = serde_json::from_str(&text).unwrap_or_else(|_| json!({ "raw": text }));
    (status, val)
}

#[tokio::test]
async fn t136_oauth21_pkce_audience_rotation_reuse_revocation_and_live_delegator_ceiling() {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();

    let mut dir: PathBuf = std::env::temp_dir();
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    dir.push(format!("nookrel-t136-oauth-{suffix}"));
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
            Some("init-secret-t136"),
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
            request_id: "req-init-136".to_owned(),
            init_token: "init-secret-t136".to_owned(),
            team_name: "T136 OAuth Team".to_owned(),
            admin_username: "rootadmin136".to_owned(),
            admin_email: Some("root@t136.local".to_owned()),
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
            "req-p1-136",
            CreateProjectInput {
                name: "OAuth Delegated Project".to_owned(),
                description: "Project for T136 OAuth 2.1 testing".to_owned(),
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
        .expect("create project");

    // Create MCP-enabled Agent + enable web login so we can verify Agent web session is blocked!
    let agents = AgentIdentityService::new(
        services.pool.clone(),
        services.hasher.clone(),
        services.sessions.clone(),
    );
    let agent = agents
        .create_agent(
            owner_id,
            "T136 OAuth MCP Agent",
            "OAuth delegated MCP agent",
            now_ms,
        )
        .await
        .expect("create agent");
    agents
        .set_api_channels(agent.id, true, true, now_ms)
        .await
        .expect("enable rest+mcp");

    let p_id = proj.id;
    let a_uid = agent.agent_uid.clone();
    services
        .pool
        .write(move |conn| {
            conn.execute(
                "INSERT INTO project_memberships (
                    project_id, subject_uid, subject_kind, role,
                    allow_export, allow_delete_own, allow_shared_layout,
                    granted_actions, explicit_deny_actions
                 ) VALUES (?1, ?2, 'agent', 'editor', 1, 0, 0, '[\"tasks\",\"table_records\"]', '[]')",
                (p_id, a_uid),
            )?;
            Ok(())
        })
        .await
        .expect("grant agent to project");

    // Link a web-enabled active Agent user session to prove even legitimate Agent sessions CANNOT approve OAuth consent
    let agent_row_id = agent.id;
    let agent_user_id: i64 = services
        .pool
        .write(move |conn| {
            let now_s = now_ms.to_string();
            conn.execute(
                "INSERT INTO users (
                    user_uid, username_raw, username_norm, email_raw, email_norm,
                    password_hash, locale, account_kind, status, created_at, updated_at
                 ) VALUES ('usr-agent-136', 'agentweb136', 'agentweb136', NULL, NULL, 'hash', 'en', 'agent', 'active', ?1, ?1)",
                (now_s,),
            )?;
            let uid = conn.last_insert_rowid();
            conn.execute(
                "UPDATE agents
                 SET web_user_id = ?1, web_login_enabled = 1, status = 'active', needs_owner_reconfirmation = 0
                 WHERE id = ?2",
                (uid, agent_row_id),
            )?;
            Ok(uid)
        })
        .await
        .expect("seed agent web user");

    let (human_cookie, human_csrf) = seed_session_cookie(
        &services,
        owner_id,
        "ses-human-136",
        "nks_human_136_token",
        "csrf-human-136",
        now_ms,
    )
    .await;
    let (agent_cookie, agent_csrf) = seed_session_cookie(
        &services,
        agent_user_id,
        "ses-agent-136",
        "nks_agent_136_token",
        "csrf-agent-136",
        now_ms,
    )
    .await;

    let mcp_static_tok = services
        .credentials
        .issue_agent_token(agent.id, TokenChannel::Mcp, None, 3_600_000, now_ms)
        .await
        .expect("issue static mcp token");
    let rest_tok = services
        .credentials
        .issue_agent_token(agent.id, TokenChannel::Rest, None, 3_600_000, now_ms)
        .await
        .expect("issue rest token");

    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(10))
        .build()
        .expect("http client");
    let mcp_url = format!("{origin}/mcp");

    // -------------------------------------------------------------------------
    // 1. RFC 9728 + RFC 8414 Discovery & SPA /oauth/authorize Route
    // -------------------------------------------------------------------------
    for prm_path in [
        "/.well-known/oauth-protected-resource",
        "/.well-known/oauth-protected-resource/mcp",
    ] {
        let resp = client
            .get(format!("{origin}{prm_path}"))
            .send()
            .await
            .expect("get prm");
        assert_eq!(resp.status().as_u16(), 200);
        let body: Value = serde_json::from_str(&resp.text().await.unwrap()).unwrap();
        assert_eq!(body["resource"], mcp_url);
        assert_eq!(body["authorization_servers"][0], origin);
    }

    let as_resp = client
        .get(format!("{origin}/.well-known/oauth-authorization-server"))
        .send()
        .await
        .expect("get as metadata");
    assert_eq!(as_resp.status().as_u16(), 200);
    let as_meta: Value = serde_json::from_str(&as_resp.text().await.unwrap()).unwrap();
    assert_eq!(as_meta["issuer"], origin);
    assert_eq!(
        as_meta["authorization_endpoint"],
        format!("{origin}/oauth/authorize")
    );
    assert_eq!(as_meta["token_endpoint"], format!("{origin}/oauth/token"));
    assert_eq!(
        as_meta["registration_endpoint"],
        format!("{origin}/oauth/register")
    );
    assert_eq!(
        as_meta["revocation_endpoint"],
        format!("{origin}/oauth/revoke")
    );
    assert_eq!(as_meta["code_challenge_methods_supported"][0], "S256");

    // /oauth/authorize returns SPA HTML (status 200, not 404)
    let spa_resp = client
        .get(format!("{origin}/oauth/authorize?client_id=test"))
        .send()
        .await
        .expect("get /oauth/authorize");
    assert_eq!(spa_resp.status().as_u16(), 200);
    assert!(
        spa_resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .contains("text/html")
    );

    // -------------------------------------------------------------------------
    // 2. Client Registration (`POST /oauth/register`)
    // -------------------------------------------------------------------------
    let redirect_uri = "http://127.0.0.1:19999/oauth-cb";
    let reg_resp = client
        .post(format!("{origin}/oauth/register"))
        .header("content-type", "application/json")
        .body(
            json!({
                "client_name": "T136 Official MCP Client",
                "registration_kind": "dynamic",
                "redirect_uris": [redirect_uri],
                "scope": "mcp:read tasks:read tasks:write",
                "linked_agent_uid": agent.agent_uid,
            })
            .to_string(),
        )
        .send()
        .await
        .expect("register client");
    assert_eq!(reg_resp.status().as_u16(), 201);
    let reg_body: Value = serde_json::from_str(&reg_resp.text().await.unwrap()).unwrap();
    let client_id = reg_body["client_id"]
        .as_str()
        .expect("client_id")
        .to_owned();
    assert_eq!(reg_body["linked_agent_uid"], agent.agent_uid);
    assert_eq!(reg_body["token_endpoint_auth_method"], "none");

    // -------------------------------------------------------------------------
    // 3. Human-Only Consent API (`GET .../context`, `POST .../decision`)
    // -------------------------------------------------------------------------
    let (verifier1, challenge1) = pkce_pair("t136_main");
    let ctx_query = form_encode(&[
        ("client_id", &client_id),
        ("redirect_uri", redirect_uri),
        ("response_type", "code"),
        ("scope", "mcp:read tasks:read"),
        ("state", "st-136-main"),
        ("code_challenge", &challenge1),
        ("code_challenge_method", "S256"),
        ("resource", &mcp_url),
    ]);
    let ctx_url = format!("{origin}/api/v1/oauth/authorize/context?{ctx_query}");

    // Unauthenticated -> 401
    let unauth_ctx = client.get(&ctx_url).send().await.expect("unauth ctx");
    assert_eq!(unauth_ctx.status().as_u16(), 401);

    // Agent web session -> 403 FORBIDDEN on BOTH context and decision!
    let agent_ctx = client
        .get(&ctx_url)
        .header("cookie", &agent_cookie)
        .send()
        .await
        .expect("agent ctx");
    assert_eq!(agent_ctx.status().as_u16(), 403);

    let decision_payload = json!({
        "client_id": client_id,
        "redirect_uri": redirect_uri,
        "response_type": "code",
        "scope": "mcp:read tasks:read",
        "state": "st-136-main",
        "code_challenge": challenge1,
        "code_challenge_method": "S256",
        "resource": mcp_url,
        "project_uids": [proj.project_uid],
        "decision": "approve",
    });
    let agent_dec = client
        .post(format!("{origin}/api/v1/oauth/authorize/decision"))
        .header("cookie", &agent_cookie)
        .header("x-csrf-token", &agent_csrf)
        .header("origin", &origin)
        .header("content-type", "application/json")
        .body(decision_payload.to_string())
        .send()
        .await
        .expect("agent decision");
    assert_eq!(agent_dec.status().as_u16(), 403);

    // Human session without CSRF -> 403
    let no_csrf = client
        .post(format!("{origin}/api/v1/oauth/authorize/decision"))
        .header("cookie", &human_cookie)
        .header("origin", &origin)
        .header("content-type", "application/json")
        .body(decision_payload.to_string())
        .send()
        .await
        .expect("no csrf decision");
    assert_eq!(no_csrf.status().as_u16(), 403);

    // Human context -> 200 with full client, agent, scopes, projects, expiry & risks
    let human_ctx = client
        .get(&ctx_url)
        .header("cookie", &human_cookie)
        .send()
        .await
        .expect("human ctx");
    assert_eq!(human_ctx.status().as_u16(), 200);
    let ctx_body: Value = serde_json::from_str(&human_ctx.text().await.unwrap()).unwrap();
    assert_eq!(ctx_body["context"]["client_id"], client_id);
    assert_eq!(ctx_body["context"]["agent_uid"], agent.agent_uid);
    assert_eq!(ctx_body["context"]["identity_mode"], "user_delegated");
    assert!(
        !ctx_body["context"]["requested_scopes"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(
        !ctx_body["context"]["available_projects"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(
        !ctx_body["context"]["risk_notices_zh"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(
        !ctx_body["context"]["risk_notices_en"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    // Human Deny -> 200 error=access_denied
    let deny_payload = json!({
        "client_id": client_id,
        "redirect_uri": redirect_uri,
        "response_type": "code",
        "scope": "mcp:read tasks:read",
        "state": "st-136-deny",
        "code_challenge": challenge1,
        "code_challenge_method": "S256",
        "resource": mcp_url,
        "decision": "deny",
    });
    let deny_resp = client
        .post(format!("{origin}/api/v1/oauth/authorize/decision"))
        .header("cookie", &human_cookie)
        .header("x-csrf-token", &human_csrf)
        .header("origin", &origin)
        .header("content-type", "application/json")
        .body(deny_payload.to_string())
        .send()
        .await
        .expect("human deny");
    assert_eq!(deny_resp.status().as_u16(), 200);
    let deny_body: Value = serde_json::from_str(&deny_resp.text().await.unwrap()).unwrap();
    assert_eq!(deny_body["decision"], "denied");
    assert_eq!(deny_body["error"], "access_denied");
    assert!(
        deny_body["redirect_url"]
            .as_str()
            .unwrap()
            .contains("error=access_denied")
    );

    // Human Approve -> 200 code=nko_code_*
    let approve_resp = client
        .post(format!("{origin}/api/v1/oauth/authorize/decision"))
        .header("cookie", &human_cookie)
        .header("x-csrf-token", &human_csrf)
        .header("origin", &origin)
        .header("content-type", "application/json")
        .body(decision_payload.to_string())
        .send()
        .await
        .expect("human approve");
    assert_eq!(approve_resp.status().as_u16(), 200);
    let approve_body: Value = serde_json::from_str(&approve_resp.text().await.unwrap()).unwrap();
    let code1 = approve_body["code"].as_str().expect("auth code").to_owned();
    assert!(code1.starts_with("nko_code_"));

    // -------------------------------------------------------------------------
    // 4. Token Exchange: PKCE S256, Exact redirect_uri & Single-Use Code
    // -------------------------------------------------------------------------
    let token_url = format!("{origin}/oauth/token");

    // Wrong PKCE verifier -> 400 invalid_grant
    let bad_pkce = client
        .post(&token_url)
        .header("content-type", "application/x-www-form-urlencoded")
        .body(form_encode(&[
            ("grant_type", "authorization_code"),
            ("client_id", &client_id),
            ("code", &code1),
            ("redirect_uri", redirect_uri),
            ("code_verifier", "wrong-verifier-must-fail-0123456789abcdef"),
            ("resource", &mcp_url),
        ]))
        .send()
        .await
        .expect("bad pkce");
    assert_eq!(bad_pkce.status().as_u16(), 400);
    let bad_pkce_body: Value = serde_json::from_str(&bad_pkce.text().await.unwrap()).unwrap();
    assert_eq!(bad_pkce_body["error"], "invalid_grant");

    // Exact byte-mismatch redirect_uri -> 400 invalid_grant
    let bad_redir = client
        .post(&token_url)
        .header("content-type", "application/x-www-form-urlencoded")
        .body(form_encode(&[
            ("grant_type", "authorization_code"),
            ("client_id", &client_id),
            ("code", &code1),
            ("redirect_uri", "http://127.0.0.1:19999/oauth-cb/extra"),
            ("code_verifier", &verifier1),
            ("resource", &mcp_url),
        ]))
        .send()
        .await
        .expect("bad redir");
    assert_eq!(bad_redir.status().as_u16(), 400);
    let bad_redir_body: Value = serde_json::from_str(&bad_redir.text().await.unwrap()).unwrap();
    assert_eq!(bad_redir_body["error"], "invalid_grant");

    // Valid exchange (form-urlencoded) -> 200 tokens
    let tok1_resp = client
        .post(&token_url)
        .header("content-type", "application/x-www-form-urlencoded")
        .body(form_encode(&[
            ("grant_type", "authorization_code"),
            ("client_id", &client_id),
            ("code", &code1),
            ("redirect_uri", redirect_uri),
            ("code_verifier", &verifier1),
            ("resource", &mcp_url),
        ]))
        .send()
        .await
        .expect("token exchange");
    assert_eq!(tok1_resp.status().as_u16(), 200);
    let tok1: Value = serde_json::from_str(&tok1_resp.text().await.unwrap()).unwrap();
    let at1 = tok1["access_token"].as_str().unwrap().to_owned();
    let rt1 = tok1["refresh_token"].as_str().unwrap().to_owned();
    assert!(at1.starts_with("nko_at_"));
    assert!(rt1.starts_with("nko_rt_"));
    assert_eq!(tok1["token_type"], "Bearer");
    assert_eq!(tok1["identity_mode"], "user_delegated");
    assert_eq!(tok1["resource"], mcp_url);

    // Replaying single-use auth code -> 400 invalid_grant
    let replay_code = client
        .post(&token_url)
        .header("content-type", "application/json")
        .body(
            json!({
                "grant_type": "authorization_code",
                "client_id": client_id,
                "code": code1,
                "redirect_uri": redirect_uri,
                "code_verifier": verifier1,
                "resource": mcp_url,
            })
            .to_string(),
        )
        .send()
        .await
        .expect("replay code");
    assert_eq!(replay_code.status().as_u16(), 400);

    // -------------------------------------------------------------------------
    // 5. Dual Identity Separation (`user_delegated` vs `independent_service`)
    //    + Wrong Audience Rejection + Channel Isolation
    // -------------------------------------------------------------------------
    let probe_req = json!({
        "jsonrpc": "2.0",
        "id": 101,
        "method": "tools/call",
        "params": {
            "name": "nookrel.diag.progress_probe",
            "arguments": { "steps": 1, "step_delay_ms": 0, "label": "identity-check" }
        }
    });
    let (st_del, body_del) = post_mcp(&client, &mcp_url, &at1, &probe_req).await;
    assert_eq!(st_del, 200);
    assert_eq!(
        body_del["result"]["structuredContent"]["identity_mode"],
        "user_delegated"
    );
    assert_eq!(
        body_del["result"]["structuredContent"]["delegated_user_uid"],
        owner_uid
    );

    let (st_ind, body_ind) = post_mcp(
        &client,
        &mcp_url,
        &mcp_static_tok.raw_token_once,
        &probe_req,
    )
    .await;
    assert_eq!(st_ind, 200);
    assert_eq!(
        body_ind["result"]["structuredContent"]["identity_mode"],
        "independent_service"
    );

    // REST token on /mcp still 403 CHANNEL_MISMATCH
    let (st_rest, body_rest) =
        post_mcp(&client, &mcp_url, &rest_tok.raw_token_once, &probe_req).await;
    assert_eq!(st_rest, 403);
    assert_eq!(body_rest["code"], "CHANNEL_MISMATCH");

    // Wrong RFC 8707 audience rejected upfront at authorize (400 INVALID_TARGET)
    // AND wrong resource_audience on an access token rejected at /mcp (403 INVALID_AUDIENCE)!
    let (verifier_aud, challenge_aud) = pkce_pair("t136_aud");
    let wrong_aud = "https://wrong-resource.invalid/mcp";
    let aud_dec = client
        .post(format!("{origin}/api/v1/oauth/authorize/decision"))
        .header("cookie", &human_cookie)
        .header("x-csrf-token", &human_csrf)
        .header("origin", &origin)
        .header("content-type", "application/json")
        .body(
            json!({
                "client_id": client_id,
                "redirect_uri": redirect_uri,
                "response_type": "code",
                "scope": "mcp:read",
                "state": "st-aud",
                "code_challenge": challenge_aud,
                "code_challenge_method": "S256",
                "resource": wrong_aud,
                "project_uids": [proj.project_uid],
                "decision": "approve",
            })
            .to_string(),
        )
        .send()
        .await
        .expect("approve wrong aud");
    assert_eq!(aud_dec.status().as_u16(), 400);
    let aud_dec_body: Value = serde_json::from_str(&aud_dec.text().await.unwrap()).unwrap();
    assert_eq!(aud_dec_body["code"], "INVALID_TARGET");

    // Also mint a valid token and rebind its stored audience to another resource -> 403 INVALID_AUDIENCE on /mcp
    let aud_ok_dec = client
        .post(format!("{origin}/api/v1/oauth/authorize/decision"))
        .header("cookie", &human_cookie)
        .header("x-csrf-token", &human_csrf)
        .header("origin", &origin)
        .header("content-type", "application/json")
        .body(
            json!({
                "client_id": client_id,
                "redirect_uri": redirect_uri,
                "response_type": "code",
                "scope": "mcp:read",
                "state": "st-aud-ok",
                "code_challenge": challenge_aud,
                "code_challenge_method": "S256",
                "resource": mcp_url,
                "project_uids": [proj.project_uid],
                "decision": "approve",
            })
            .to_string(),
        )
        .send()
        .await
        .expect("approve valid aud for rebind test");
    assert_eq!(aud_ok_dec.status().as_u16(), 200);
    let aud_ok_body: Value = serde_json::from_str(&aud_ok_dec.text().await.unwrap()).unwrap();
    let code_aud = aud_ok_body["code"].as_str().unwrap();
    let tok_aud_resp = client
        .post(&token_url)
        .header("content-type", "application/json")
        .body(
            json!({
                "grant_type": "authorization_code",
                "client_id": client_id,
                "code": code_aud,
                "redirect_uri": redirect_uri,
                "code_verifier": verifier_aud,
                "resource": mcp_url,
            })
            .to_string(),
        )
        .send()
        .await
        .expect("exchange aud token");
    assert_eq!(tok_aud_resp.status().as_u16(), 200);
    let tok_aud: Value = serde_json::from_str(&tok_aud_resp.text().await.unwrap()).unwrap();
    let at_wrong_aud = tok_aud["access_token"].as_str().unwrap().to_owned();
    let at_wrong_hash = sha256_b64url(at_wrong_aud.as_bytes());
    services
        .pool
        .write(move |conn| {
            conn.execute(
                "UPDATE oauth_tokens SET resource_audience = 'https://wrong-resource.invalid/mcp' WHERE token_hash = ?1",
                (at_wrong_hash,),
            )?;
            Ok(())
        })
        .await
        .expect("rebind token audience");
    let (st_aud, body_aud) = post_mcp(&client, &mcp_url, &at_wrong_aud, &probe_req).await;
    assert_eq!(st_aud, 403);
    assert_eq!(body_aud["code"], "INVALID_AUDIENCE");

    // -------------------------------------------------------------------------
    // 6. Refresh Token Rotation & Reuse-Detection Family Revocation
    // -------------------------------------------------------------------------
    let rot_resp = client
        .post(&token_url)
        .header("content-type", "application/x-www-form-urlencoded")
        .body(form_encode(&[
            ("grant_type", "refresh_token"),
            ("client_id", &client_id),
            ("refresh_token", &rt1),
            ("resource", &mcp_url),
        ]))
        .send()
        .await
        .expect("rotate refresh");
    assert_eq!(rot_resp.status().as_u16(), 200);
    let rot_body: Value = serde_json::from_str(&rot_resp.text().await.unwrap()).unwrap();
    let at2 = rot_body["access_token"].as_str().unwrap().to_owned();
    let rt2 = rot_body["refresh_token"].as_str().unwrap().to_owned();
    assert_ne!(at2, at1);
    assert_ne!(rt2, rt1);

    let (st_at2, _) = post_mcp(&client, &mcp_url, &at2, &probe_req).await;
    assert_eq!(st_at2, 200);

    // Replay old rotated rt1 -> 400 invalid_grant + ENTIRE family revoked!
    let reuse_resp = client
        .post(&token_url)
        .header("content-type", "application/x-www-form-urlencoded")
        .body(form_encode(&[
            ("grant_type", "refresh_token"),
            ("client_id", &client_id),
            ("refresh_token", &rt1),
            ("resource", &mcp_url),
        ]))
        .send()
        .await
        .expect("reuse old refresh");
    assert_eq!(reuse_resp.status().as_u16(), 400);
    let reuse_body: Value = serde_json::from_str(&reuse_resp.text().await.unwrap()).unwrap();
    assert_eq!(reuse_body["error"], "invalid_grant");

    // Rotated at2 AND rt2 are BOTH immediately invalid!
    let (st_at2_dead, _) = post_mcp(&client, &mcp_url, &at2, &probe_req).await;
    assert_eq!(st_at2_dead, 401);

    let rt2_dead = client
        .post(&token_url)
        .header("content-type", "application/x-www-form-urlencoded")
        .body(form_encode(&[
            ("grant_type", "refresh_token"),
            ("client_id", &client_id),
            ("refresh_token", &rt2),
            ("resource", &mcp_url),
        ]))
        .send()
        .await
        .expect("use revoked rt2");
    assert_eq!(rt2_dead.status().as_u16(), 400);

    let reuse_audit_count: i64 = services
        .pool
        .read(|conn| {
            let c: i64 = conn.query_row(
                "SELECT COUNT(*) FROM audit_logs WHERE action = 'oauth.refresh_reuse_detected'",
                (),
                |r| r.get(0),
            )?;
            Ok(c)
        })
        .await
        .expect("count reuse audits");
    assert!(reuse_audit_count >= 1);

    // -------------------------------------------------------------------------
    // 7. RFC 7009 `/oauth/revoke` & Human Delegation Revocation API
    // -------------------------------------------------------------------------
    let issue_fresh_token = |tag: &'static str| {
        let client = client.clone();
        let origin = origin.clone();
        let client_id = client_id.clone();
        let mcp_url = mcp_url.clone();
        let human_cookie = human_cookie.clone();
        let human_csrf = human_csrf.clone();
        let proj_uid = proj.project_uid.clone();
        async move {
            let (v, c) = pkce_pair(tag);
            let dec = client
                .post(format!("{origin}/api/v1/oauth/authorize/decision"))
                .header("cookie", &human_cookie)
                .header("x-csrf-token", &human_csrf)
                .header("origin", &origin)
                .header("content-type", "application/json")
                .body(
                    json!({
                        "client_id": client_id,
                        "redirect_uri": redirect_uri,
                        "response_type": "code",
                        "scope": "mcp:read tasks:read",
                        "state": tag,
                        "code_challenge": c,
                        "code_challenge_method": "S256",
                        "resource": mcp_url,
                        "project_uids": [proj_uid],
                        "decision": "approve",
                    })
                    .to_string(),
                )
                .send()
                .await
                .expect("approve");
            let dec_b: Value = serde_json::from_str(&dec.text().await.unwrap()).unwrap();
            let code = dec_b["code"].as_str().unwrap();
            let tr = client
                .post(format!("{origin}/oauth/token"))
                .header("content-type", "application/json")
                .body(
                    json!({
                        "grant_type": "authorization_code",
                        "client_id": client_id,
                        "code": code,
                        "redirect_uri": redirect_uri,
                        "code_verifier": v,
                        "resource": mcp_url,
                    })
                    .to_string(),
                )
                .send()
                .await
                .expect("exchange");
            let tb: Value = serde_json::from_str(&tr.text().await.unwrap()).unwrap();
            (
                tb["access_token"].as_str().unwrap().to_owned(),
                tb["delegation_uid"].as_str().unwrap().to_owned(),
            )
        }
    };

    // RFC 7009 revoke
    let (at3, _del3) = issue_fresh_token("t136_rfc7009").await;
    let rev_resp = client
        .post(format!("{origin}/oauth/revoke"))
        .header("content-type", "application/x-www-form-urlencoded")
        .body(form_encode(&[("token", &at3)]))
        .send()
        .await
        .expect("rfc7009 revoke");
    assert_eq!(rev_resp.status().as_u16(), 200);
    let rev_b: Value = serde_json::from_str(&rev_resp.text().await.unwrap()).unwrap();
    assert_eq!(rev_b["revoked"], true);
    let (st_at3_dead, _) = post_mcp(&client, &mcp_url, &at3, &probe_req).await;
    assert_eq!(st_at3_dead, 401);

    // Human delegation list & revoke
    let (at4, del4) = issue_fresh_token("t136_del_revoke").await;
    let list_dels = client
        .get(format!("{origin}/api/v1/oauth/delegations"))
        .header("cookie", &human_cookie)
        .send()
        .await
        .expect("list delegations");
    assert_eq!(list_dels.status().as_u16(), 200);
    let dels_body: Value = serde_json::from_str(&list_dels.text().await.unwrap()).unwrap();
    assert!(
        dels_body["delegations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["delegation_uid"] == del4)
    );

    let rev_del = client
        .post(format!("{origin}/api/v1/oauth/delegations/{del4}/revoke"))
        .header("cookie", &human_cookie)
        .header("x-csrf-token", &human_csrf)
        .header("origin", &origin)
        .header("content-type", "application/json")
        .body(json!({ "reason": "user-revoked-t136" }).to_string())
        .send()
        .await
        .expect("revoke delegation");
    assert_eq!(rev_del.status().as_u16(), 200);
    let (st_at4_dead, _) = post_mcp(&client, &mcp_url, &at4, &probe_req).await;
    assert_eq!(st_at4_dead, 401);

    // -------------------------------------------------------------------------
    // 8. Live Delegator Permission Ceiling — Downgrade Takes Effect IMMEDIATELY
    //    (Using a non-root human member so root_admin override does not apply)
    // -------------------------------------------------------------------------
    let member_uid = "usr-member-136".to_owned();
    let p_id_mem = proj.id;
    let m_uid_seed = member_uid.clone();
    let member_user_id: i64 = services
        .pool
        .write(move |conn| {
            let now_s = now_ms.to_string();
            conn.execute(
                "INSERT INTO users (
                    user_uid, username_raw, username_norm, email_raw, email_norm,
                    password_hash, locale, account_kind, status, created_at, updated_at
                 ) VALUES (?1, 'member136', 'member136', NULL, NULL, 'hash', 'en', 'human', 'active', ?2, ?2)",
                (m_uid_seed.clone(), now_s.clone()),
            )?;
            let uid_num = conn.last_insert_rowid();
            conn.execute(
                "INSERT INTO team_memberships (user_id, team_id, role, can_create_project, joined_at)
                 VALUES (?1, 1, 'member', 0, ?2)",
                (uid_num, now_s),
            )?;
            conn.execute(
                "INSERT INTO project_memberships (
                    project_id, subject_uid, subject_kind, role,
                    allow_export, allow_delete_own, allow_shared_layout,
                    granted_actions, explicit_deny_actions
                 ) VALUES (?1, ?2, 'human', 'editor', 1, 1, 0, '[\"*\"]', '[]')",
                (p_id_mem, m_uid_seed),
            )?;
            Ok(uid_num)
        })
        .await
        .expect("seed non-root human member");
    let (member_cookie, member_csrf) = seed_session_cookie(
        &services,
        member_user_id,
        "ses-member-136",
        "nks_member_136_token",
        "csrf-member-136",
        now_ms,
    )
    .await;

    let (v_ceil, c_ceil) = pkce_pair("t136_ceiling");
    let dec_ceil = client
        .post(format!("{origin}/api/v1/oauth/authorize/decision"))
        .header("cookie", &member_cookie)
        .header("x-csrf-token", &member_csrf)
        .header("origin", &origin)
        .header("content-type", "application/json")
        .body(
            json!({
                "client_id": client_id,
                "redirect_uri": redirect_uri,
                "response_type": "code",
                "scope": "mcp:read tasks:read",
                "state": "t136_ceiling",
                "code_challenge": c_ceil,
                "code_challenge_method": "S256",
                "resource": mcp_url,
                "project_uids": [proj.project_uid],
                "decision": "approve",
            })
            .to_string(),
        )
        .send()
        .await
        .expect("member approve");
    assert_eq!(dec_ceil.status().as_u16(), 200);
    let dec_ceil_b: Value = serde_json::from_str(&dec_ceil.text().await.unwrap()).unwrap();
    let code_ceil = dec_ceil_b["code"].as_str().unwrap();
    let tok_ceil_resp = client
        .post(&token_url)
        .header("content-type", "application/json")
        .body(
            json!({
                "grant_type": "authorization_code",
                "client_id": client_id,
                "code": code_ceil,
                "redirect_uri": redirect_uri,
                "code_verifier": v_ceil,
                "resource": mcp_url,
            })
            .to_string(),
        )
        .send()
        .await
        .expect("member exchange");
    assert_eq!(tok_ceil_resp.status().as_u16(), 200);
    let tok_ceil_b: Value = serde_json::from_str(&tok_ceil_resp.text().await.unwrap()).unwrap();
    let at_ceil = tok_ceil_b["access_token"].as_str().unwrap().to_owned();

    let list_tools_req = json!({
        "jsonrpc": "2.0",
        "id": 201,
        "method": "tools/list",
        "params": {}
    });
    let (st_before, before_body) = post_mcp(&client, &mcp_url, &at_ceil, &list_tools_req).await;
    assert_eq!(st_before, 200);
    let before_names: Vec<&str> = before_body["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(before_names.contains(&"nookrel.diag.tasks_probe"));

    // Remove the delegating human's project membership right now!
    let p_id_drop = proj.id;
    let member_uid_drop = member_uid.clone();
    services
        .pool
        .write(move |conn| {
            conn.execute(
                "DELETE FROM project_memberships WHERE project_id = ?1 AND subject_uid = ?2",
                (p_id_drop, member_uid_drop),
            )?;
            Ok(())
        })
        .await
        .expect("downgrade delegator");

    // Immediately re-call tools/list and direct tools/call with the SAME un-expired token!
    let (st_after, after_body) = post_mcp(&client, &mcp_url, &at_ceil, &list_tools_req).await;
    assert_eq!(st_after, 200);
    let after_names: Vec<&str> = after_body["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(
        !after_names.contains(&"nookrel.diag.tasks_probe"),
        "delegator downgrade MUST hide tasks_probe immediately, got {after_names:?}"
    );

    let direct_tasks = json!({
        "jsonrpc": "2.0",
        "id": 202,
        "method": "tools/call",
        "params": { "name": "nookrel.diag.tasks_probe", "arguments": {} }
    });
    let (st_direct, direct_body) = post_mcp(&client, &mcp_url, &at_ceil, &direct_tasks).await;
    assert_eq!(st_direct, 200);
    assert_eq!(direct_body["result"]["isError"], true);
    assert_eq!(
        direct_body["result"]["structuredContent"]["code"],
        "FORBIDDEN"
    );

    // Suspending the delegator immediately invalidates the OAuth token (401)!
    let member_uid_susp = member_uid.clone();
    services
        .pool
        .write(move |conn| {
            conn.execute(
                "UPDATE users SET status = 'suspended' WHERE user_uid = ?1",
                (member_uid_susp,),
            )?;
            Ok(())
        })
        .await
        .expect("suspend delegator");
    let (st_susp, _) = post_mcp(&client, &mcp_url, &at_ceil, &list_tools_req).await;
    assert_eq!(st_susp, 401);

    server_handle.abort();
}

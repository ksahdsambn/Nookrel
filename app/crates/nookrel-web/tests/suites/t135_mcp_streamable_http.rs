//! T135: Remote MCP Streamable HTTP Endpoint (`/mcp`) Integration Tests.
//!
//! Verifies end-to-end over a SINGLE live TCP Axum port (`second_listen_port: false`):
//! 1. Single-port co-existence: `/health/live`, `/api/v1/ext/meta`, and `/mcp` all serve from
//!    the exact same `127.0.0.1:<port>` Axum listener (zero second listen port) and `rmcp 3.13.0`
//!    Streamable HTTP server config linkage.
//! 2. Dedicated `TokenChannel::Mcp` Bearer isolation: missing, malformed, unknown, revoked, and
//!    expired tokens return `401` with RFC 9728
//!    `WWW-Authenticate: Bearer resource_metadata="<origin>/.well-known/oauth-protected-resource"`;
//!    REST tokens, web session cookies, web session tokens, and model API keys return
//!    `403 CHANNEL_MISMATCH` with append-only denied audit entries.
//! 3. Protocol version negotiation strictly matching `app/docs/architecture/mcp.json`:
//!    legacy `initialize` caps at `"2025-11-25"` (never advertises `"2026-07-28"`), while
//!    `MCP-Protocol-Version: 2026-07-28` works via HTTP headers and per-request `_meta`
//!    (both with a session and statelessly); invalid protocol versions fail with `400`.
//! 4. Dynamic live-grant tool discovery (`tools/list`): unauthorized tools are hidden, cursor
//!    pagination returns all visible tools without duplication, and bilingual `zh-CN`/`en`
//!    descriptions localize cleanly while keeping tool `name` and `inputSchema` invariant.
//! 5. Direct `tools/call` on a hidden unauthorized tool is rejected (`isError: true`,
//!    `code == "FORBIDDEN"`) and writes a denied `mcp.tool_denied` audit entry.
//! 6. Live SSE streaming (`POST /mcp` with `Accept: application/json, text/event-stream`):
//!    `nookrel.diag.progress_probe` streams `notifications/progress` events and honors concurrent
//!    mid-flight `notifications/cancelled` (`202 Accepted`) cooperatively.
//! 7. Zero auto-started business tasks (`SELECT COUNT(*) FROM tasks == 0`) throughout MCP
//!    connect, discovery, and diagnostic calls.
//! 8. Session lifecycle: `GET /mcp` SSE stream for active session, `DELETE /mcp` (`204`)
//!    disconnect invalidating the old `Mcp-Session-Id` (`404`), and clean reconnect with a fresh
//!    session ID.

use nookrel_adapters::agent_identity::AgentIdentityService;
use nookrel_adapters::bootstrap::InitRequest;
use nookrel_adapters::credentials::TokenChannel;
use nookrel_adapters::db::DbPool;
use nookrel_adapters::mcp_server::{
    MCP_LATEST_INITIALIZE_VERSION, rmcp_streamable_http_server_config_type_name,
};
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

fn parse_sse_json_events(raw: &str) -> Vec<Value> {
    let normalized = raw.replace("\r\n", "\n");
    let mut out = Vec::new();
    for block in normalized.split("\n\n") {
        let mut data_lines = Vec::new();
        for line in block.lines() {
            if let Some(rest) = line.strip_prefix("data:") {
                data_lines.push(rest.trim_start());
            }
        }
        if data_lines.is_empty() {
            continue;
        }
        let joined = data_lines.join("\n");
        if let Ok(val) = serde_json::from_str::<Value>(&joined) {
            out.push(val);
        }
    }
    out
}

async fn post_mcp_raw(
    client: &reqwest::Client,
    url: &str,
    auth: Option<&str>,
    extra_headers: &[(&str, &str)],
    body: &Value,
) -> (u16, reqwest::header::HeaderMap, String) {
    let mut req = client
        .post(url)
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream");
    if let Some(a) = auth {
        req = req.header("authorization", a);
    }
    for (k, v) in extra_headers {
        req = req.header(*k, *v);
    }
    let resp = req
        .body(body.to_string())
        .send()
        .await
        .expect("send mcp post");
    let status = resp.status().as_u16();
    let headers = resp.headers().clone();
    let text = resp.text().await.expect("read mcp body");
    (status, headers, text)
}

#[tokio::test]
async fn t135_mcp_single_port_streamable_http_end_to_end() {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    // 0. Compile-time linkage proof against rmcp = 3.13.0
    assert!(rmcp_streamable_http_server_config_type_name().contains("StreamableHttpServerConfig"));

    let mut dir: PathBuf = std::env::temp_dir();
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    dir.push(format!("nookrel-t135-http-{suffix}"));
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
            Some("init-secret-t135"),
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

    // Seed root owner, 1 active project, and 1 agent granted ONLY tasks + table_records
    let init = services
        .bootstrap
        .initialize(InitRequest {
            request_id: "req-init-135".to_owned(),
            init_token: "init-secret-t135".to_owned(),
            team_name: "T135 MCP Team".to_owned(),
            admin_username: "rootadmin135".to_owned(),
            admin_email: Some("root@t135.local".to_owned()),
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
            "req-p1-135",
            CreateProjectInput {
                name: "MCP Single-Port Project".to_owned(),
                description: "Authorized project for T135".to_owned(),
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

    let agents = AgentIdentityService::new(
        services.pool.clone(),
        services.hasher.clone(),
        services.sessions.clone(),
    );
    let agent = agents
        .create_agent(owner_id, "T135 MCP Agent", "MCP test agent", now_ms)
        .await
        .expect("create agent");
    agents
        .set_api_channels(agent.id, true, true, now_ms)
        .await
        .expect("enable rest+mcp");

    // Grant ONLY tasks and table_records (deliberately omit workbooks and files!)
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
        .expect("grant agent limited categories");

    // Issue dedicated MCP, revoked MCP, expired MCP, and REST tokens
    let mcp_tok = services
        .credentials
        .issue_agent_token(agent.id, TokenChannel::Mcp, None, 3_600_000, now_ms)
        .await
        .expect("issue mcp token");
    let revoked_mcp = services
        .credentials
        .issue_agent_token(agent.id, TokenChannel::Mcp, None, 3_600_000, now_ms)
        .await
        .expect("issue revoked mcp token");
    let rev_uid = revoked_mcp.token_uid.clone();
    services
        .pool
        .write(move |conn| {
            conn.execute(
                "UPDATE agent_tokens SET revoked_at_ms = ?1 WHERE token_uid = ?2",
                (now_ms, rev_uid),
            )?;
            Ok(())
        })
        .await
        .expect("revoke mcp token");
    let expired_mcp = services
        .credentials
        .issue_agent_token(agent.id, TokenChannel::Mcp, None, 1_000, now_ms - 60_000)
        .await
        .expect("issue expired mcp token");
    let rest_tok = services
        .credentials
        .issue_agent_token(agent.id, TokenChannel::Rest, None, 3_600_000, now_ms)
        .await
        .expect("issue rest token");

    let raw_web_session = "nks_web_session_test_token_135";
    let web_hash = sha256_b64url(raw_web_session.as_bytes());
    services
        .pool
        .write(move |conn| {
            conn.execute(
                "INSERT INTO sessions (
                    session_uid, user_id, token_hash, csrf_token, device_label, source_ip,
                    auth_generation, last_reauth_at_ms, created_at_ms, expires_at_ms
                 ) VALUES ('ses-t135-http', ?1, ?2, 'csrf', 'test', '127.0.0.1', 1, ?3, ?3, ?4)",
                (owner_id, web_hash, now_ms, now_ms + 3_600_000),
            )?;
            Ok(())
        })
        .await
        .expect("seed web session");

    let bearer_mcp = format!("Bearer {}", mcp_tok.raw_token_once);
    let bearer_revoked = format!("Bearer {}", revoked_mcp.raw_token_once);
    let bearer_expired = format!("Bearer {}", expired_mcp.raw_token_once);
    let bearer_rest = format!("Bearer {}", rest_tok.raw_token_once);
    let bearer_web = format!("Bearer {raw_web_session}");
    let bearer_model_key = "Bearer sk-test-model-provider-key-135";

    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(10))
        .build()
        .expect("build http client");
    let mcp_url = format!("{origin}/mcp");

    // -------------------------------------------------------------------------
    // 1. Single-port proof: /health/live, /api/v1/ext/meta, and /mcp on same port
    // -------------------------------------------------------------------------
    let health_resp = client
        .get(format!("{origin}/health/live"))
        .send()
        .await
        .expect("health live");
    assert_eq!(health_resp.status().as_u16(), 200);

    let ext_meta_resp = client
        .get(format!("{origin}/api/v1/ext/meta"))
        .header("authorization", &bearer_rest)
        .send()
        .await
        .expect("ext meta");
    assert_eq!(ext_meta_resp.status().as_u16(), 200);

    // MCP token MUST be rejected on REST /api/v1/ext/meta (403 CHANNEL_MISMATCH)
    let mcp_on_rest = client
        .get(format!("{origin}/api/v1/ext/meta"))
        .header("authorization", &bearer_mcp)
        .send()
        .await
        .expect("mcp on rest");
    assert_eq!(mcp_on_rest.status().as_u16(), 403);
    let mcp_on_rest_body: Value = serde_json::from_str(&mcp_on_rest.text().await.unwrap()).unwrap();
    assert_eq!(mcp_on_rest_body["code"], "CHANNEL_MISMATCH");

    // -------------------------------------------------------------------------
    // 2. Auth & Channel-Isolation Matrix on /mcp + RFC 9728 WWW-Authenticate
    // -------------------------------------------------------------------------
    let list_req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/list",
        "params": {}
    });
    let expected_www_auth =
        format!("Bearer resource_metadata=\"{origin}/.well-known/oauth-protected-resource\"");

    // Missing auth -> 401 + RFC 9728 WWW-Authenticate
    let (st, hdrs, _) = post_mcp_raw(&client, &mcp_url, None, &[], &list_req).await;
    assert_eq!(st, 401);
    assert_eq!(
        hdrs.get("www-authenticate").and_then(|v| v.to_str().ok()),
        Some(expected_www_auth.as_str())
    );
    assert!(
        hdrs.get("cache-control")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .contains("no-store")
    );

    // Malformed auth -> 401 + RFC 9728 WWW-Authenticate
    let (st, hdrs, _) = post_mcp_raw(
        &client,
        &mcp_url,
        Some("Basic dXNlcjpwYXNz"),
        &[],
        &list_req,
    )
    .await;
    assert_eq!(st, 401);
    assert_eq!(
        hdrs.get("www-authenticate").and_then(|v| v.to_str().ok()),
        Some(expected_www_auth.as_str())
    );

    // Unknown token -> 401 + RFC 9728 WWW-Authenticate
    let (st, hdrs, _) = post_mcp_raw(
        &client,
        &mcp_url,
        Some("Bearer nka_mcp_unknown_135"),
        &[],
        &list_req,
    )
    .await;
    assert_eq!(st, 401);
    assert_eq!(
        hdrs.get("www-authenticate").and_then(|v| v.to_str().ok()),
        Some(expected_www_auth.as_str())
    );

    // Revoked MCP token -> 401 TOKEN_REVOKED + RFC 9728 WWW-Authenticate
    let (st, hdrs, txt) =
        post_mcp_raw(&client, &mcp_url, Some(&bearer_revoked), &[], &list_req).await;
    assert_eq!(st, 401);
    assert_eq!(
        hdrs.get("www-authenticate").and_then(|v| v.to_str().ok()),
        Some(expected_www_auth.as_str())
    );
    let body: Value = serde_json::from_str(&txt).unwrap();
    assert_eq!(body["code"], "TOKEN_REVOKED");

    // Expired MCP token -> 401 TOKEN_EXPIRED + RFC 9728 WWW-Authenticate
    let (st, hdrs, txt) =
        post_mcp_raw(&client, &mcp_url, Some(&bearer_expired), &[], &list_req).await;
    assert_eq!(st, 401);
    assert_eq!(
        hdrs.get("www-authenticate").and_then(|v| v.to_str().ok()),
        Some(expected_www_auth.as_str())
    );
    let body: Value = serde_json::from_str(&txt).unwrap();
    assert_eq!(body["code"], "TOKEN_EXPIRED");

    // Web session cookie without Bearer -> 403 CHANNEL_MISMATCH + denied audit
    let (st, _, txt) = post_mcp_raw(
        &client,
        &mcp_url,
        None,
        &[("cookie", "nookrel_session=synthetic-cookie-135")],
        &list_req,
    )
    .await;
    assert_eq!(st, 403);
    let body: Value = serde_json::from_str(&txt).unwrap();
    assert_eq!(body["code"], "CHANNEL_MISMATCH");

    // REST token on /mcp -> 403 CHANNEL_MISMATCH
    let (st, _, txt) = post_mcp_raw(&client, &mcp_url, Some(&bearer_rest), &[], &list_req).await;
    assert_eq!(st, 403);
    let body: Value = serde_json::from_str(&txt).unwrap();
    assert_eq!(body["code"], "CHANNEL_MISMATCH");

    // Web session token as Bearer -> 403 CHANNEL_MISMATCH
    let (st, _, txt) = post_mcp_raw(&client, &mcp_url, Some(&bearer_web), &[], &list_req).await;
    assert_eq!(st, 403);
    let body: Value = serde_json::from_str(&txt).unwrap();
    assert_eq!(body["code"], "CHANNEL_MISMATCH");

    // Model API key as Bearer -> 403 CHANNEL_MISMATCH
    let (st, _, txt) =
        post_mcp_raw(&client, &mcp_url, Some(bearer_model_key), &[], &list_req).await;
    assert_eq!(st, 403);
    let body: Value = serde_json::from_str(&txt).unwrap();
    assert_eq!(body["code"], "CHANNEL_MISMATCH");

    // Verify denied audits were recorded in audit_logs
    let denied_auth_count: i64 = services
        .pool
        .read(|conn| {
            let c: i64 = conn.query_row(
                "SELECT COUNT(*) FROM audit_logs WHERE outcome = 'denied' AND action LIKE '%channel_mismatch%'",
                (),
                |r| r.get(0),
            )?;
            Ok(c)
        })
        .await
        .expect("count denied channel mismatch audits");
    assert!(
        denied_auth_count >= 4,
        "expected >=4 channel mismatch audits, got {denied_auth_count}"
    );

    // -------------------------------------------------------------------------
    // 3. Protocol Version Negotiation per app/docs/architecture/mcp.json
    // -------------------------------------------------------------------------
    let init_req = json!({
        "jsonrpc": "2.0",
        "id": 10,
        "method": "initialize",
        "params": {
            "protocolVersion": "2026-07-28",
            "capabilities": {},
            "clientInfo": { "name": "t135-rust-http-client", "version": "1.0.0" }
        }
    });
    let (st, hdrs, txt) = post_mcp_raw(&client, &mcp_url, Some(&bearer_mcp), &[], &init_req).await;
    assert_eq!(st, 200);
    let init_body: Value = serde_json::from_str(&txt).unwrap();
    let negotiated = init_body["result"]["protocolVersion"].as_str().unwrap();
    assert_eq!(negotiated, MCP_LATEST_INITIALIZE_VERSION);
    assert_ne!(negotiated, "2026-07-28");
    let first_sid = hdrs
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .expect("Mcp-Session-Id returned on initialize")
        .to_owned();
    assert_eq!(
        hdrs.get("mcp-protocol-version")
            .and_then(|v| v.to_str().ok()),
        Some(MCP_LATEST_INITIALIZE_VERSION)
    );

    // notifications/initialized -> 202 Accepted
    let init_notif = json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized",
        "params": {}
    });
    let (st, _, _) = post_mcp_raw(
        &client,
        &mcp_url,
        Some(&bearer_mcp),
        &[
            ("mcp-session-id", &first_sid),
            ("mcp-protocol-version", "2025-11-25"),
        ],
        &init_notif,
    )
    .await;
    assert_eq!(st, 202);

    // 2026-07-28 via HTTP header + per-request _meta (stateless without session ID!)
    let v2026_list = json!({
        "jsonrpc": "2.0",
        "id": 11,
        "method": "tools/list",
        "params": {
            "_meta": { "locale": "en", "pageLimit": 10 }
        }
    });
    let (st, hdrs, txt) = post_mcp_raw(
        &client,
        &mcp_url,
        Some(&bearer_mcp),
        &[("mcp-protocol-version", "2026-07-28")],
        &v2026_list,
    )
    .await;
    assert_eq!(st, 200);
    assert_eq!(
        hdrs.get("mcp-protocol-version")
            .and_then(|v| v.to_str().ok()),
        Some("2026-07-28")
    );
    assert_eq!(
        hdrs.get("content-language").and_then(|v| v.to_str().ok()),
        Some("en")
    );
    let v2026_body: Value = serde_json::from_str(&txt).unwrap();
    assert!(v2026_body["result"]["tools"].is_array());

    // Unsupported protocol version -> 400 VALIDATION_ERROR
    let (st, _, txt) = post_mcp_raw(
        &client,
        &mcp_url,
        Some(&bearer_mcp),
        &[("mcp-protocol-version", "1999-01-01")],
        &list_req,
    )
    .await;
    assert_eq!(st, 400);
    let bad_proto_body: Value = serde_json::from_str(&txt).unwrap();
    assert_eq!(bad_proto_body["code"], "VALIDATION_ERROR");

    // -------------------------------------------------------------------------
    // 4. Dynamic Tool Discovery, Bilingual zh-CN/en & Cursor Pagination
    // -------------------------------------------------------------------------
    let (st_zh, hdrs_zh, txt_zh) = post_mcp_raw(
        &client,
        &mcp_url,
        Some(&bearer_mcp),
        &[
            ("mcp-session-id", &first_sid),
            ("x-nookrel-locale", "zh-CN"),
        ],
        &list_req,
    )
    .await;
    assert_eq!(st_zh, 200);
    assert_eq!(
        hdrs_zh
            .get("content-language")
            .and_then(|v| v.to_str().ok()),
        Some("zh-CN")
    );
    let body_zh: Value = serde_json::from_str(&txt_zh).unwrap();

    let (st_en, hdrs_en, txt_en) = post_mcp_raw(
        &client,
        &mcp_url,
        Some(&bearer_mcp),
        &[("mcp-session-id", &first_sid), ("x-nookrel-locale", "en")],
        &list_req,
    )
    .await;
    assert_eq!(st_en, 200);
    assert_eq!(
        hdrs_en
            .get("content-language")
            .and_then(|v| v.to_str().ok()),
        Some("en")
    );
    let body_en: Value = serde_json::from_str(&txt_en).unwrap();

    let tools_zh = body_zh["result"]["tools"].as_array().unwrap();
    let tools_en = body_en["result"]["tools"].as_array().unwrap();
    let names_zh: Vec<&str> = tools_zh
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    let names_en: Vec<&str> = tools_en
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(names_zh, names_en);
    for expected in [
        "nookrel.diag.progress_probe",
        "nookrel.diag.projects_scope",
        "nookrel.diag.tasks_probe",
        "nookrel.diag.tables_probe",
    ] {
        assert!(
            names_zh.contains(&expected),
            "expected authorized tool {expected} in {names_zh:?}"
        );
    }
    // Unauthorized tools MUST be hidden from tools/list
    assert!(!names_zh.contains(&"nookrel.diag.workbooks_probe"));
    assert!(!names_zh.contains(&"nookrel.diag.files_probe"));

    // Descriptions differ between zh-CN and en while inputSchema stays invariant
    assert_ne!(tools_zh[0]["description"], tools_en[0]["description"]);
    assert_eq!(tools_zh[0]["inputSchema"], tools_en[0]["inputSchema"]);

    // Cursor pagination (limit = 2 -> 2 pages, 4 unique tools)
    let mut paged = HashSet::new();
    let mut cursor: Option<String> = None;
    let mut pages = 0usize;
    loop {
        let params = match &cursor {
            Some(c) => json!({ "cursor": c, "limit": 2 }),
            None => json!({ "limit": 2 }),
        };
        let req = json!({
            "jsonrpc": "2.0",
            "id": 20 + pages,
            "method": "tools/list",
            "params": params
        });
        let (st, _, txt) = post_mcp_raw(
            &client,
            &mcp_url,
            Some(&bearer_mcp),
            &[("mcp-session-id", &first_sid), ("x-nookrel-locale", "en")],
            &req,
        )
        .await;
        assert_eq!(st, 200);
        let b: Value = serde_json::from_str(&txt).unwrap();
        let arr = b["result"]["tools"].as_array().unwrap();
        assert!(arr.len() <= 2);
        for t in arr {
            let name = t["name"].as_str().unwrap().to_owned();
            assert!(paged.insert(name), "duplicate tool across pages");
        }
        pages += 1;
        cursor = b["result"]["nextCursor"].as_str().map(str::to_owned);
        if cursor.is_none() {
            break;
        }
        assert!(pages < 60);
    }
    assert!(pages >= 2);
    assert_eq!(paged.len(), names_en.len());

    // -------------------------------------------------------------------------
    // 5. Direct tools/call on hidden unauthorized tool -> FORBIDDEN + denied audit
    // -------------------------------------------------------------------------
    let hidden_call = json!({
        "jsonrpc": "2.0",
        "id": 30,
        "method": "tools/call",
        "params": {
            "name": "nookrel.diag.workbooks_probe",
            "arguments": {}
        }
    });
    let (st, _, txt) = post_mcp_raw(
        &client,
        &mcp_url,
        Some(&bearer_mcp),
        &[("mcp-session-id", &first_sid), ("x-nookrel-locale", "en")],
        &hidden_call,
    )
    .await;
    assert_eq!(st, 200);
    let hidden_body: Value = serde_json::from_str(&txt).unwrap();
    assert_eq!(hidden_body["result"]["isError"], true);
    assert_eq!(
        hidden_body["result"]["structuredContent"]["code"],
        "FORBIDDEN"
    );

    let denied_tool_count: i64 = services
        .pool
        .read(|conn| {
            let c: i64 = conn.query_row(
                "SELECT COUNT(*) FROM audit_logs WHERE outcome = 'denied' AND action = 'mcp.tool_denied'",
                (),
                |r| r.get(0),
            )?;
            Ok(c)
        })
        .await
        .expect("count mcp.tool_denied");
    assert_eq!(denied_tool_count, 1);

    // -------------------------------------------------------------------------
    // 6. Live SSE notifications/progress & Concurrent notifications/cancelled
    // -------------------------------------------------------------------------
    let prog_call = json!({
        "jsonrpc": "2.0",
        "id": 40,
        "method": "tools/call",
        "params": {
            "name": "nookrel.diag.progress_probe",
            "arguments": { "steps": 4, "step_delay_ms": 15, "label": "live-sse" },
            "_meta": { "progressToken": "pt-live-40" }
        }
    });
    let (st, hdrs, raw_sse) = post_mcp_raw(
        &client,
        &mcp_url,
        Some(&bearer_mcp),
        &[("mcp-session-id", &first_sid), ("x-nookrel-locale", "en")],
        &prog_call,
    )
    .await;
    assert_eq!(st, 200);
    assert!(
        hdrs.get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .contains("text/event-stream")
    );
    let events = parse_sse_json_events(&raw_sse);
    let progress_events: Vec<&Value> = events
        .iter()
        .filter(|e| {
            e["method"] == "notifications/progress" && e["params"]["progressToken"] == "pt-live-40"
        })
        .collect();
    assert_eq!(progress_events.len(), 4);
    let final_resp = events
        .iter()
        .find(|e| e["id"] == 40)
        .expect("final jsonrpc response in SSE");
    assert_eq!(final_resp["result"]["isError"], false);
    assert_eq!(
        final_resp["result"]["structuredContent"]["completed_steps"],
        4
    );
    assert_eq!(
        final_resp["result"]["structuredContent"]["cancelled"],
        false
    );
    assert_eq!(
        final_resp["result"]["structuredContent"]["auto_started_tasks"],
        0
    );

    // Concurrent mid-flight cooperative cancellation via notifications/cancelled
    let cancel_client = client.clone();
    let cancel_url = mcp_url.clone();
    let cancel_bearer = bearer_mcp.clone();
    let cancel_sid = first_sid.clone();
    let cancel_handle = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(160)).await;
        let notif = json!({
            "jsonrpc": "2.0",
            "method": "notifications/cancelled",
            "params": { "requestId": 777, "reason": "t135-live-cancel" }
        });
        let (cst, _, _) = post_mcp_raw(
            &cancel_client,
            &cancel_url,
            Some(&cancel_bearer),
            &[("mcp-session-id", &cancel_sid)],
            &notif,
        )
        .await;
        assert_eq!(cst, 202);
    });

    let slow_call = json!({
        "jsonrpc": "2.0",
        "id": 777,
        "method": "tools/call",
        "params": {
            "name": "nookrel.diag.progress_probe",
            "arguments": { "steps": 15, "step_delay_ms": 120, "label": "cancel-sse" },
            "_meta": { "progressToken": "pt-cancel-777" }
        }
    });
    let (st, _, raw_cancel_sse) = post_mcp_raw(
        &client,
        &mcp_url,
        Some(&bearer_mcp),
        &[("mcp-session-id", &first_sid), ("x-nookrel-locale", "en")],
        &slow_call,
    )
    .await;
    cancel_handle.await.expect("cancel sender finished");
    assert_eq!(st, 200);
    let cancel_events = parse_sse_json_events(&raw_cancel_sse);
    let cancel_final = cancel_events
        .iter()
        .find(|e| e["id"] == 777)
        .expect("cancelled final jsonrpc response");
    assert_eq!(
        cancel_final["result"]["structuredContent"]["cancelled"],
        true
    );
    let completed = cancel_final["result"]["structuredContent"]["completed_steps"]
        .as_u64()
        .unwrap();
    assert!(
        completed < 15,
        "expected early cancellation, got {completed}/15"
    );

    // -------------------------------------------------------------------------
    // 7. Zero auto-started business tasks (R11/11.3#2b)
    // -------------------------------------------------------------------------
    let task_count: i64 = services
        .pool
        .read(|conn| {
            let c: i64 = conn.query_row("SELECT COUNT(*) FROM tasks", (), |r| r.get(0))?;
            Ok(c)
        })
        .await
        .expect("count tasks");
    assert_eq!(task_count, 0);

    // -------------------------------------------------------------------------
    // 8. Active GET /mcp SSE, DELETE /mcp disconnect, and Reconnect
    // -------------------------------------------------------------------------
    let get_resp = client
        .get(&mcp_url)
        .header("authorization", &bearer_mcp)
        .header("accept", "text/event-stream")
        .header("mcp-session-id", &first_sid)
        .send()
        .await
        .expect("get mcp sse");
    assert_eq!(get_resp.status().as_u16(), 200);
    assert!(
        get_resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .contains("text/event-stream")
    );
    drop(get_resp);

    // DELETE /mcp closes session -> 204 No Content
    let del_resp = client
        .delete(&mcp_url)
        .header("authorization", &bearer_mcp)
        .header("mcp-session-id", &first_sid)
        .send()
        .await
        .expect("delete mcp session");
    assert_eq!(del_resp.status().as_u16(), 204);

    // Reusing closed Mcp-Session-Id -> 404 Not Found
    let (st, _, _) = post_mcp_raw(
        &client,
        &mcp_url,
        Some(&bearer_mcp),
        &[("mcp-session-id", &first_sid)],
        &list_req,
    )
    .await;
    assert_eq!(st, 404);

    // Reconnect with fresh initialize -> new session ID
    let (st, hdrs, txt) = post_mcp_raw(&client, &mcp_url, Some(&bearer_mcp), &[], &init_req).await;
    assert_eq!(st, 200);
    let reinit_body: Value = serde_json::from_str(&txt).unwrap();
    assert_eq!(
        reinit_body["result"]["protocolVersion"],
        MCP_LATEST_INITIALIZE_VERSION
    );
    let second_sid = hdrs
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .expect("new Mcp-Session-Id")
        .to_owned();
    assert_ne!(second_sid, first_sid);

    let (st, _, txt) = post_mcp_raw(
        &client,
        &mcp_url,
        Some(&bearer_mcp),
        &[
            ("mcp-session-id", &second_sid),
            ("x-nookrel-locale", "zh-CN"),
        ],
        &list_req,
    )
    .await;
    assert_eq!(st, 200);
    let reconn_body: Value = serde_json::from_str(&txt).unwrap();
    assert_eq!(
        reconn_body["result"]["tools"].as_array().unwrap().len(),
        names_zh.len()
    );

    // Clean teardown
    let del2 = client
        .delete(&mcp_url)
        .header("authorization", &bearer_mcp)
        .header("mcp-session-id", &second_sid)
        .send()
        .await
        .expect("delete second session");
    assert_eq!(del2.status().as_u16(), 204);

    server_handle.abort();
}

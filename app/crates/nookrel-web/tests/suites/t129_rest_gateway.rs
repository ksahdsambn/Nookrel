//! T129: External Agent REST API v1 Gateway, OpenAPI 3.1, Channel-Isolated Bearer Auth,
//! Bilingual Errors, Cursor Pagination, Idempotency-Key, Expiring Result Refs & Rate Limiting
//! HTTP Integration Tests.
//!
//! Verifies all T129 invariants end-to-end over Axum HTTP against real SQLite:
//! 1. Public OpenAPI 3.1.0 discovery (`GET /api/v1/openapi.json`) with `bearerAuth` scheme.
//! 2. Valid REST Bearer token (`GET /api/v1/ext/meta`), `X-Request-Id`, `Content-Language`,
//!    `X-RateLimit-*` headers, authorized project grants, and `agent_tokens.last_used_at_ms`.
//! 3. Auth rejection matrix: missing (`401`), malformed (`401`), invalid (`401`), revoked
//!    (`401 TOKEN_REVOKED`), expired (`401 TOKEN_EXPIRED`), and cross-channel MCP token,
//!    web session token, web session cookie, and model API key (`403 CHANNEL_MISMATCH` plus
//!    denied audit trail).
//! 4. Bilingual error resolution (`X-Nookrel-Locale` > `Accept-Language` > `agents.locale` >
//!    `zh-CN`) with invariant `code`, `message_id`, `retryable`, and localized `message`.
//! 5. Cursor pagination boundaries (`GET /api/v1/ext/ping-items` and `GET /api/v1/ext/projects`)
//!    with strict `1..=100` limit and cursor validation (`400 VALIDATION_ERROR`).
//! 6. `POST /api/v1/ext/echo-idempotent`: missing key `400`, replay `200` with identical
//!    `echo_uid` and `X-Idempotency-Replayed: true`, and mismatch `409 IDEMPOTENCY_KEY_CONFLICT`.
//! 7. Expiring controlled large-result references (`POST/GET /api/v1/ext/result-refs`) returning
//!    `410 RESULT_REF_EXPIRED` after expiry.
//! 8. Sliding-window per-token rate limiting returning `429 RATE_LIMITED` (`retryable: true`)
//!    with `Retry-After` and `X-RateLimit-*` headers.
//!
//! All requests execute against real SQLite + Axum router with zero web cookies required.

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use nookrel_adapters::agent_identity::AgentIdentityService;
use nookrel_adapters::bootstrap::InitRequest;
use nookrel_adapters::credentials::TokenChannel;
use nookrel_adapters::db::DbPool;
use nookrel_adapters::external_ops::RateLimitConfig;
use nookrel_adapters::projects::CreateProjectInput;
use nookrel_domain::sha256_b64url;
use nookrel_web::auth_api::AppServices;
use nookrel_web::{WebState, build_router_with_state};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::Arc;
use time::OffsetDateTime;
use tower::ServiceExt;

struct TestHarness {
    router: Router,
    services: Arc<AppServices>,
    _dir: crate::test_support::TempDirGuard,
}

impl TestHarness {
    async fn new(tag: &str, rate_limit: Option<RateLimitConfig>) -> Self {
        let mut dir = std::env::temp_dir();
        let mut rnd = [0u8; 6];
        let _ = nookrel_adapters::fill_random(&mut rnd);
        let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
        dir.push(format!("nookrel-t129-{tag}-{suffix}"));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let db_path = dir.join("nookrel.sqlite");
        let pool = DbPool::open(&db_path, 1, 64).expect("open db pool");
        let mut services = AppServices::new(
            pool,
            &dir,
            Some("init-secret-t129"),
            false,
            Some("http://127.0.0.1:8080".to_owned()),
            None,
        )
        .await
        .expect("init app services");
        if let Some(rl) = rate_limit {
            services = services.with_external_rate_limit(rl);
        }
        let services = Arc::new(services);
        let state = WebState {
            services: Some(services.clone()),
            ..WebState::default().with_test_fault_injection(true)
        };
        let router = build_router_with_state(state);
        Self {
            router,
            services,
            _dir: crate::test_support::TempDirGuard::from_existing(dir),
        }
    }

    async fn setup_root(&self) -> (i64, String) {
        let init = self
            .services
            .bootstrap
            .initialize(InitRequest {
                request_id: "req-init-129".to_owned(),
                init_token: "init-secret-t129".to_owned(),
                team_name: "T129 Team".to_owned(),
                admin_username: "rootadmin129".to_owned(),
                admin_email: Some("root@t129.local".to_owned()),
                admin_password: "RootPassword!123".to_owned(),
                visitor_locale: Some("zh-CN".to_owned()),
            })
            .await
            .expect("bootstrap root admin");
        (init.admin_user.id, init.admin_user.user_uid)
    }

    async fn ext_request(
        &self,
        method: Method,
        uri: &str,
        auth_header: Option<&str>,
        extra_headers: &[(&str, &str)],
        body: Option<Value>,
    ) -> (StatusCode, HeaderMap, Value) {
        let mut builder = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::HOST, "127.0.0.1:8080");
        if let Some(auth) = auth_header {
            builder = builder.header(header::AUTHORIZATION, auth);
        }
        for (k, v) in extra_headers {
            builder = builder.header(*k, *v);
        }
        let req = if let Some(val) = body {
            builder
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(val.to_string()))
                .expect("build json request")
        } else {
            builder.body(Body::empty()).expect("build empty request")
        };
        let resp = self
            .router
            .clone()
            .oneshot(req)
            .await
            .expect("request response");
        let status = resp.status();
        let headers = resp.headers().clone();
        let bytes = axum::body::to_bytes(resp.into_body(), 2 * 1024 * 1024)
            .await
            .expect("read body");
        let val = serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({}));
        (status, headers, val)
    }
}

#[tokio::test]
async fn t129_rest_gateway_auth_bilingual_cursor_idempotency_and_result_refs() {
    let h = TestHarness::new(
        "gateway",
        Some(RateLimitConfig {
            max_requests: 120,
            window_secs: 60,
        }),
    )
    .await;
    let (owner_id, owner_uid) = h.setup_root().await;
    let now_ms = OffsetDateTime::now_utc().unix_timestamp() * 1000;

    // Create 2 projects; grant agent access ONLY to proj_1
    let proj_1 = h
        .services
        .projects
        .create_blank_project(
            owner_id,
            &owner_uid,
            "req-p1-129",
            CreateProjectInput {
                name: "Authorized Ext Project".to_owned(),
                description: "Visible to REST agent".to_owned(),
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
        .expect("create proj_1");
    let proj_2 = h
        .services
        .projects
        .create_blank_project(
            owner_id,
            &owner_uid,
            "req-p2-129",
            CreateProjectInput {
                name: "Private Unshared Project".to_owned(),
                description: "Hidden from REST agent".to_owned(),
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
        .expect("create proj_2");

    // Create Agent + enable REST and MCP channels + set default locale to "en"
    let agent_svc = AgentIdentityService::new(
        h.services.pool.clone(),
        h.services.hasher.clone(),
        h.services.sessions.clone(),
    );
    let agent = agent_svc
        .create_agent(owner_id, "RestGatewayBot", "T129 REST agent", now_ms)
        .await
        .expect("create agent");
    agent_svc
        .set_api_channels(agent.id, true, true, now_ms)
        .await
        .expect("enable rest+mcp");
    h.services
        .external_ops
        .update_agent_ext_settings(&agent.agent_uid, Some(false), Some("en"))
        .await
        .expect("set agent locale");

    let p1_id = proj_1.id;
    let auid = agent.agent_uid.clone();
    h.services
        .pool
        .write(move |conn| {
            conn.execute(
                "INSERT INTO project_memberships (
                    project_id, subject_uid, subject_kind, role,
                    allow_export, allow_delete_own, allow_shared_layout, granted_actions
                 ) VALUES (?1, ?2, 'agent', 'editor', 1, 0, 0, 'tasks,docs,table_records')",
                (p1_id, auid),
            )?;
            Ok(())
        })
        .await
        .expect("grant agent to proj_1");

    // Issue valid REST, revoked REST, expired REST, and MCP tokens
    let rest_tok = h
        .services
        .credentials
        .issue_agent_token(agent.id, TokenChannel::Rest, None, 3_600_000, now_ms)
        .await
        .expect("issue rest token");
    let revoked_tok = h
        .services
        .credentials
        .issue_agent_token(agent.id, TokenChannel::Rest, None, 3_600_000, now_ms)
        .await
        .expect("issue revoked token");
    let rev_uid = revoked_tok.token_uid.clone();
    h.services
        .pool
        .write(move |conn| {
            conn.execute(
                "UPDATE agent_tokens SET revoked_at_ms = ?1 WHERE token_uid = ?2",
                (now_ms, rev_uid),
            )?;
            Ok(())
        })
        .await
        .expect("revoke token");
    let expired_tok = h
        .services
        .credentials
        .issue_agent_token(agent.id, TokenChannel::Rest, None, 1_000, now_ms - 60_000)
        .await
        .expect("issue expired token");
    let mcp_tok = h
        .services
        .credentials
        .issue_agent_token(agent.id, TokenChannel::Mcp, None, 3_600_000, now_ms)
        .await
        .expect("issue mcp token");

    // Seed a real web session token in DB to prove web-session-as-Bearer -> 403 CHANNEL_MISMATCH
    let raw_web_session = "nks_web_session_test_token_129";
    let web_hash = sha256_b64url(raw_web_session.as_bytes());
    h.services
        .pool
        .write(move |conn| {
            conn.execute(
                "INSERT INTO sessions (
                    session_uid, user_id, token_hash, csrf_token, device_label, source_ip,
                    auth_generation, last_reauth_at_ms, created_at_ms, expires_at_ms
                 ) VALUES ('ses-t129-http', ?1, ?2, 'csrf', 'test', '127.0.0.1', 1, ?3, ?3, ?4)",
                (owner_id, web_hash, now_ms, now_ms + 3_600_000),
            )?;
            Ok(())
        })
        .await
        .expect("seed web session");

    let bearer_valid = format!("Bearer {}", rest_tok.raw_token_once);
    let bearer_revoked = format!("Bearer {}", revoked_tok.raw_token_once);
    let bearer_expired = format!("Bearer {}", expired_tok.raw_token_once);
    let bearer_mcp = format!("Bearer {}", mcp_tok.raw_token_once);
    let bearer_web = format!("Bearer {raw_web_session}");
    let bearer_model_key = "Bearer sk-test-model-provider-key-129";

    // -------------------------------------------------------------------------
    // 1. OpenAPI 3.1.0 Discovery (`GET /api/v1/openapi.json`)
    // -------------------------------------------------------------------------
    let (oa_status, oa_hdrs, oa_body) = h
        .ext_request(
            Method::GET,
            "/api/v1/openapi.json",
            None,
            &[("x-request-id", "req-oa-129")],
            None,
        )
        .await;
    assert_eq!(oa_status, StatusCode::OK);
    assert_eq!(
        oa_hdrs.get("x-request-id").and_then(|v| v.to_str().ok()),
        Some("req-oa-129")
    );
    assert_eq!(oa_body["openapi"], "3.1.0");
    assert!(oa_body["components"]["securitySchemes"]["bearerAuth"].is_object());
    assert!(oa_body["paths"]["/api/v1/ext/meta"].is_object());
    assert!(oa_body["paths"]["/api/v1/ext/projects"].is_object());
    assert!(oa_body["paths"]["/api/v1/ext/echo-idempotent"].is_object());

    // -------------------------------------------------------------------------
    // 2. Valid REST Bearer Call (`GET /api/v1/ext/meta`) + headers + last_used_at_ms
    // -------------------------------------------------------------------------
    let (meta_status, meta_hdrs, meta_body) = h
        .ext_request(
            Method::GET,
            "/api/v1/ext/meta",
            Some(&bearer_valid),
            &[("x-request-id", "req-meta-129")],
            None,
        )
        .await;
    assert_eq!(meta_status, StatusCode::OK, "meta_body={meta_body}");
    assert_eq!(meta_body["channel"], "rest");
    assert_eq!(meta_body["agent_uid"], agent.agent_uid);
    assert_eq!(meta_body["token_uid"], rest_tok.token_uid);
    assert_eq!(meta_body["locale"], "en"); // falls back to agents.locale = 'en'
    assert_eq!(meta_body["grants"].as_array().map(Vec::len), Some(1));
    assert_eq!(meta_body["grants"][0]["project_uid"], proj_1.project_uid);
    assert_eq!(
        meta_hdrs.get("x-request-id").and_then(|v| v.to_str().ok()),
        Some("req-meta-129")
    );
    assert_eq!(
        meta_hdrs
            .get("content-language")
            .and_then(|v| v.to_str().ok()),
        Some("en")
    );
    assert!(meta_hdrs.get("x-ratelimit-limit").is_some());
    assert!(meta_hdrs.get("x-ratelimit-remaining").is_some());
    assert!(meta_hdrs.get("x-ratelimit-reset").is_some());

    let last_used: Option<i64> = h
        .services
        .pool
        .read({
            let tuid = rest_tok.token_uid.clone();
            move |conn| {
                Ok(conn.query_row(
                    "SELECT last_used_at_ms FROM agent_tokens WHERE token_uid = ?1",
                    (tuid,),
                    |r| r.get(0),
                )?)
            }
        })
        .await
        .expect("query last_used_at_ms");
    assert!(
        last_used.unwrap_or(0) > 0,
        "last_used_at_ms must be updated"
    );

    // -------------------------------------------------------------------------
    // 3. Auth rejection matrix (401 + 403 CHANNEL_MISMATCH + denied audit)
    // -------------------------------------------------------------------------
    let (s_missing, _, b_missing) = h
        .ext_request(Method::GET, "/api/v1/ext/meta", None, &[], None)
        .await;
    assert_eq!(s_missing, StatusCode::UNAUTHORIZED);
    assert_eq!(b_missing["code"], "UNAUTHORIZED");

    let (s_malformed, _, b_malformed) = h
        .ext_request(
            Method::GET,
            "/api/v1/ext/meta",
            Some("Basic dXNlcjpwYXNz"),
            &[],
            None,
        )
        .await;
    assert_eq!(s_malformed, StatusCode::UNAUTHORIZED);
    assert_eq!(b_malformed["code"], "UNAUTHORIZED");

    let (s_rev, _, b_rev) = h
        .ext_request(
            Method::GET,
            "/api/v1/ext/meta",
            Some(&bearer_revoked),
            &[],
            None,
        )
        .await;
    assert_eq!(s_rev, StatusCode::UNAUTHORIZED);
    assert_eq!(b_rev["code"], "TOKEN_REVOKED");

    let (s_exp, _, b_exp) = h
        .ext_request(
            Method::GET,
            "/api/v1/ext/meta",
            Some(&bearer_expired),
            &[],
            None,
        )
        .await;
    assert_eq!(s_exp, StatusCode::UNAUTHORIZED);
    assert_eq!(b_exp["code"], "TOKEN_EXPIRED");

    let (s_mcp, _, b_mcp) = h
        .ext_request(
            Method::GET,
            "/api/v1/ext/meta",
            Some(&bearer_mcp),
            &[],
            None,
        )
        .await;
    assert_eq!(s_mcp, StatusCode::FORBIDDEN);
    assert_eq!(b_mcp["code"], "CHANNEL_MISMATCH");

    let (s_web_tok, _, b_web_tok) = h
        .ext_request(
            Method::GET,
            "/api/v1/ext/meta",
            Some(&bearer_web),
            &[],
            None,
        )
        .await;
    assert_eq!(s_web_tok, StatusCode::FORBIDDEN);
    assert_eq!(b_web_tok["code"], "CHANNEL_MISMATCH");

    let (s_cookie, _, b_cookie) = h
        .ext_request(
            Method::GET,
            "/api/v1/ext/meta",
            None,
            &[("cookie", "nookrel_session=synthetic-cookie-value")],
            None,
        )
        .await;
    assert_eq!(s_cookie, StatusCode::FORBIDDEN);
    assert_eq!(b_cookie["code"], "CHANNEL_MISMATCH");

    let (s_mk, _, b_mk) = h
        .ext_request(
            Method::GET,
            "/api/v1/ext/meta",
            Some(bearer_model_key),
            &[],
            None,
        )
        .await;
    assert_eq!(s_mk, StatusCode::FORBIDDEN);
    assert_eq!(b_mk["code"], "CHANNEL_MISMATCH");

    let denied_cnt: i64 = h
        .services
        .pool
        .read(|conn| {
            Ok(conn.query_row(
                "SELECT COUNT(*) FROM audit_logs WHERE action = 'ext.auth_channel_mismatch' AND outcome = 'denied'",
                (),
                |r| r.get(0),
            )?)
        })
        .await
        .expect("query denied audit count");
    assert!(
        denied_cnt >= 4,
        "expected >=4 channel mismatch denied audit rows, got {denied_cnt}"
    );

    // -------------------------------------------------------------------------
    // 4. Bilingual structured errors (zh-CN vs en, invariant code & message_id)
    // -------------------------------------------------------------------------
    let (s_zh, h_zh, b_zh) = h
        .ext_request(
            Method::GET,
            "/api/v1/ext/projects?limit=0",
            Some(&bearer_valid),
            &[("x-nookrel-locale", "zh-CN")],
            None,
        )
        .await;
    let (s_en, h_en, b_en) = h
        .ext_request(
            Method::GET,
            "/api/v1/ext/projects?limit=0",
            Some(&bearer_valid),
            &[("accept-language", "en-US,en;q=0.9")],
            None,
        )
        .await;
    assert_eq!(s_zh, StatusCode::BAD_REQUEST);
    assert_eq!(s_en, StatusCode::BAD_REQUEST);
    assert_eq!(b_zh["code"], "VALIDATION_ERROR");
    assert_eq!(b_zh["code"], b_en["code"]);
    assert_eq!(b_zh["message_id"], b_en["message_id"]);
    assert_eq!(b_zh["retryable"], false);
    assert_eq!(b_en["retryable"], false);
    assert_eq!(
        h_zh.get("content-language").and_then(|v| v.to_str().ok()),
        Some("zh-CN")
    );
    assert_eq!(
        h_en.get("content-language").and_then(|v| v.to_str().ok()),
        Some("en")
    );
    assert_ne!(b_zh["message"], b_en["message"]);

    // -------------------------------------------------------------------------
    // 5. Cursor pagination boundaries (ping-items & authorized projects)
    // -------------------------------------------------------------------------
    let mut seen_ping = HashSet::new();
    let mut cursor: Option<String> = None;
    let mut pages = 0usize;
    loop {
        let uri = match &cursor {
            Some(c) => format!("/api/v1/ext/ping-items?limit=5&cursor={c}"),
            None => "/api/v1/ext/ping-items?limit=5".to_owned(),
        };
        let (st, _, page) = h
            .ext_request(Method::GET, &uri, Some(&bearer_valid), &[], None)
            .await;
        assert_eq!(st, StatusCode::OK, "page={page}");
        let items = page["items"].as_array().expect("items array");
        assert!(items.len() <= 5);
        for item in items {
            let uid = item["item_uid"].as_str().expect("item_uid").to_owned();
            assert!(seen_ping.insert(uid), "duplicate ping item across pages");
        }
        pages += 1;
        if page["has_more"] == true {
            cursor = page["next_cursor"].as_str().map(str::to_owned);
            assert!(cursor.is_some());
        } else {
            assert!(page["next_cursor"].is_null());
            break;
        }
    }
    assert_eq!(seen_ping.len(), 12);
    assert_eq!(pages, 3);

    // Authorized projects endpoint MUST only expose proj_1 (never proj_2)
    let (s_prj, _, b_prj) = h
        .ext_request(
            Method::GET,
            "/api/v1/ext/projects?limit=10",
            Some(&bearer_valid),
            &[],
            None,
        )
        .await;
    assert_eq!(s_prj, StatusCode::OK);
    let prj_items = b_prj["items"].as_array().expect("projects items");
    assert_eq!(prj_items.len(), 1);
    assert_eq!(prj_items[0]["project_uid"], proj_1.project_uid);
    assert!(!b_prj.to_string().contains(&proj_2.project_uid));

    let (s_bad_cur, _, b_bad_cur) = h
        .ext_request(
            Method::GET,
            "/api/v1/ext/projects?cursor=invalid-cur",
            Some(&bearer_valid),
            &[],
            None,
        )
        .await;
    assert_eq!(s_bad_cur, StatusCode::BAD_REQUEST);
    assert_eq!(b_bad_cur["code"], "VALIDATION_ERROR");

    let (s_over_lim, _, b_over_lim) = h
        .ext_request(
            Method::GET,
            "/api/v1/ext/projects?limit=500",
            Some(&bearer_valid),
            &[],
            None,
        )
        .await;
    assert_eq!(s_over_lim, StatusCode::BAD_REQUEST);
    assert_eq!(b_over_lim["code"], "VALIDATION_ERROR");

    // -------------------------------------------------------------------------
    // 6. Idempotency-Key replay & 409 IDEMPOTENCY_KEY_CONFLICT
    // -------------------------------------------------------------------------
    let (s_no_key, _, b_no_key) = h
        .ext_request(
            Method::POST,
            "/api/v1/ext/echo-idempotent",
            Some(&bearer_valid),
            &[],
            Some(json!({ "payload": { "n": 1 } })),
        )
        .await;
    assert_eq!(s_no_key, StatusCode::BAD_REQUEST);
    assert_eq!(b_no_key["code"], "VALIDATION_ERROR");

    let (s_e1, h_e1, b_e1) = h
        .ext_request(
            Method::POST,
            "/api/v1/ext/echo-idempotent",
            Some(&bearer_valid),
            &[("idempotency-key", "idem-http-129")],
            Some(json!({ "payload": { "n": 1 } })),
        )
        .await;
    assert_eq!(s_e1, StatusCode::OK, "b_e1={b_e1}");
    assert_eq!(
        h_e1.get("x-idempotency-replayed")
            .and_then(|v| v.to_str().ok()),
        Some("false")
    );
    let echo_uid = b_e1["echo_uid"].as_str().expect("echo_uid").to_owned();
    assert_eq!(b_e1["replayed"], false);

    let (s_e2, h_e2, b_e2) = h
        .ext_request(
            Method::POST,
            "/api/v1/ext/echo-idempotent",
            Some(&bearer_valid),
            &[("idempotency-key", "idem-http-129")],
            Some(json!({ "payload": { "n": 1 } })),
        )
        .await;
    assert_eq!(s_e2, StatusCode::OK);
    assert_eq!(
        h_e2.get("x-idempotency-replayed")
            .and_then(|v| v.to_str().ok()),
        Some("true")
    );
    assert_eq!(b_e2["echo_uid"], echo_uid);
    assert_eq!(b_e2["replayed"], true);

    let (s_conf, _, b_conf) = h
        .ext_request(
            Method::POST,
            "/api/v1/ext/echo-idempotent",
            Some(&bearer_valid),
            &[("idempotency-key", "idem-http-129")],
            Some(json!({ "payload": { "n": 2 } })),
        )
        .await;
    assert_eq!(s_conf, StatusCode::CONFLICT);
    assert_eq!(b_conf["code"], "IDEMPOTENCY_KEY_CONFLICT");

    // -------------------------------------------------------------------------
    // 7. Expiring controlled large-result references (`ext_result_refs`)
    // -------------------------------------------------------------------------
    let (s_ref_forbid, _, b_ref_forbid) = h
        .ext_request(
            Method::POST,
            "/api/v1/ext/result-refs",
            Some(&bearer_valid),
            &[],
            Some(json!({
                "project_uid": proj_2.project_uid,
                "payload": { "secret": true }
            })),
        )
        .await;
    assert_eq!(s_ref_forbid, StatusCode::FORBIDDEN);
    assert_eq!(b_ref_forbid["code"], "FORBIDDEN");

    let (s_ref_ok, _, b_ref_ok) = h
        .ext_request(
            Method::POST,
            "/api/v1/ext/result-refs",
            Some(&bearer_valid),
            &[],
            Some(json!({
                "project_uid": proj_1.project_uid,
                "content_type": "application/json",
                "payload": { "rows": [1, 2, 3] },
                "ttl_secs": 300
            })),
        )
        .await;
    assert_eq!(s_ref_ok, StatusCode::CREATED, "b_ref_ok={b_ref_ok}");
    let ref_uid = b_ref_ok["ref_uid"].as_str().expect("ref_uid").to_owned();

    let (s_ref_get, _, b_ref_get) = h
        .ext_request(
            Method::GET,
            &format!("/api/v1/ext/result-refs/{ref_uid}"),
            Some(&bearer_valid),
            &[],
            None,
        )
        .await;
    assert_eq!(s_ref_get, StatusCode::OK);
    assert_eq!(b_ref_get["payload"]["rows"], json!([1, 2, 3]));

    // Force ref expiry in DB -> must return 410 RESULT_REF_EXPIRED
    let ruid_exp = ref_uid.clone();
    h.services
        .pool
        .write(move |conn| {
            conn.execute(
                "UPDATE ext_result_refs SET expires_at_ms = 1 WHERE ref_uid = ?1",
                (ruid_exp,),
            )?;
            Ok(())
        })
        .await
        .expect("expire result ref");

    let (s_ref_exp, _, b_ref_exp) = h
        .ext_request(
            Method::GET,
            &format!("/api/v1/ext/result-refs/{ref_uid}"),
            Some(&bearer_valid),
            &[],
            None,
        )
        .await;
    assert_eq!(s_ref_exp, StatusCode::GONE);
    assert_eq!(b_ref_exp["code"], "RESULT_REF_EXPIRED");
}

#[tokio::test]
async fn t129_rest_gateway_sliding_window_rate_limit_429_and_retry_after() {
    let h = TestHarness::new(
        "ratelimit",
        Some(RateLimitConfig {
            max_requests: 3,
            window_secs: 60,
        }),
    )
    .await;
    let (owner_id, _owner_uid) = h.setup_root().await;
    let now_ms = OffsetDateTime::now_utc().unix_timestamp() * 1000;

    let agent_svc = AgentIdentityService::new(
        h.services.pool.clone(),
        h.services.hasher.clone(),
        h.services.sessions.clone(),
    );
    let agent = agent_svc
        .create_agent(owner_id, "RateLimitBot", "T129 RL agent", now_ms)
        .await
        .expect("create agent");
    agent_svc
        .set_api_channels(agent.id, true, false, now_ms)
        .await
        .expect("enable rest");
    let rest_tok = h
        .services
        .credentials
        .issue_agent_token(agent.id, TokenChannel::Rest, None, 3_600_000, now_ms)
        .await
        .expect("issue rest token");
    let bearer = format!("Bearer {}", rest_tok.raw_token_once);

    for expected_remaining in ["2", "1", "0"] {
        let (st, hdrs, _) = h
            .ext_request(Method::GET, "/api/v1/ext/meta", Some(&bearer), &[], None)
            .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(
            hdrs.get("x-ratelimit-limit").and_then(|v| v.to_str().ok()),
            Some("3")
        );
        assert_eq!(
            hdrs.get("x-ratelimit-remaining")
                .and_then(|v| v.to_str().ok()),
            Some(expected_remaining)
        );
    }

    let (st_429, hdrs_429, body_429) = h
        .ext_request(
            Method::GET,
            "/api/v1/ext/meta",
            Some(&bearer),
            &[("x-nookrel-locale", "en")],
            None,
        )
        .await;
    assert_eq!(st_429, StatusCode::TOO_MANY_REQUESTS, "body={body_429}");
    assert_eq!(body_429["code"], "RATE_LIMITED");
    assert_eq!(body_429["retryable"], true);
    assert_eq!(
        hdrs_429
            .get("x-ratelimit-limit")
            .and_then(|v| v.to_str().ok()),
        Some("3")
    );
    assert_eq!(
        hdrs_429
            .get("x-ratelimit-remaining")
            .and_then(|v| v.to_str().ok()),
        Some("0")
    );
    let retry_after: u64 = hdrs_429
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    assert!(
        retry_after >= 1,
        "expected Retry-After >= 1, got {retry_after}"
    );
}

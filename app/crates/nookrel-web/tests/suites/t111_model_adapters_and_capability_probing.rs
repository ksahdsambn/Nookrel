//! T111: Provider-Native Adapter Registry, Synthetic Connection Test & 5-Capability Probing
//! integration tests.

use axum::Router;
use axum::body::Body;
use axum::extract::{Path as AxumPath, State as AxumState};
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use nookrel_adapters::bootstrap::InitRequest;
use nookrel_adapters::db::DbPool;
use nookrel_adapters::projects::CreateProjectInput;
use nookrel_web::auth_api::AppServices;
use nookrel_web::{WebState, build_router_with_state};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;
use tower::ServiceExt;

const BUSINESS_SENTINEL: &str = "CONFIDENTIAL_PROJECT_ROADMAP_Q4_SECRET_42";

struct TestHarness {
    router: Router,
    services: Arc<AppServices>,
    _dir: crate::test_support::TempDirGuard,
}

impl TestHarness {
    async fn new(tag: &str) -> Self {
        let mut dir = std::env::temp_dir();
        let mut rnd = [0u8; 6];
        let _ = nookrel_adapters::fill_random(&mut rnd);
        let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
        dir.push(format!("nookrel-t111-{tag}-{suffix}"));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let db_path = dir.join("nookrel.sqlite");
        let pool = DbPool::open(&db_path, 1, 64).expect("open db pool");
        let services = Arc::new(
            AppServices::new(
                pool,
                &dir,
                Some("init-secret-t111"),
                false,
                Some("http://127.0.0.1:8080".to_owned()),
                None,
            )
            .await
            .expect("init app services"),
        );
        let state = WebState {
            services: Some(services.clone()),
            ..WebState::default()
        };
        let router = build_router_with_state(state);
        Self {
            router,
            services,
            _dir: crate::test_support::TempDirGuard::from_existing(dir),
        }
    }

    async fn setup_root_and_login(&self) -> (String, String, i64, String) {
        let init = self
            .services
            .bootstrap
            .initialize(InitRequest {
                request_id: "req-init-111".to_owned(),
                init_token: "init-secret-t111".to_owned(),
                team_name: "T111 Confidential Team".to_owned(),
                admin_username: "rootadmin".to_owned(),
                admin_email: Some("root@t111.local".to_owned()),
                admin_password: "RootPassword!123".to_owned(),
                visitor_locale: Some("en".to_owned()),
            })
            .await
            .expect("bootstrap root admin");
        let (cookie, csrf) = self.login("rootadmin", "RootPassword!123").await;
        (cookie, csrf, init.admin_user.id, init.admin_user.user_uid)
    }

    async fn create_member_and_login(
        &self,
        admin_user_id: i64,
        username: &str,
        password: &str,
    ) -> (String, String, i64, String) {
        let user = self
            .services
            .onboarding
            .admin_create_user(
                admin_user_id,
                "req-create-member-111",
                username,
                None,
                password,
                "member",
                Some("en"),
            )
            .await
            .expect("create member");
        let uid_for_db = user.user_uid.clone();
        self.services
            .pool
            .write(move |conn| {
                conn.execute(
                    "UPDATE users SET must_change_password = 0 WHERE user_uid = ?1",
                    [uid_for_db],
                )?;
                Ok(())
            })
            .await
            .expect("clear must_change_password");
        let (cookie, csrf) = self.login(username, password).await;
        (cookie, csrf, user.id, user.user_uid)
    }

    async fn login(&self, identifier: &str, password: &str) -> (String, String) {
        let req = Request::builder()
            .method(Method::POST)
            .uri("/api/v1/auth/login")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::HOST, "127.0.0.1:8080")
            .body(Body::from(
                json!({
                    "identifier": identifier,
                    "password": password
                })
                .to_string(),
            ))
            .expect("build login request");
        let resp = self
            .router
            .clone()
            .oneshot(req)
            .await
            .expect("login response");
        assert_eq!(resp.status(), StatusCode::OK);
        let set_cookie = resp
            .headers()
            .get(header::SET_COOKIE)
            .and_then(|v| v.to_str().ok())
            .expect("set-cookie header")
            .split(';')
            .next()
            .expect("cookie pair")
            .to_owned();
        let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .expect("read login body");
        let parsed: Value = serde_json::from_slice(&bytes).expect("parse login json");
        let csrf = parsed["csrf_token"]
            .as_str()
            .expect("csrf token")
            .to_owned();
        (set_cookie, csrf)
    }

    async fn request_json(
        &self,
        method: Method,
        uri: &str,
        cookie: &str,
        csrf: Option<&str>,
        body: Option<Value>,
    ) -> (StatusCode, Value, String) {
        let mut builder = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::HOST, "127.0.0.1:8080")
            .header(header::COOKIE, cookie);
        if let Some(tok) = csrf {
            builder = builder
                .header(header::ORIGIN, "http://127.0.0.1:8080")
                .header("x-csrf-token", tok);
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
            .expect("router oneshot");
        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), 2 * 1024 * 1024)
            .await
            .expect("read response body");
        let raw_text = String::from_utf8_lossy(&bytes).into_owned();
        let val = serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({ "raw": raw_text }));
        (status, val, raw_text)
    }

    async fn approve_loopback_port(&self, cookie: &str, csrf: &str, port: u16) {
        let (st, _, raw) = self
            .request_json(
                Method::POST,
                "/api/v1/ai/outbound-targets",
                cookie,
                Some(csrf),
                Some(json!({
                    "host": "127.0.0.1",
                    "port": port,
                    "allow_http": true,
                    "allow_private_ip": true
                })),
            )
            .await;
        assert_eq!(st, StatusCode::CREATED, "approve loopback target: {raw}");
    }

    #[allow(clippy::too_many_arguments)]
    async fn create_model(
        &self,
        cookie: &str,
        csrf: &str,
        name: &str,
        adapter_kind: &str,
        base_url: &str,
        model_id: &str,
        api_key: &str,
    ) -> String {
        let (st, val, raw) = self
            .request_json(
                Method::POST,
                "/api/v1/ai/models",
                cookie,
                Some(csrf),
                Some(json!({
                    "name": name,
                    "adapter_kind": adapter_kind,
                    "base_url": base_url,
                    "model_id": model_id,
                    "api_key": api_key,
                    "context_window_tokens": 32768,
                    "timeout_ms": 5000
                })),
            )
            .await;
        assert_eq!(st, StatusCode::CREATED, "create model {name}: {raw}");
        val["model"]["model_uid"]
            .as_str()
            .expect("model_uid")
            .to_owned()
    }
}

#[derive(Clone)]
struct MockState {
    expected_key: String,
    support_tools: bool,
    recorded_bodies: Arc<Mutex<Vec<String>>>,
}

async fn spawn_openai_mock(
    expected_key: &str,
    support_tools: bool,
) -> (u16, Arc<Mutex<Vec<String>>>) {
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let state = MockState {
        expected_key: expected_key.to_owned(),
        support_tools,
        recorded_bodies: recorded.clone(),
    };
    let app = Router::new()
        .route("/chat/completions", post(openai_chat_handler))
        .route("/embeddings", post(openai_embed_handler))
        .with_state(state);
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind openai mock");
    let port = listener.local_addr().expect("openai addr").port();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (port, recorded)
}

async fn openai_chat_handler(
    AxumState(state): AxumState<MockState>,
    headers: HeaderMap,
    body: String,
) -> Response {
    let expected_auth = format!("Bearer {}", state.expected_key);
    if headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        != Some(expected_auth.as_str())
    {
        return (StatusCode::UNAUTHORIZED, "bad auth").into_response();
    }
    state
        .recorded_bodies
        .lock()
        .expect("lock")
        .push(body.clone());
    let parsed: Value = serde_json::from_str(&body).unwrap_or_else(|_| json!({}));

    if parsed.get("stream").and_then(Value::as_bool) == Some(true) {
        let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\ndata: [DONE]\n\n";
        return (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "text/event-stream")],
            sse,
        )
            .into_response();
    }
    if parsed.get("tools").is_some() {
        if state.support_tools {
            return (
                StatusCode::OK,
                axum::Json(json!({
                    "id": "chatcmpl-tools",
                    "choices": [{
                        "finish_reason": "tool_calls",
                        "message": {
                            "role": "assistant",
                            "content": null,
                            "tool_calls": [{
                                "id": "call_1",
                                "type": "function",
                                "function": {
                                    "name": "nookrel_synthetic_ping",
                                    "arguments": "{\"ping\":\"pong\"}"
                                }
                            }]
                        }
                    }]
                })),
            )
                .into_response();
        }
        return (
            StatusCode::OK,
            axum::Json(json!({
                "id": "chatcmpl-no-tools",
                "choices": [{
                    "finish_reason": "stop",
                    "message": {
                        "role": "assistant",
                        "content": "tools are not supported"
                    }
                }]
            })),
        )
            .into_response();
    }
    if parsed.get("response_format").is_some() {
        return (
            StatusCode::OK,
            axum::Json(json!({
                "id": "chatcmpl-structured",
                "choices": [{
                    "finish_reason": "stop",
                    "message": {
                        "role": "assistant",
                        "content": "{\"ok\":true}"
                    }
                }]
            })),
        )
            .into_response();
    }
    (
        StatusCode::OK,
        axum::Json(json!({
            "id": "chatcmpl-ok",
            "choices": [{
                "finish_reason": "stop",
                "message": {
                    "role": "assistant",
                    "content": "ok"
                }
            }]
        })),
    )
        .into_response()
}

async fn openai_embed_handler(
    AxumState(state): AxumState<MockState>,
    headers: HeaderMap,
    body: String,
) -> Response {
    let expected_auth = format!("Bearer {}", state.expected_key);
    if headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        != Some(expected_auth.as_str())
    {
        return (StatusCode::UNAUTHORIZED, "bad auth").into_response();
    }
    state.recorded_bodies.lock().expect("lock").push(body);
    (
        StatusCode::OK,
        axum::Json(json!({
            "object": "list",
            "data": [{
                "object": "embedding",
                "index": 0,
                "embedding": [0.12, -0.34, 0.56]
            }]
        })),
    )
        .into_response()
}

async fn spawn_anthropic_mock(expected_key: &str) -> (u16, Arc<Mutex<Vec<String>>>) {
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let state = MockState {
        expected_key: expected_key.to_owned(),
        support_tools: true,
        recorded_bodies: recorded.clone(),
    };
    let app = Router::new()
        .route("/v1/messages", post(anthropic_messages_handler))
        .with_state(state);
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind anthropic mock");
    let port = listener.local_addr().expect("anthropic addr").port();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (port, recorded)
}

async fn anthropic_messages_handler(
    AxumState(state): AxumState<MockState>,
    headers: HeaderMap,
    body: String,
) -> Response {
    if headers.get("x-api-key").and_then(|v| v.to_str().ok()) != Some(state.expected_key.as_str())
        || headers
            .get("anthropic-version")
            .and_then(|v| v.to_str().ok())
            != Some("2023-06-01")
    {
        return (StatusCode::UNAUTHORIZED, "bad anthropic headers").into_response();
    }
    state
        .recorded_bodies
        .lock()
        .expect("lock")
        .push(body.clone());
    let parsed: Value = serde_json::from_str(&body).unwrap_or_else(|_| json!({}));

    if parsed.get("stream").and_then(Value::as_bool) == Some(true) {
        let sse = "event: message_start\ndata: {\"type\":\"message_start\"}\n\nevent: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";
        return (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "text/event-stream")],
            sse,
        )
            .into_response();
    }
    if parsed.get("tools").is_some() {
        return (
            StatusCode::OK,
            axum::Json(json!({
                "id": "msg_tools",
                "type": "message",
                "stop_reason": "tool_use",
                "content": [{
                    "type": "tool_use",
                    "id": "toolu_1",
                    "name": "nookrel_synthetic_ping",
                    "input": { "ping": "pong" }
                }]
            })),
        )
            .into_response();
    }
    if parsed.get("system").is_some() {
        return (
            StatusCode::OK,
            axum::Json(json!({
                "id": "msg_structured",
                "type": "message",
                "stop_reason": "end_turn",
                "content": [{
                    "type": "text",
                    "text": "{\"ok\":true}"
                }]
            })),
        )
            .into_response();
    }
    (
        StatusCode::OK,
        axum::Json(json!({
            "id": "msg_ok",
            "type": "message",
            "stop_reason": "end_turn",
            "content": [{
                "type": "text",
                "text": "ok"
            }]
        })),
    )
        .into_response()
}

async fn spawn_gemini_mock(expected_key: &str) -> (u16, Arc<Mutex<Vec<String>>>) {
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let state = MockState {
        expected_key: expected_key.to_owned(),
        support_tools: true,
        recorded_bodies: recorded.clone(),
    };
    let app = Router::new()
        .route("/v1beta/models/{model_action}", post(gemini_handler))
        .with_state(state);
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind gemini mock");
    let port = listener.local_addr().expect("gemini addr").port();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (port, recorded)
}

async fn gemini_handler(
    AxumState(state): AxumState<MockState>,
    AxumPath(model_action): AxumPath<String>,
    headers: HeaderMap,
    body: String,
) -> Response {
    if headers.get("x-goog-api-key").and_then(|v| v.to_str().ok())
        != Some(state.expected_key.as_str())
    {
        return (StatusCode::UNAUTHORIZED, "bad gemini key").into_response();
    }
    state
        .recorded_bodies
        .lock()
        .expect("lock")
        .push(body.clone());
    let parsed: Value = serde_json::from_str(&body).unwrap_or_else(|_| json!({}));

    if model_action.ends_with(":embedContent") {
        return (
            StatusCode::OK,
            axum::Json(json!({
                "embedding": {
                    "values": [0.25, -0.5, 0.75]
                }
            })),
        )
            .into_response();
    }
    if model_action.ends_with(":streamGenerateContent") {
        let sse = "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"ok\"}]}}]}\n\n";
        return (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "text/event-stream")],
            sse,
        )
            .into_response();
    }
    if parsed.get("tools").is_some() {
        return (
            StatusCode::OK,
            axum::Json(json!({
                "candidates": [{
                    "content": {
                        "role": "model",
                        "parts": [{
                            "functionCall": {
                                "name": "nookrel_synthetic_ping",
                                "args": { "ping": "pong" }
                            }
                        }]
                    }
                }]
            })),
        )
            .into_response();
    }
    if parsed.get("generationConfig").is_some() {
        return (
            StatusCode::OK,
            axum::Json(json!({
                "candidates": [{
                    "content": {
                        "role": "model",
                        "parts": [{ "text": "{\"ok\":true}" }]
                    }
                }]
            })),
        )
            .into_response();
    }
    (
        StatusCode::OK,
        axum::Json(json!({
            "candidates": [{
                "content": {
                    "role": "model",
                    "parts": [{ "text": "ok" }]
                }
            }]
        })),
    )
        .into_response()
}

fn assert_all_requests_synthetic(label: &str, recorded: &Arc<Mutex<Vec<String>>>) {
    let bodies = recorded.lock().expect("lock recorded");
    assert!(
        !bodies.is_empty(),
        "{label}: expected at least one recorded outbound request"
    );
    for (idx, body) in bodies.iter().enumerate() {
        assert!(
            body.contains("Nookrel synthetic"),
            "{label} request #{idx} missing synthetic marker: {body}"
        );
        assert!(
            !body.contains(BUSINESS_SENTINEL),
            "{label} request #{idx} leaked business data!"
        );
        assert!(
            !body.contains("T111 Confidential Team"),
            "{label} request #{idx} leaked team name!"
        );
    }
}

#[tokio::test]
async fn t111_model_adapters_connection_test_and_5_capability_probing() {
    let h = TestHarness::new("adapters").await;
    let (root_cookie, root_csrf, root_id, root_uid) = h.setup_root_and_login().await;
    let (member_cookie, member_csrf, _member_id, _member_uid) = h
        .create_member_and_login(root_id, "member111", "MemberPass!123")
        .await;

    // Seed real business data to prove zero business text is ever sent during connection test or probing.
    h.services
        .projects
        .create_blank_project(
            root_id,
            &root_uid,
            "req-proj-111",
            CreateProjectInput {
                name: BUSINESS_SENTINEL.to_owned(),
                description: format!("Sensitive roadmap: {BUSINESS_SENTINEL}"),
                icon: "folder".to_owned(),
                color: "#2563eb".to_owned(),
                owner_user_id: Some(root_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            1_700_000_000_000,
        )
        .await
        .expect("seed confidential project");

    // Spin up all 4 loopback mock provider servers.
    let openai_full_key = "sk-openai-full-test-111";
    let openai_notools_key = "sk-openai-notools-test-111";
    let anthropic_key = "sk-ant-native-test-111";
    let gemini_key = "AIza-gemini-native-test-111";

    let (openai_full_port, openai_full_log) = spawn_openai_mock(openai_full_key, true).await;
    let (openai_notools_port, openai_notools_log) =
        spawn_openai_mock(openai_notools_key, false).await;
    let (anthropic_port, anthropic_log) = spawn_anthropic_mock(anthropic_key).await;
    let (gemini_port, gemini_log) = spawn_gemini_mock(gemini_key).await;

    for port in [
        openai_full_port,
        openai_notools_port,
        anthropic_port,
        gemini_port,
    ] {
        h.approve_loopback_port(&root_cookie, &root_csrf, port)
            .await;
    }

    let openai_full_uid = h
        .create_model(
            &root_cookie,
            &root_csrf,
            "OpenAI Full",
            "openai_compatible",
            &format!("http://127.0.0.1:{openai_full_port}"),
            "gpt-4.1-mini",
            openai_full_key,
        )
        .await;
    let openai_notools_uid = h
        .create_model(
            &root_cookie,
            &root_csrf,
            "OpenAI No Tools",
            "openai_compatible",
            &format!("http://127.0.0.1:{openai_notools_port}"),
            "gpt-text-only",
            openai_notools_key,
        )
        .await;
    let anthropic_uid = h
        .create_model(
            &root_cookie,
            &root_csrf,
            "Anthropic Native",
            "anthropic_native",
            &format!("http://127.0.0.1:{anthropic_port}"),
            "claude-sonnet-4-20250514",
            anthropic_key,
        )
        .await;
    let gemini_uid = h
        .create_model(
            &root_cookie,
            &root_csrf,
            "Gemini Native",
            "gemini_native",
            &format!("http://127.0.0.1:{gemini_port}"),
            "gemini-2.5-flash",
            gemini_key,
        )
        .await;

    // 1. Non-admin gets 403 on test-connection and probe
    let (st_conn_member, val_conn_member, _) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/ai/models/{openai_full_uid}/test-connection"),
            &member_cookie,
            Some(&member_csrf),
            None,
        )
        .await;
    assert_eq!(st_conn_member, StatusCode::FORBIDDEN);
    assert_eq!(val_conn_member["code"], "ADMIN_REQUIRED");

    let (st_probe_member, val_probe_member, _) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/ai/models/{openai_full_uid}/probe"),
            &member_cookie,
            Some(&member_csrf),
            None,
        )
        .await;
    assert_eq!(st_probe_member, StatusCode::FORBIDDEN);
    assert_eq!(val_probe_member["code"], "ADMIN_REQUIRED");

    // 2. Test-connection succeeds with ok=true, synthetic_only=true across all 4 models
    for (uid, expected_adapter) in [
        (&openai_full_uid, "openai_compatible"),
        (&openai_notools_uid, "openai_compatible"),
        (&anthropic_uid, "anthropic_native"),
        (&gemini_uid, "gemini_native"),
    ] {
        let (st, val, raw) = h
            .request_json(
                Method::POST,
                &format!("/api/v1/ai/models/{uid}/test-connection"),
                &root_cookie,
                Some(&root_csrf),
                None,
            )
            .await;
        assert_eq!(st, StatusCode::OK, "test-connection {uid}: {raw}");
        assert_eq!(val["result"]["ok"], true);
        assert_eq!(val["result"]["synthetic_only"], true);
        assert_eq!(val["result"]["adapter_kind"], expected_adapter);
        assert_eq!(val["result"]["target_host"], "127.0.0.1");
    }

    // 3. Probe OpenAI Full: all 5 capabilities true, text_assist_only=false, in_app_weights=false
    let (st, val, raw) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/ai/models/{openai_full_uid}/probe"),
            &root_cookie,
            Some(&root_csrf),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "probe openai full: {raw}");
    assert_eq!(val["capabilities"]["streaming"], true);
    assert_eq!(val["capabilities"]["structured_output"], true);
    assert_eq!(val["capabilities"]["tools"], true);
    assert_eq!(val["capabilities"]["vision"], true);
    assert_eq!(val["capabilities"]["embedding"], true);
    assert_eq!(val["capabilities"]["text_assist_only"], false);
    assert_eq!(val["capabilities"]["in_app_weights"], false);
    assert_eq!(val["model"]["capabilities"]["tools"], true);
    assert_eq!(val["model"]["capabilities"]["text_assist_only"], false);

    // 4. Probe OpenAI No Tools: tools=false -> text_assist_only=true, in_app_weights=false
    let (st, val, raw) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/ai/models/{openai_notools_uid}/probe"),
            &root_cookie,
            Some(&root_csrf),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "probe openai no tools: {raw}");
    assert_eq!(val["capabilities"]["streaming"], true);
    assert_eq!(val["capabilities"]["structured_output"], true);
    assert_eq!(val["capabilities"]["tools"], false);
    assert_eq!(val["capabilities"]["vision"], true);
    assert_eq!(val["capabilities"]["embedding"], true);
    assert_eq!(val["capabilities"]["text_assist_only"], true);
    assert_eq!(val["capabilities"]["in_app_weights"], false);

    // 5. Probe Anthropic Native: streaming/structured/tools/vision=true, embedding=false with diagnostic
    let (st, val, raw) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/ai/models/{anthropic_uid}/probe"),
            &root_cookie,
            Some(&root_csrf),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "probe anthropic: {raw}");
    assert_eq!(val["capabilities"]["streaming"], true);
    assert_eq!(val["capabilities"]["structured_output"], true);
    assert_eq!(val["capabilities"]["tools"], true);
    assert_eq!(val["capabilities"]["vision"], true);
    assert_eq!(val["capabilities"]["embedding"], false);
    assert_eq!(val["capabilities"]["text_assist_only"], false);
    assert_eq!(val["capabilities"]["in_app_weights"], false);
    let emb_diag = val["capabilities"]["diagnostics"]["embedding"]
        .as_str()
        .unwrap_or("");
    assert!(
        emb_diag.contains("unsupported_by_adapter"),
        "expected anthropic embedding diagnostic, got: {emb_diag}"
    );

    // 6. Probe Gemini Native: all 5 capabilities true, text_assist_only=false, in_app_weights=false
    let (st, val, raw) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/ai/models/{gemini_uid}/probe"),
            &root_cookie,
            Some(&root_csrf),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "probe gemini: {raw}");
    assert_eq!(val["capabilities"]["streaming"], true);
    assert_eq!(val["capabilities"]["structured_output"], true);
    assert_eq!(val["capabilities"]["tools"], true);
    assert_eq!(val["capabilities"]["vision"], true);
    assert_eq!(val["capabilities"]["embedding"], true);
    assert_eq!(val["capabilities"]["text_assist_only"], false);
    assert_eq!(val["capabilities"]["in_app_weights"], false);

    // 7. Verify capabilities_json persisted in SQLite & audit_logs recorded ai.model_probed without secrets
    let notools_uid_db = openai_notools_uid.clone();
    let (persisted_json, probe_audit_count, secret_leak_count) = h
        .services
        .pool
        .read(move |conn| {
            let cap_json: String = conn.query_row(
                "SELECT capabilities_json FROM ai_models WHERE model_uid = ?1",
                [&notools_uid_db],
                |r| r.get(0),
            )?;
            let audit_cnt: i64 = conn.query_row(
                "SELECT COUNT(*) FROM audit_logs WHERE action = 'ai.model_probed'",
                [],
                |r| r.get(0),
            )?;
            let leak_cnt: i64 = conn.query_row(
                "SELECT COUNT(*) FROM audit_logs
                 WHERE detail LIKE '%sk-openai-%'
                    OR detail LIKE '%sk-ant-%'
                    OR detail LIKE '%AIza-gemini-%'",
                [],
                |r| r.get(0),
            )?;
            Ok((cap_json, audit_cnt, leak_cnt))
        })
        .await
        .expect("read persisted capabilities and audit logs");

    let persisted: Value = serde_json::from_str(&persisted_json).expect("parse persisted json");
    assert_eq!(persisted["tools"], false);
    assert_eq!(persisted["text_assist_only"], true);
    assert_eq!(persisted["in_app_weights"], false);
    assert_eq!(probe_audit_count, 4);
    assert_eq!(secret_leak_count, 0);

    // 8. Verify EVERY recorded outbound request across all 4 mock servers was strictly synthetic
    assert_all_requests_synthetic("openai_full", &openai_full_log);
    assert_all_requests_synthetic("openai_notools", &openai_notools_log);
    assert_all_requests_synthetic("anthropic_native", &anthropic_log);
    assert_all_requests_synthetic("gemini_native", &gemini_log);
}

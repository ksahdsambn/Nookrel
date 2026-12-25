//! T112: Controlled AI Streaming Runtime, Concurrency Backpressure (max=3), Timeout/Stop,
//! Draft Preservation, No Auto-Failover, Locale Injection & Idempotent Metering integration tests.

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{Method, Request, StatusCode, header};
use axum::response::Response;
use axum::routing::post;
use nookrel_adapters::bootstrap::InitRequest;
use nookrel_adapters::db::DbPool;
use nookrel_web::auth_api::AppServices;
use nookrel_web::{WebState, build_router_with_state};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::Notify;
use tokio_stream::wrappers::UnboundedReceiverStream;
use tower::ServiceExt;

#[derive(Clone, Copy, PartialEq, Eq)]
enum MockMode {
    Healthy,
    Truncated,
    Slow { delay_ms: u64 },
    ControlledGate,
}

struct MockUpstreamState {
    mode: Mutex<MockMode>,
    hits: AtomicUsize,
    in_flight: AtomicUsize,
    recorded_bodies: Mutex<Vec<Value>>,
    gate_notify: Notify,
}

impl MockUpstreamState {
    fn new(mode: MockMode) -> Arc<Self> {
        Arc::new(Self {
            mode: Mutex::new(mode),
            hits: AtomicUsize::new(0),
            in_flight: AtomicUsize::new(0),
            recorded_bodies: Mutex::new(Vec::new()),
            gate_notify: Notify::new(),
        })
    }

    fn set_mode(&self, mode: MockMode) {
        *self.mode.lock().expect("mock mode lock") = mode;
    }

    fn hits(&self) -> usize {
        self.hits.load(Ordering::SeqCst)
    }

    fn last_body(&self) -> Option<Value> {
        self.recorded_bodies
            .lock()
            .expect("recorded bodies lock")
            .last()
            .cloned()
    }
}

async fn mock_chat_completions(
    State(st): State<Arc<MockUpstreamState>>,
    body: axum::body::Bytes,
) -> Response {
    st.hits.fetch_add(1, Ordering::SeqCst);
    if let Ok(parsed) = serde_json::from_slice::<Value>(&body) {
        st.recorded_bodies
            .lock()
            .expect("recorded bodies lock")
            .push(parsed);
    }
    let mode = *st.mode.lock().expect("mock mode lock");

    match mode {
        MockMode::Healthy => {
            let sse = concat!(
                "data: {\"choices\":[{\"delta\":{\"content\":\"Hello \"}}]}\n\n",
                "data: {\"choices\":[{\"delta\":{\"content\":\"Nookrel\"}}]}\n\n",
                "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":12,\"completion_tokens\":8,\"total_tokens\":20}}\n\n",
                "data: [DONE]\n\n"
            );
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "text/event-stream")
                .body(Body::from(sse))
                .expect("build healthy sse response")
        }
        MockMode::Truncated => {
            // Sends 1 chunk and closes WITHOUT [DONE] or finish_reason!
            let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"Halfway\"}}]}\n\n";
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "text/event-stream")
                .body(Body::from(sse))
                .expect("build truncated sse response")
        }
        MockMode::Slow { delay_ms } => {
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            let sse = concat!(
                "data: {\"choices\":[{\"delta\":{\"content\":\"Late\"}}]}\n\n",
                "data: [DONE]\n\n"
            );
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "text/event-stream")
                .body(Body::from(sse))
                .expect("build slow sse response")
        }
        MockMode::ControlledGate => {
            let (tx, rx) =
                tokio::sync::mpsc::unbounded_channel::<Result<String, std::convert::Infallible>>();
            let st_clone = st.clone();
            tokio::spawn(async move {
                st_clone.in_flight.fetch_add(1, Ordering::SeqCst);
                let _ = tx.send(Ok(
                    "data: {\"choices\":[{\"delta\":{\"content\":\"Part1 \"}}]}\n\n".to_owned(),
                ));
                st_clone.gate_notify.notified().await;
                let _ = tx.send(Ok(
                    "data: {\"choices\":[{\"delta\":{\"content\":\"Part2\"},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":10,\"total_tokens\":20}}\n\n".to_owned(),
                ));
                let _ = tx.send(Ok("data: [DONE]\n\n".to_owned()));
                st_clone.in_flight.fetch_sub(1, Ordering::SeqCst);
            });
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "text/event-stream")
                .body(Body::from_stream(UnboundedReceiverStream::new(rx)))
                .expect("build gated sse response")
        }
    }
}

async fn spawn_mock_upstream(mode: MockMode) -> (u16, Arc<MockUpstreamState>) {
    let st = MockUpstreamState::new(mode);
    let app = Router::new()
        .route("/v1/chat/completions", post(mock_chat_completions))
        .with_state(st.clone());
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock upstream");
    let port = listener.local_addr().expect("local addr").port();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (port, st)
}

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
        dir.push(format!("nookrel-t112-{tag}-{suffix}"));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let db_path = dir.join("nookrel.sqlite");
        let pool = DbPool::open(&db_path, 1, 64).expect("open db pool");
        let services = Arc::new(
            AppServices::new(
                pool,
                &dir,
                Some("init-secret-t112"),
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

    async fn setup_root_and_login(&self) -> (String, String, String) {
        let init = self
            .services
            .bootstrap
            .initialize(InitRequest {
                request_id: "req-init-112".to_owned(),
                init_token: "init-secret-t112".to_owned(),
                team_name: "T112 Team".to_owned(),
                admin_username: "rootadmin".to_owned(),
                admin_email: Some("root@t112.local".to_owned()),
                admin_password: "RootPassword!123".to_owned(),
                visitor_locale: None, // defaults to zh-CN
            })
            .await
            .expect("bootstrap root admin");
        let (cookie, csrf) = self.login("rootadmin", "RootPassword!123").await;
        (cookie, csrf, init.admin_user.user_uid)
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

    async fn request_raw(
        &self,
        method: Method,
        uri: &str,
        cookie: &str,
        csrf: Option<&str>,
        accept: Option<&str>,
        body: Option<Value>,
    ) -> (StatusCode, String, String) {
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
        if let Some(acc) = accept {
            builder = builder.header(header::ACCEPT, acc);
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
        let content_type = resp
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_owned();
        let bytes = axum::body::to_bytes(resp.into_body(), 2 * 1024 * 1024)
            .await
            .expect("read response body");
        let raw_text = String::from_utf8_lossy(&bytes).into_owned();
        (status, content_type, raw_text)
    }

    async fn request_json(
        &self,
        method: Method,
        uri: &str,
        cookie: &str,
        csrf: Option<&str>,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let (status, _, raw) = self
            .request_raw(method, uri, cookie, csrf, None, body)
            .await;
        let val = serde_json::from_slice(raw.as_bytes()).unwrap_or_else(|_| json!({ "raw": raw }));
        (status, val)
    }

    async fn approve_loopback_port(&self, cookie: &str, csrf: &str, port: u16) {
        let (st, val) = self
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
        assert_eq!(st, StatusCode::CREATED, "approve target failed: {val}");
    }

    #[allow(clippy::too_many_arguments)]
    async fn create_model(
        &self,
        cookie: &str,
        csrf: &str,
        name: &str,
        port: u16,
        is_default: bool,
        daily_token_limit: i64,
        capabilities: Value,
    ) -> String {
        let (st, val) = self
            .request_json(
                Method::POST,
                "/api/v1/ai/models",
                cookie,
                Some(csrf),
                Some(json!({
                    "name": name,
                    "adapter_kind": "openai_compatible",
                    "base_url": format!("http://127.0.0.1:{port}/v1"),
                    "model_id": "mock-gpt",
                    "api_key": "sk-t112-secret-key-do-not-leak",
                    "context_window_tokens": 4096,
                    "timeout_ms": 5000,
                    "is_default": is_default,
                    "daily_token_limit": daily_token_limit,
                    "capabilities": capabilities
                })),
            )
            .await;
        assert_eq!(st, StatusCode::CREATED, "create model failed: {val}");
        val["model"]["model_uid"]
            .as_str()
            .expect("model_uid")
            .to_owned()
    }
}

#[tokio::test]
async fn t112_test1_streaming_json_sse_and_locale_injection() {
    let h = TestHarness::new("t1").await;
    let (cookie, csrf, _) = h.setup_root_and_login().await;
    let (port, mock) = spawn_mock_upstream(MockMode::Healthy).await;
    h.approve_loopback_port(&cookie, &csrf, port).await;
    let model_uid = h
        .create_model(
            &cookie,
            &csrf,
            "Primary Stream Model",
            port,
            true,
            0,
            json!({ "streaming": true, "tools": true }),
        )
        .await;

    // 1a. Default JSON streaming run -> zh-CN locale injected in system message
    let (st, val) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/runs/stream",
            &cookie,
            Some(&csrf),
            Some(json!({
                "model_uid": model_uid,
                "prompt": "Summarize sprint status"
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "stream json failed: {val}");
    assert_eq!(val["run"]["status"], "completed");
    assert_eq!(val["run"]["output_locale"], "zh-CN");
    assert_eq!(val["output"], "Hello Nookrel");
    assert_eq!(val["chunks"], json!(["Hello ", "Nookrel"]));
    let last_req = mock.last_body().expect("recorded upstream request");
    let sys_msg = last_req["messages"][0]["content"].as_str().unwrap_or("");
    assert!(
        sys_msg.contains("Respond in zh-CN."),
        "expected zh-CN locale injection, got: {sys_msg}"
    );

    // 1b. SSE streaming run with explicit `output_locale: "en"` override
    let (st_sse, ct_sse, raw_sse) = h
        .request_raw(
            Method::POST,
            "/api/v1/ai/runs/stream",
            &cookie,
            Some(&csrf),
            Some("text/event-stream"),
            Some(json!({
                "model_uid": model_uid,
                "prompt": "Summarize sprint status in English",
                "output_locale": "en"
            })),
        )
        .await;
    assert_eq!(st_sse, StatusCode::OK);
    assert!(
        ct_sse.contains("text/event-stream"),
        "expected text/event-stream, got: {ct_sse}"
    );
    assert!(
        raw_sse.contains("event: run_started"),
        "missing run_started"
    );
    assert!(raw_sse.contains("event: delta"), "missing delta");
    assert!(raw_sse.contains("event: done"), "missing done");
    assert!(raw_sse.contains("Hello Nookrel"), "missing final output");
    let last_req_en = mock.last_body().expect("recorded en request");
    let sys_msg_en = last_req_en["messages"][0]["content"].as_str().unwrap_or("");
    assert!(
        sys_msg_en.contains("Respond in en."),
        "expected en locale override injection, got: {sys_msg_en}"
    );
}

#[tokio::test]
async fn t112_test2_quota_exhaustion_preserves_draft_and_zero_auto_failover() {
    let h = TestHarness::new("t2").await;
    let (cookie, csrf, _) = h.setup_root_and_login().await;
    let (primary_port, primary_mock) = spawn_mock_upstream(MockMode::Healthy).await;
    let (fallback_port, fallback_mock) = spawn_mock_upstream(MockMode::Healthy).await;
    h.approve_loopback_port(&cookie, &csrf, primary_port).await;
    h.approve_loopback_port(&cookie, &csrf, fallback_port).await;

    // Primary model with tight daily_token_limit = 20 (first run uses 20 tokens).
    let primary_uid = h
        .create_model(
            &cookie,
            &csrf,
            "Primary Limited",
            primary_port,
            true,
            20,
            json!({ "streaming": true }),
        )
        .await;
    // Secondary fallback model configured as well — MUST receive 0 requests!
    let _fallback_uid = h
        .create_model(
            &cookie,
            &csrf,
            "Secondary Fallback",
            fallback_port,
            false,
            100_000,
            json!({ "streaming": true }),
        )
        .await;

    // First run consumes 20 tokens and succeeds.
    let (st1, val1) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/runs/stream",
            &cookie,
            Some(&csrf),
            Some(json!({
                "model_uid": primary_uid,
                "prompt": "First call within quota"
            })),
        )
        .await;
    assert_eq!(st1, StatusCode::OK, "first run should succeed: {val1}");
    assert_eq!(val1["run"]["total_tokens"], 20);
    assert_eq!(primary_mock.hits(), 1);
    assert_eq!(fallback_mock.hits(), 0);

    // Second run exceeds daily_token_limit -> 429 QUOTA_EXCEEDED, draft preserved, ZERO auto-failover!
    let draft_prompt = "Important draft that must not be lost on quota exhaustion";
    let (st2, val2) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/runs/stream",
            &cookie,
            Some(&csrf),
            Some(json!({
                "model_uid": primary_uid,
                "prompt": draft_prompt
            })),
        )
        .await;
    assert_eq!(st2, StatusCode::TOO_MANY_REQUESTS, "expected 429: {val2}");
    assert_eq!(val2["code"], "QUOTA_EXCEEDED");
    assert_eq!(val2["draft_text"], draft_prompt);
    let quota_run_uid = val2["run_uid"].as_str().expect("quota run_uid");

    // Verify DB record has status=quota_exceeded and preserved draft_text.
    let (st_get, val_get) = h
        .request_json(
            Method::GET,
            &format!("/api/v1/ai/runs/{quota_run_uid}"),
            &cookie,
            None,
            None,
        )
        .await;
    assert_eq!(st_get, StatusCode::OK);
    assert_eq!(val_get["run"]["status"], "quota_exceeded");
    assert_eq!(val_get["run"]["draft_text"], draft_prompt);
    assert_eq!(primary_mock.hits(), 1, "primary should not be hit again");
    assert_eq!(
        fallback_mock.hits(),
        0,
        "fallback model MUST receive 0 requests (no auto-failover)"
    );
}

#[tokio::test]
async fn t112_test3_partial_truncated_stream_never_completed_and_retry_succeeds() {
    let h = TestHarness::new("t3").await;
    let (cookie, csrf, _) = h.setup_root_and_login().await;
    let (port, mock) = spawn_mock_upstream(MockMode::Truncated).await;
    h.approve_loopback_port(&cookie, &csrf, port).await;
    let model_uid = h
        .create_model(
            &cookie,
            &csrf,
            "Truncating Model",
            port,
            true,
            0,
            json!({ "streaming": true }),
        )
        .await;

    let draft_prompt = "Original draft prompt for retry verification";
    let (st, val) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/runs/stream",
            &cookie,
            Some(&csrf),
            Some(json!({
                "model_uid": model_uid,
                "prompt": draft_prompt
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(val["run"]["status"], "failed");
    assert_ne!(val["run"]["status"], "completed");
    assert_eq!(val["run"]["error_code"], "UPSTREAM_PARTIAL_RESPONSE");
    assert_eq!(val["run"]["draft_text"], draft_prompt);
    assert_eq!(val["run"]["partial_output"], "Halfway");
    let failed_run_uid = val["run"]["run_uid"].as_str().expect("failed run_uid");

    // Switch mock to healthy and retry using preserved draft on the exact same model.
    mock.set_mode(MockMode::Healthy);
    let (st_retry, val_retry) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/ai/runs/{failed_run_uid}/retry"),
            &cookie,
            Some(&csrf),
            None,
        )
        .await;
    assert_eq!(st_retry, StatusCode::OK, "retry failed: {val_retry}");
    assert_eq!(val_retry["run"]["status"], "completed");
    assert_eq!(val_retry["run"]["model_uid"], model_uid);
    assert_eq!(val_retry["run"]["draft_text"], draft_prompt);
    assert_eq!(val_retry["output"], "Hello Nookrel");
    let retry_req = mock.last_body().expect("retry recorded request");
    assert_eq!(retry_req["messages"][1]["content"], draft_prompt);
}

#[tokio::test]
async fn t112_test4_timeout_and_stop_in_flight_stream() {
    let h = TestHarness::new("t4").await;
    let (cookie, csrf, _) = h.setup_root_and_login().await;
    let (port, mock) = spawn_mock_upstream(MockMode::Slow { delay_ms: 1500 }).await;
    h.approve_loopback_port(&cookie, &csrf, port).await;
    let model_uid = h
        .create_model(
            &cookie,
            &csrf,
            "Slow Model",
            port,
            true,
            0,
            json!({ "streaming": true }),
        )
        .await;

    // 4a. Upstream timeout -> failed (UPSTREAM_TIMEOUT) with draft preserved.
    let timeout_draft = "Draft preserved on upstream timeout";
    let (st_to, val_to) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/runs/stream",
            &cookie,
            Some(&csrf),
            Some(json!({
                "model_uid": model_uid,
                "prompt": timeout_draft,
                "timeout_ms_override": 150
            })),
        )
        .await;
    assert_eq!(st_to, StatusCode::OK);
    assert_eq!(val_to["run"]["status"], "failed");
    assert_eq!(val_to["run"]["error_code"], "UPSTREAM_TIMEOUT");
    assert_eq!(val_to["run"]["draft_text"], timeout_draft);

    // 4b. Stop an in-flight slow stream via POST /api/v1/ai/runs/{run_uid}/stop.
    mock.set_mode(MockMode::ControlledGate);
    let router_clone = h.router.clone();
    let cookie_clone = cookie.clone();
    let csrf_clone = csrf.clone();
    let muid_clone = model_uid.clone();
    let stop_draft = "Draft preserved when user clicks Stop";
    let in_flight_task = tokio::spawn(async move {
        let req = Request::builder()
            .method(Method::POST)
            .uri("/api/v1/ai/runs/stream")
            .header(header::HOST, "127.0.0.1:8080")
            .header(header::ORIGIN, "http://127.0.0.1:8080")
            .header(header::COOKIE, cookie_clone)
            .header("x-csrf-token", csrf_clone)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({
                    "model_uid": muid_clone,
                    "prompt": stop_draft,
                    "timeout_ms_override": 10_000
                })
                .to_string(),
            ))
            .expect("build stream req");
        let resp = router_clone.oneshot(req).await.expect("oneshot");
        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .expect("read body");
        let parsed: Value = serde_json::from_slice(&bytes).expect("parse json");
        (status, parsed)
    });

    // Wait until the streaming run is active in-flight and registered in active_cancels.
    let mut active_run_uid: Option<String> = None;
    for _ in 0..100 {
        if mock.in_flight.load(Ordering::SeqCst) >= 1
            && let Some(uid) = h.services.ai_runtime.active_run_uids().into_iter().next()
        {
            active_run_uid = Some(uid);
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let run_uid = active_run_uid.expect("expected active streaming run_uid");

    // Issue stop request.
    let (st_stop, val_stop) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/ai/runs/{run_uid}/stop"),
            &cookie,
            Some(&csrf),
            None,
        )
        .await;
    assert_eq!(st_stop, StatusCode::OK, "stop failed: {val_stop}");
    assert_eq!(val_stop["run"]["status"], "stopped");

    let (st_done, val_done) = in_flight_task.await.expect("join in-flight stream");
    assert_eq!(st_done, StatusCode::OK);
    assert_eq!(val_done["run"]["status"], "stopped");
    assert_eq!(val_done["run"]["draft_text"], stop_draft);

    // Release mock gate task so background handler finishes cleanly.
    mock.gate_notify.notify_waiters();
}

#[tokio::test]
async fn t112_test5_concurrency_cap_of_3_and_recovery_after_release() {
    let h = TestHarness::new("t5").await;
    let (cookie, csrf, _) = h.setup_root_and_login().await;
    let (port, mock) = spawn_mock_upstream(MockMode::ControlledGate).await;
    h.approve_loopback_port(&cookie, &csrf, port).await;
    let model_uid = h
        .create_model(
            &cookie,
            &csrf,
            "Concurrency Test Model",
            port,
            true,
            0,
            json!({ "streaming": true }),
        )
        .await;

    // Spawn 3 concurrent streaming runs.
    let mut handles = Vec::new();
    for i in 0..3 {
        let router_clone = h.router.clone();
        let cookie_clone = cookie.clone();
        let csrf_clone = csrf.clone();
        let muid_clone = model_uid.clone();
        handles.push(tokio::spawn(async move {
            let req = Request::builder()
                .method(Method::POST)
                .uri("/api/v1/ai/runs/stream")
                .header(header::HOST, "127.0.0.1:8080")
                .header(header::ORIGIN, "http://127.0.0.1:8080")
                .header(header::COOKIE, cookie_clone)
                .header("x-csrf-token", csrf_clone)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "model_uid": muid_clone,
                        "prompt": format!("Concurrent prompt #{i}"),
                        "timeout_ms_override": 10_000
                    })
                    .to_string(),
                ))
                .expect("build concurrent req");
            let resp = router_clone.oneshot(req).await.expect("oneshot");
            let status = resp.status();
            let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
                .await
                .expect("read body");
            let parsed: Value = serde_json::from_slice(&bytes).expect("parse json");
            (status, parsed)
        }));
    }

    // Wait until all 3 streams hold concurrency permits.
    for _ in 0..150 {
        if h.services.ai_runtime.active_ai_streams() == 3
            && mock.in_flight.load(Ordering::SeqCst) == 3
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(h.services.ai_runtime.active_ai_streams(), 3);

    // Check usage telemetry reports 3/3 active streams.
    let (st_u, val_u) = h
        .request_json(Method::GET, "/api/v1/ai/usage", &cookie, None, None)
        .await;
    assert_eq!(st_u, StatusCode::OK);
    assert_eq!(val_u["max_ai_streams"], 3);
    assert_eq!(val_u["active_ai_streams"], 3);

    // 4th concurrent request MUST be rejected with 429 CONCURRENCY_LIMIT and draft preserved.
    let fourth_draft = "Fourth prompt rejected by backpressure";
    let (st4, val4) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/runs/stream",
            &cookie,
            Some(&csrf),
            Some(json!({
                "model_uid": model_uid,
                "prompt": fourth_draft
            })),
        )
        .await;
    assert_eq!(st4, StatusCode::TOO_MANY_REQUESTS, "expected 429: {val4}");
    assert_eq!(val4["code"], "CONCURRENCY_LIMIT");
    assert_eq!(val4["draft_text"], fourth_draft);

    // Release the 3 active streams and verify all complete cleanly.
    mock.gate_notify.notify_waiters();
    for handle in handles {
        let (st, val) = handle.await.expect("join concurrent stream");
        assert_eq!(st, StatusCode::OK);
        assert_eq!(val["run"]["status"], "completed");
    }
    assert_eq!(h.services.ai_runtime.active_ai_streams(), 0);

    // Once released, a new run succeeds!
    mock.set_mode(MockMode::Healthy);
    let (st5, val5) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/runs/stream",
            &cookie,
            Some(&csrf),
            Some(json!({
                "model_uid": model_uid,
                "prompt": "Fifth prompt after backpressure cleared"
            })),
        )
        .await;
    assert_eq!(st5, StatusCode::OK);
    assert_eq!(val5["run"]["status"], "completed");
}

#[tokio::test]
async fn t112_test6_idempotent_metering_prevents_double_counting() {
    let h = TestHarness::new("t6").await;
    let (cookie, csrf, _) = h.setup_root_and_login().await;
    let (port, mock) = spawn_mock_upstream(MockMode::Healthy).await;
    h.approve_loopback_port(&cookie, &csrf, port).await;
    let model_uid = h
        .create_model(
            &cookie,
            &csrf,
            "Metered Model",
            port,
            true,
            0,
            json!({ "streaming": true }),
        )
        .await;

    let body = json!({
        "model_uid": model_uid,
        "prompt": "Generate quarterly summary",
        "idempotency_key": "idem-t112-001"
    });

    let (st1, val1) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/runs/stream",
            &cookie,
            Some(&csrf),
            Some(body.clone()),
        )
        .await;
    assert_eq!(st1, StatusCode::OK);
    assert_eq!(val1["run"]["status"], "completed");
    assert_eq!(val1["idempotent_replay"], false);
    let first_run_uid = val1["run"]["run_uid"].as_str().expect("first run_uid");

    // Second call with identical idempotency_key replays without hitting upstream or double-counting.
    let (st2, val2) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/runs/stream",
            &cookie,
            Some(&csrf),
            Some(body),
        )
        .await;
    assert_eq!(st2, StatusCode::OK);
    assert_eq!(val2["idempotent_replay"], true);
    assert_eq!(val2["run"]["run_uid"], first_run_uid);
    assert_eq!(mock.hits(), 1, "upstream must only be called once");

    let (st_u, val_u) = h
        .request_json(Method::GET, "/api/v1/ai/usage", &cookie, None, None)
        .await;
    assert_eq!(st_u, StatusCode::OK);
    assert_eq!(val_u["usage"]["total_tokens"], 20);
    assert_eq!(val_u["usage"]["total_runs"], 1);
}

#[tokio::test]
async fn t112_test7_require_tools_rejected_on_text_assist_only_model() {
    let h = TestHarness::new("t7").await;
    let (cookie, csrf, _) = h.setup_root_and_login().await;
    let (port, mock) = spawn_mock_upstream(MockMode::Healthy).await;
    h.approve_loopback_port(&cookie, &csrf, port).await;
    let model_uid = h
        .create_model(
            &cookie,
            &csrf,
            "Text Assist Only Model",
            port,
            true,
            0,
            json!({
                "streaming": true,
                "tools": false,
                "text_assist_only": true
            }),
        )
        .await;

    let (st, val) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/runs/stream",
            &cookie,
            Some(&csrf),
            Some(json!({
                "model_uid": model_uid,
                "prompt": "Create 3 tasks in this project",
                "require_tools": true
            })),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "expected 400: {val}");
    assert_eq!(val["code"], "CAPABILITY_UNSUPPORTED");
    assert_eq!(
        mock.hits(),
        0,
        "upstream must not be called when capability is unsupported"
    );
}

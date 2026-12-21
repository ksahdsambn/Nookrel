//! T143 End-to-End HTTP Integration Tests.
//!
//! Covers target SSRF rejection (metadata IP and unapproved private IP), one-time signing secret
//! reveal with zero re-read echo, signed agent_dispatch.created webhook triggering Agent REST
//! claim without leaking raw business body, 302 redirect to metadata IP blocked, timeout and
//! flaky dead-letter manual resend, and signed public inbound webhook receiver with invalid
//! signature (401), expired timestamp (401), deduplication (201 then 200), and zero business
//! table mutations.

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use nookrel_adapters::bootstrap::InitRequest;
use nookrel_adapters::db::DbPool;
use nookrel_adapters::external_ops::RateLimitConfig;
use nookrel_adapters::projects::CreateProjectInput;
use nookrel_adapters::webhooks::{compute_webhook_signature, verify_webhook_signature};
use nookrel_domain::sha256_b64url;
use nookrel_web::auth_api::AppServices;
use nookrel_web::{WebState, build_router_with_state};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use time::OffsetDateTime;
use tokio::sync::Mutex;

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
                 ) VALUES (?1, ?2, ?3, ?4, 't143-web-test', '127.0.0.1', 1, ?5, ?5, ?6)",
                (suid, user_id, hash, c, now_ms, now_ms + 3_600_000),
            )?;
            Ok(())
        })
        .await
        .expect("seed session");
    (format!("nookrel_session={raw_token}"), csrf.to_owned())
}

type CapturedEntry = (HashMap<String, String>, String);

#[derive(Clone)]
struct ReceiverState {
    captured: Arc<Mutex<Vec<CapturedEntry>>>,
    flaky_hits: Arc<AtomicUsize>,
}

async fn recv_ok(State(st): State<ReceiverState>, headers: HeaderMap, body: Bytes) -> Response {
    let mut map = HashMap::new();
    for (k, v) in &headers {
        if let Ok(s) = v.to_str() {
            map.insert(k.as_str().to_ascii_lowercase(), s.to_owned());
        }
    }
    let body_str = String::from_utf8_lossy(&body).to_string();
    st.captured.lock().await.push((map, body_str));
    (StatusCode::OK, "ok").into_response()
}

async fn recv_flaky(State(st): State<ReceiverState>) -> Response {
    let hit = st.flaky_hits.fetch_add(1, Ordering::SeqCst);
    if hit == 0 {
        (StatusCode::INTERNAL_SERVER_ERROR, "fail").into_response()
    } else {
        (StatusCode::OK, "ok").into_response()
    }
}

async fn recv_timeout() -> Response {
    tokio::time::sleep(Duration::from_millis(1000)).await;
    (StatusCode::OK, "late").into_response()
}

async fn recv_redirect_meta() -> Response {
    (
        StatusCode::FOUND,
        [(
            axum::http::header::LOCATION,
            "http://169.254.169.254/latest/meta-data/",
        )],
    )
        .into_response()
}

#[tokio::test]
async fn t143_http_webhooks_ssrf_dispatch_claim_resend_and_inbound_dedup() {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();

    let mut dir: PathBuf = std::env::temp_dir();
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    dir.push(format!("nookrel-t143-web-{suffix}"));
    std::fs::create_dir_all(&dir).expect("create temp dir");

    // Start mock webhook receiver server
    let recv_state = ReceiverState {
        captured: Arc::new(Mutex::new(Vec::new())),
        flaky_hits: Arc::new(AtomicUsize::new(0)),
    };
    let recv_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind receiver");
    let recv_addr = recv_listener.local_addr().expect("recv addr");
    let recv_router = Router::new()
        .route("/ok", post(recv_ok))
        .route("/flaky", post(recv_flaky))
        .route("/timeout", post(recv_timeout))
        .route("/redirect-metadata", post(recv_redirect_meta))
        .with_state(recv_state.clone());
    let recv_handle = tokio::spawn(async move {
        let _ = axum::serve(recv_listener, recv_router).await;
    });

    // Start Nookrel server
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
            Some("init-secret-t143"),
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
            request_id: "req-init-t143".to_owned(),
            init_token: "init-secret-t143".to_owned(),
            team_name: "T143 Team".to_owned(),
            admin_username: "root143".to_owned(),
            admin_email: Some("root@t143.local".to_owned()),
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
        "ses-root-143",
        "nks_root_t143_tok",
        "csrf-root-t143",
        now_ms,
    )
    .await;

    let proj = services
        .projects
        .create_blank_project(
            root_id,
            &root_uid,
            "req-p143",
            CreateProjectInput {
                name: "T143 HTTP Project".to_owned(),
                description: "SECRET_DOC_BODY_DO_NOT_LEAK_T143".to_owned(),
                icon: "webhook".to_owned(),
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
        .expect("proj");
    let puid = proj.project_uid.clone();

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .expect("client");

    // Create Agent with tasks + REST
    let wiz = resp_json(
        client
            .post(format!("{origin}/api/v1/agents/wizard"))
            .header("Cookie", &root_cookie)
            .header("Origin", &origin)
            .header("X-CSRF-Token", &root_csrf)
            .header("Content-Type", "application/json")
            .body(
                json!({
                    "display_name": "WebhookAgent143",
                    "responsibility": "Webhook-triggered worker",
                    "owner_user_uid": root_uid,
                    "locale": "en",
                    "project_grants": [
                        { "project_uid": puid, "role": "editor", "granted_actions": ["tasks"] }
                    ],
                    "rest_enabled": true,
                    "mcp_enabled": true
                })
                .to_string(),
            )
            .send()
            .await
            .expect("wiz"),
    )
    .await;
    let agent_uid = wiz["agent"]["agent_uid"].as_str().expect("auid").to_owned();
    let rest_tok = wiz["issued_tokens_once"]
        .as_array()
        .expect("toks")
        .iter()
        .find(|t| t["channel"] == "rest")
        .expect("rest")["raw_token_once"]
        .as_str()
        .expect("rest raw")
        .to_owned();

    // 1. Target SSRF rejection: metadata IP & unapproved loopback
    let meta_reject = client
        .post(format!("{origin}/api/v1/webhooks"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(
            json!({
                "name": "Metadata Evil",
                "target_url": "http://169.254.169.254/latest/meta-data/",
                "allow_approved_private": true
            })
            .to_string(),
        )
        .send()
        .await
        .expect("meta reject");
    assert_eq!(meta_reject.status().as_u16(), 403);
    assert_eq!(
        resp_json(meta_reject).await["code"],
        "OUTBOUND_TARGET_BLOCKED"
    );

    let loop_reject = client
        .post(format!("{origin}/api/v1/webhooks"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(
            json!({
                "name": "Unapproved Loopback",
                "target_url": format!("http://{recv_addr}/ok"),
                "allow_approved_private": false
            })
            .to_string(),
        )
        .send()
        .await
        .expect("loop reject");
    assert_eq!(loop_reject.status().as_u16(), 403);

    // 2. Approved loopback subscription -> one-time secret -> agent_dispatch.created -> valid HMAC -> Agent claim!
    let sub_ok_resp = client
        .post(format!("{origin}/api/v1/webhooks"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(
            json!({
                "name": "Dispatch Notifier",
                "target_url": format!("http://{recv_addr}/ok"),
                "project_uid": puid,
                "allow_approved_private": true,
                "subscribed_events": ["agent_dispatch.created"],
                "timeout_ms": 3000,
                "max_retries": 2
            })
            .to_string(),
        )
        .send()
        .await
        .expect("sub ok");
    assert_eq!(sub_ok_resp.status().as_u16(), 201);
    let sub_ok = resp_json(sub_ok_resp).await;
    let wh_secret = sub_ok["signing_secret_once"]
        .as_str()
        .expect("wh secret")
        .to_owned();
    assert!(wh_secret.starts_with("whsec_"));

    // Re-read MUST NOT echo plaintext secret!
    let list_txt = client
        .get(format!("{origin}/api/v1/webhooks"))
        .header("Cookie", &root_cookie)
        .send()
        .await
        .expect("list wh")
        .text()
        .await
        .expect("txt");
    assert!(!list_txt.contains(&wh_secret));

    // Dispatch task -> triggers signed outbound webhook with ZERO raw goal text!
    let disp_resp = client
        .post(format!("{origin}/api/v1/projects/{puid}/agent-dispatches"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(
            json!({
                "agent_uid": agent_uid,
                "title": "Webhook Triggered Task",
                "goal": "SECRET_DOC_BODY_DO_NOT_LEAK_T143"
            })
            .to_string(),
        )
        .send()
        .await
        .expect("dispatch");
    assert_eq!(disp_resp.status().as_u16(), 201);
    let task_uid = resp_json(disp_resp).await["task_uid"]
        .as_str()
        .expect("task uid")
        .to_owned();

    let cap = recv_state.captured.lock().await.clone();
    assert_eq!(cap.len(), 1);
    let (hdrs, raw_body) = &cap[0];
    let ev_id = hdrs.get("x-nookrel-event-id").expect("ev id");
    let ts: i64 = hdrs
        .get("x-nookrel-timestamp")
        .expect("ts")
        .parse()
        .expect("i64");
    let sig = hdrs.get("x-nookrel-signature").expect("sig");
    let now_secs = OffsetDateTime::now_utc().unix_timestamp();
    assert!(
        verify_webhook_signature(&wh_secret, ts, ev_id, raw_body.as_bytes(), sig, now_secs).is_ok()
    );
    assert!(!raw_body.contains("SECRET_DOC_BODY_DO_NOT_LEAK_T143"));
    let parsed_body: Value = serde_json::from_str(raw_body).expect("json body");
    assert_eq!(parsed_body["resource_uid"], task_uid);

    // Trigger Agent REST claim using resource_uid from verified webhook!
    let claim_resp = client
        .post(format!(
            "{origin}/api/v1/ext/projects/{puid}/tasks/{task_uid}/claim"
        ))
        .header("Authorization", format!("Bearer {rest_tok}"))
        .header("Content-Type", "application/json")
        .body(json!({ "lease_ttl_secs": 30 }).to_string())
        .send()
        .await
        .expect("claim");
    assert_eq!(claim_resp.status().as_u16(), 200);
    assert_eq!(resp_json(claim_resp).await["execution_state"], "claimed");

    // 3. Redirect-metadata blocked, Timeout dead_letter, Flaky dead_letter -> Manual Resend -> delivered!
    let sub_redir = resp_json(
        client
            .post(format!("{origin}/api/v1/webhooks"))
            .header("Cookie", &root_cookie)
            .header("Origin", &origin)
            .header("X-CSRF-Token", &root_csrf)
            .header("Content-Type", "application/json")
            .body(
                json!({
                    "name": "Redir Meta",
                    "target_url": format!("http://{recv_addr}/redirect-metadata"),
                    "allow_approved_private": true,
                    "max_retries": 1
                })
                .to_string(),
            )
            .send()
            .await
            .expect("sub redir"),
    )
    .await;
    let redir_del = resp_json(
        client
            .post(format!(
                "{origin}/api/v1/webhooks/{}/test-dispatch",
                sub_redir["webhook"]["webhook_uid"].as_str().expect("uid")
            ))
            .header("Cookie", &root_cookie)
            .header("Origin", &origin)
            .header("X-CSRF-Token", &root_csrf)
            .send()
            .await
            .expect("test redir"),
    )
    .await;
    assert_eq!(redir_del["status"], "dead_letter");
    assert!(
        redir_del["last_error"]
            .as_str()
            .expect("err")
            .contains("OUTBOUND_REDIRECT_BLOCKED")
    );

    let sub_to = resp_json(
        client
            .post(format!("{origin}/api/v1/webhooks"))
            .header("Cookie", &root_cookie)
            .header("Origin", &origin)
            .header("X-CSRF-Token", &root_csrf)
            .header("Content-Type", "application/json")
            .body(
                json!({
                    "name": "Timeout Sub",
                    "target_url": format!("http://{recv_addr}/timeout"),
                    "allow_approved_private": true,
                    "timeout_ms": 250,
                    "max_retries": 1
                })
                .to_string(),
            )
            .send()
            .await
            .expect("sub to"),
    )
    .await;
    let to_del = resp_json(
        client
            .post(format!(
                "{origin}/api/v1/webhooks/{}/test-dispatch",
                sub_to["webhook"]["webhook_uid"].as_str().expect("uid")
            ))
            .header("Cookie", &root_cookie)
            .header("Origin", &origin)
            .header("X-CSRF-Token", &root_csrf)
            .send()
            .await
            .expect("test to"),
    )
    .await;
    assert_eq!(to_del["status"], "dead_letter");
    assert!(
        to_del["last_error"]
            .as_str()
            .expect("err")
            .contains("timeout")
    );

    let sub_flaky = resp_json(
        client
            .post(format!("{origin}/api/v1/webhooks"))
            .header("Cookie", &root_cookie)
            .header("Origin", &origin)
            .header("X-CSRF-Token", &root_csrf)
            .header("Content-Type", "application/json")
            .body(
                json!({
                    "name": "Flaky Sub",
                    "target_url": format!("http://{recv_addr}/flaky"),
                    "allow_approved_private": true,
                    "max_retries": 1
                })
                .to_string(),
            )
            .send()
            .await
            .expect("sub flaky"),
    )
    .await;
    let fl_del = resp_json(
        client
            .post(format!(
                "{origin}/api/v1/webhooks/{}/test-dispatch",
                sub_flaky["webhook"]["webhook_uid"].as_str().expect("uid")
            ))
            .header("Cookie", &root_cookie)
            .header("Origin", &origin)
            .header("X-CSRF-Token", &root_csrf)
            .send()
            .await
            .expect("test flaky"),
    )
    .await;
    assert_eq!(fl_del["status"], "dead_letter");
    let fl_duid = fl_del["delivery_uid"].as_str().expect("duid");

    let resend_resp = client
        .post(format!(
            "{origin}/api/v1/webhooks/deliveries/{fl_duid}/resend"
        ))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .send()
        .await
        .expect("resend");
    assert_eq!(resend_resp.status().as_u16(), 200);
    let resent = resp_json(resend_resp).await;
    assert_eq!(resent["status"], "delivered");
    assert_eq!(resent["attempt_count"], 2);

    // 4. Inbound Webhook Source + Invalid Sig (401) + Expired TS (401) + Valid Dedup (201 -> 200) + Zero Business Writes
    let in_src_resp = client
        .post(format!("{origin}/api/v1/projects/{puid}/inbound-webhooks"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(json!({ "name": "External CI", "allowed_event_types": ["*"] }).to_string())
        .send()
        .await
        .expect("create inbound");
    assert_eq!(in_src_resp.status().as_u16(), 201);
    let in_src = resp_json(in_src_resp).await;
    let in_uid = in_src["source"]["source_uid"].as_str().expect("in uid");
    let in_secret = in_src["signing_secret_once"].as_str().expect("in secret");

    let tasks_before: i64 = services
        .pool
        .read(|conn| Ok(conn.query_row("SELECT COUNT(*) FROM tasks", [], |r| r.get(0))?))
        .await
        .expect("tasks before");

    let in_body = json!({ "event_type": "external.deploy", "summary": "v1.0" }).to_string();
    let ts_now = OffsetDateTime::now_utc().unix_timestamp();
    let in_sig =
        compute_webhook_signature(in_secret, ts_now, "ext_evt_http_001", in_body.as_bytes());

    // Invalid sig -> 401
    let bad_sig = client
        .post(format!("{origin}/api/v1/webhooks/inbound/{in_uid}"))
        .header("Content-Type", "application/json")
        .header("X-Nookrel-Event-Id", "ext_evt_http_001")
        .header("X-Nookrel-Timestamp", ts_now.to_string())
        .header("X-Nookrel-Signature", "sha256=deadbeef")
        .body(in_body.clone())
        .send()
        .await
        .expect("bad sig");
    assert_eq!(bad_sig.status().as_u16(), 401);
    assert_eq!(
        resp_json(bad_sig).await["code"],
        "WEBHOOK_SIGNATURE_INVALID"
    );

    // Expired ts -> 401
    let old_ts = ts_now - 600;
    let old_sig =
        compute_webhook_signature(in_secret, old_ts, "ext_evt_http_001", in_body.as_bytes());
    let exp_ts = client
        .post(format!("{origin}/api/v1/webhooks/inbound/{in_uid}"))
        .header("Content-Type", "application/json")
        .header("X-Nookrel-Event-Id", "ext_evt_http_001")
        .header("X-Nookrel-Timestamp", old_ts.to_string())
        .header("X-Nookrel-Signature", old_sig)
        .body(in_body.clone())
        .send()
        .await
        .expect("exp ts");
    assert_eq!(exp_ts.status().as_u16(), 401);
    assert_eq!(resp_json(exp_ts).await["code"], "WEBHOOK_TIMESTAMP_EXPIRED");

    // Valid -> 201 deduplicated=false
    let in_ok1 = client
        .post(format!("{origin}/api/v1/webhooks/inbound/{in_uid}"))
        .header("Content-Type", "application/json")
        .header("X-Nookrel-Event-Id", "ext_evt_http_001")
        .header("X-Nookrel-Timestamp", ts_now.to_string())
        .header("X-Nookrel-Signature", &in_sig)
        .body(in_body.clone())
        .send()
        .await
        .expect("in ok 1");
    assert_eq!(in_ok1.status().as_u16(), 201);
    assert_eq!(resp_json(in_ok1).await["deduplicated"], false);

    // Duplicate replay -> 200 deduplicated=true
    let in_ok2 = client
        .post(format!("{origin}/api/v1/webhooks/inbound/{in_uid}"))
        .header("Content-Type", "application/json")
        .header("X-Nookrel-Event-Id", "ext_evt_http_001")
        .header("X-Nookrel-Timestamp", ts_now.to_string())
        .header("X-Nookrel-Signature", &in_sig)
        .body(in_body)
        .send()
        .await
        .expect("in ok 2");
    assert_eq!(in_ok2.status().as_u16(), 200);
    assert_eq!(resp_json(in_ok2).await["deduplicated"], true);

    // Inbound list shows 1 event, zero raw secret, and zero business writes!
    let in_list_resp = client
        .get(format!("{origin}/api/v1/projects/{puid}/inbound-webhooks"))
        .header("Cookie", &root_cookie)
        .send()
        .await
        .expect("in list");
    assert_eq!(in_list_resp.status().as_u16(), 200);
    let in_list_txt = in_list_resp.text().await.expect("txt");
    assert!(!in_list_txt.contains(in_secret));
    let in_list: Value = serde_json::from_str(&in_list_txt).expect("json");
    assert_eq!(in_list["events"].as_array().expect("events").len(), 1);

    let tasks_after: i64 = services
        .pool
        .read(|conn| Ok(conn.query_row("SELECT COUNT(*) FROM tasks", [], |r| r.get(0))?))
        .await
        .expect("tasks after");
    assert_eq!(tasks_after, tasks_before);

    server_handle.abort();
    recv_handle.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

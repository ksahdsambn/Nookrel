//! T143 Adapter Integration Tests.
//!
//! Covers HMAC-SHA256 signing and constant-time verification, 300s replay window,
//! target and per-hop redirect SSRF protection (cloud metadata IPs and unapproved private IPs),
//! one-time secret reveal with envelope encryption, summary-only payload enforcement,
//! timeout -> failed -> retry backoff -> dead_letter -> manual resend lifecycle,
//! and authorized inbound event deduplication with zero business table mutations.

use nookrel_adapters::ai_models::ephemeral_master_keyring;
use nookrel_adapters::credentials::CredentialService;
use nookrel_adapters::db::DbPool;
use nookrel_adapters::projects::{CreateProjectInput, ProjectService};
use nookrel_adapters::webhooks::{
    CreateInboundSourceInput, CreateWebhookSubscriptionInput, WebhookError, WebhookService,
    build_summary_payload, compute_webhook_signature, validate_webhook_target,
    verify_webhook_signature,
};
use rusqlite::params;
use serde_json::json;
use std::collections::HashMap;
use std::fs;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::Mutex;

fn temp_dir(label: &str) -> PathBuf {
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join(format!("nookrel-t143-adapter-{label}-{suffix}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

async fn seed_human(
    pool: &Arc<DbPool>,
    user_uid: &str,
    username: &str,
    team_role: &str,
    now_ms: i64,
) -> i64 {
    let uid = user_uid.to_owned();
    let uname = username.to_owned();
    let unorm = username.to_ascii_lowercase();
    let role = team_role.to_owned();
    let now = now_ms.to_string();
    pool.write(move |conn| {
        conn.execute(
            "INSERT OR IGNORE INTO root_team (
                id, team_uid, name, initialized_at, init_token_hash, recovery_code_hash, recovery_used
             ) VALUES (1, 'team-t143', 'T143 Team', ?1, 'init-hash', 'rec-hash', 0)",
            params![now],
        )?;
        conn.execute(
            "INSERT INTO users (
                user_uid, username_raw, username_norm, email_raw, email_norm,
                password_hash, locale, account_kind, status, created_at, updated_at
             ) VALUES (?1, ?2, ?3, NULL, NULL, 'hash', 'en', 'human', 'active', ?4, ?4)",
            params![uid, uname, unorm, now],
        )?;
        let id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO team_memberships (user_id, team_id, role, can_create_project, joined_at)
             VALUES (?1, 1, ?2, 1, ?3)",
            params![id, role, now],
        )?;
        Ok(id)
    })
    .await
    .expect("seed human")
}

#[derive(Debug, Clone)]
struct CapturedWebhook {
    path: String,
    headers: HashMap<String, String>,
    body: String,
}

async fn spawn_mock_receiver() -> (
    SocketAddr,
    Arc<Mutex<Vec<CapturedWebhook>>>,
    tokio::task::JoinHandle<()>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind mock");
    let addr = listener.local_addr().expect("mock addr");
    let captured = Arc::new(Mutex::new(Vec::new()));
    let flaky_hits = Arc::new(AtomicUsize::new(0));
    let cap_bg = captured.clone();

    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            let cap = cap_bg.clone();
            let fh = flaky_hits.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 32 * 1024];
                let Ok(n) = sock.read(&mut buf).await else {
                    return;
                };
                if n == 0 {
                    return;
                }
                let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((raw.as_str(), ""));
                let mut lines = head.lines();
                let req_line = lines.next().unwrap_or("");
                let path = req_line.split_whitespace().nth(1).unwrap_or("/").to_owned();
                let mut headers = HashMap::new();
                for line in lines {
                    if let Some((k, v)) = line.split_once(':') {
                        headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
                    }
                }
                cap.lock().await.push(CapturedWebhook {
                    path: path.clone(),
                    headers,
                    body: body.to_owned(),
                });

                let response = match path.as_str() {
                    "/ok" => {
                        "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"
                            .to_owned()
                    }
                    "/redirect-metadata" => {
                        "HTTP/1.1 302 Found\r\nLocation: http://169.254.169.254/latest/meta-data/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            .to_owned()
                    }
                    "/timeout" => {
                        tokio::time::sleep(Duration::from_millis(1200)).await;
                        "HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\nlate"
                            .to_owned()
                    }
                    "/flaky" => {
                        let c = fh.fetch_add(1, Ordering::SeqCst);
                        if c == 0 {
                            "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 4\r\nConnection: close\r\n\r\nfail"
                                .to_owned()
                        } else {
                            "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"
                                .to_owned()
                        }
                    }
                    _ => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        .to_owned(),
                };
                let _ = sock.write_all(response.as_bytes()).await;
                let _ = sock.shutdown().await;
            });
        }
    });
    (addr, captured, handle)
}

#[test]
fn t143_hmac_signature_replay_window_and_summary_payload() {
    let secret = "whsec_0123456789abcdef0123456789abcdef0123456789abcdef";
    let body = br#"{"event_id":"evt_1","event_type":"agent_dispatch.created"}"#;
    let now_secs = 1_765_000_000i64;
    let sig = compute_webhook_signature(secret, now_secs, "evt_1", body);

    assert!(
        verify_webhook_signature(secret, now_secs, "evt_1", body, &sig, now_secs + 120).is_ok()
    );
    assert!(matches!(
        verify_webhook_signature(secret, now_secs - 301, "evt_1", body, &sig, now_secs),
        Err(WebhookError::TimestampExpired)
    ));
    assert!(matches!(
        verify_webhook_signature("whsec_wrong", now_secs, "evt_1", body, &sig, now_secs),
        Err(WebhookError::SignatureInvalid)
    ));
    assert!(matches!(
        verify_webhook_signature(secret, now_secs, "evt_1", b"tampered", &sig, now_secs),
        Err(WebhookError::SignatureInvalid)
    ));

    let payload = build_summary_payload(
        "evt_1",
        "agent_dispatch.created",
        now_secs * 1_000,
        Some("prj_1"),
        "task",
        "tsk_1",
        Some("agt_1"),
        "agent_dispatch.created",
    );
    let txt = payload.to_string();
    assert!(txt.contains("tsk_1"));
    assert!(txt.contains("agt_1"));
}

#[tokio::test]
async fn t143_ssrf_target_validation_delivery_retry_dead_letter_resend_and_inbound_dedup() {
    let dir = temp_dir("webhooks");
    let pool = DbPool::open(&dir.join("nookrel.sqlite"), 1, 32).expect("open pool");
    let creds = CredentialService::new(pool.clone());
    let keyring = Arc::new(ephemeral_master_keyring().expect("keyring"));
    let webhooks = WebhookService::new(pool.clone(), creds, keyring);
    let projects = ProjectService::new(pool.clone());

    let now_ms = 1_765_500_000_000i64;
    let root_id = seed_human(&pool, "usr-root-143", "root143", "root_admin", now_ms).await;
    let proj = projects
        .create_blank_project(
            root_id,
            "usr-root-143",
            "req-p143",
            CreateProjectInput {
                name: "T143 Webhooks Project".to_owned(),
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
        .expect("project");

    // 1. SSRF target validation blocks metadata IPs, ECS metadata, bad schemes, and unapproved private IPs
    assert!(matches!(
        validate_webhook_target("http://169.254.169.254/latest/meta-data/", true, false).await,
        Err(WebhookError::OutboundTargetBlocked(_))
    ));
    assert!(matches!(
        validate_webhook_target("http://169.254.170.2/v2/credentials", true, false).await,
        Err(WebhookError::OutboundTargetBlocked(_))
    ));
    assert!(matches!(
        validate_webhook_target(
            "http://metadata.google.internal/computeMetadata/v1/",
            true,
            false
        )
        .await,
        Err(WebhookError::OutboundTargetBlocked(_))
    ));
    assert!(matches!(
        validate_webhook_target("ftp://hooks.example.com/ev", false, false).await,
        Err(WebhookError::OutboundTargetBlocked(_))
    ));
    assert!(matches!(
        validate_webhook_target("http://127.0.0.1:9999/ok", false, false).await,
        Err(WebhookError::OutboundTargetBlocked(_))
    ));
    assert!(matches!(
        validate_webhook_target("http://10.0.0.15/hook", false, false).await,
        Err(WebhookError::OutboundTargetBlocked(_))
    ));

    let (mock_addr, captured, mock_handle) = spawn_mock_receiver().await;

    // 2. Create subscription to /ok -> one-time secret reveal, zero plaintext on re-read, valid HMAC delivery
    let sub_ok = webhooks
        .create_subscription(
            "usr-root-143",
            CreateWebhookSubscriptionInput {
                name: "Loopback OK".to_owned(),
                target_url: format!("http://{mock_addr}/ok"),
                project_uid: Some(proj.project_uid.clone()),
                allow_approved_private: true,
                subscribed_events: vec!["agent_dispatch.created".to_owned()],
                timeout_ms: Some(2000),
                max_retries: Some(2),
            },
            "req-sub-ok",
            now_ms,
        )
        .await
        .expect("create sub ok");
    assert!(sub_ok.signing_secret_once.starts_with("whsec_"));
    let listed = webhooks
        .list_subscriptions("usr-root-143")
        .await
        .expect("list subs");
    let listed_json = serde_json::to_string(&listed).expect("serialize");
    assert!(!listed_json.contains(&sub_ok.signing_secret_once));
    assert!(listed_json.contains(&sub_ok.webhook.secret_prefix));

    let sent = webhooks
        .dispatch_event_now(
            "agent_dispatch.created",
            Some(&proj.project_uid),
            "task",
            "tsk_demo_143",
            Some("agt_demo_143"),
            "agent_dispatch.created",
            now_ms,
        )
        .await
        .expect("dispatch ok");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].status, "delivered");
    assert_eq!(sent[0].last_http_status, Some(200));

    // Verify captured signature and zero raw business body
    let cap_items = captured.lock().await.clone();
    let ok_cap = cap_items.iter().find(|c| c.path == "/ok").expect("ok cap");
    let ev_id = ok_cap.headers.get("x-nookrel-event-id").expect("ev id");
    let ts: i64 = ok_cap
        .headers
        .get("x-nookrel-timestamp")
        .expect("ts")
        .parse()
        .expect("ts i64");
    let sig = ok_cap.headers.get("x-nookrel-signature").expect("sig");
    assert!(
        verify_webhook_signature(
            &sub_ok.signing_secret_once,
            ts,
            ev_id,
            ok_cap.body.as_bytes(),
            sig,
            now_ms / 1_000,
        )
        .is_ok()
    );
    assert!(!ok_cap.body.contains("SECRET_DOC_BODY_DO_NOT_LEAK_T143"));
    assert!(ok_cap.body.contains("tsk_demo_143"));

    // 3. 302 redirect to metadata IP MUST be blocked with OUTBOUND_REDIRECT_BLOCKED!
    let sub_redir = webhooks
        .create_subscription(
            "usr-root-143",
            CreateWebhookSubscriptionInput {
                name: "Redirect Metadata".to_owned(),
                target_url: format!("http://{mock_addr}/redirect-metadata"),
                project_uid: None,
                allow_approved_private: true,
                subscribed_events: vec!["webhook.test".to_owned()],
                timeout_ms: Some(2000),
                max_retries: Some(1),
            },
            "req-sub-redir",
            now_ms,
        )
        .await
        .expect("sub redir");
    let redir_res = webhooks
        .test_dispatch(
            "usr-root-143",
            &sub_redir.webhook.webhook_uid,
            "req-t-redir",
            now_ms,
        )
        .await
        .expect("test redir");
    assert_eq!(redir_res.status, "dead_letter");
    assert!(redir_res.last_error.contains("OUTBOUND_REDIRECT_BLOCKED"));

    // 4. Timeout -> failed -> retry -> dead_letter!
    let sub_to = webhooks
        .create_subscription(
            "usr-root-143",
            CreateWebhookSubscriptionInput {
                name: "Timeout Target".to_owned(),
                target_url: format!("http://{mock_addr}/timeout"),
                project_uid: None,
                allow_approved_private: true,
                subscribed_events: vec!["webhook.test".to_owned()],
                timeout_ms: Some(200),
                max_retries: Some(2),
            },
            "req-sub-to",
            now_ms,
        )
        .await
        .expect("sub to");
    let to_1 = webhooks
        .test_dispatch(
            "usr-root-143",
            &sub_to.webhook.webhook_uid,
            "req-t-to",
            now_ms,
        )
        .await
        .expect("test to");
    assert_eq!(to_1.status, "failed");
    assert_eq!(to_1.attempt_count, 1);
    assert!(to_1.next_retry_at_ms.is_some());
    assert!(to_1.last_error.contains("timeout"));

    let retry_after = webhooks
        .process_due_retries(to_1.next_retry_at_ms.expect("retry ts") + 1)
        .await
        .expect("process retries");
    assert_eq!(retry_after.len(), 1);
    assert_eq!(retry_after[0].status, "dead_letter");
    assert_eq!(retry_after[0].attempt_count, 2);

    // 5. Flaky (500 -> dead_letter) -> manual_resend -> delivered (same event_id)!
    let sub_flaky = webhooks
        .create_subscription(
            "usr-root-143",
            CreateWebhookSubscriptionInput {
                name: "Flaky Target".to_owned(),
                target_url: format!("http://{mock_addr}/flaky"),
                project_uid: None,
                allow_approved_private: true,
                subscribed_events: vec!["webhook.test".to_owned()],
                timeout_ms: Some(2000),
                max_retries: Some(1),
            },
            "req-sub-flaky",
            now_ms,
        )
        .await
        .expect("sub flaky");
    let fl_1 = webhooks
        .test_dispatch(
            "usr-root-143",
            &sub_flaky.webhook.webhook_uid,
            "req-t-fl",
            now_ms,
        )
        .await
        .expect("test flaky");
    assert_eq!(fl_1.status, "dead_letter");
    assert_eq!(fl_1.last_http_status, Some(500));

    let fl_2 = webhooks
        .manual_resend(
            "usr-root-143",
            &fl_1.delivery_uid,
            "req-resend",
            now_ms + 5_000,
        )
        .await
        .expect("resend flaky");
    assert_eq!(fl_2.status, "delivered");
    assert_eq!(fl_2.event_id, fl_1.event_id);
    assert_eq!(fl_2.attempt_count, 2);

    // 6. Inbound source + invalid sig + expired ts + valid dedup + zero business writes
    let in_src = webhooks
        .create_inbound_source(
            "usr-root-143",
            &proj.project_uid,
            CreateInboundSourceInput {
                name: "CI Trigger".to_owned(),
                allowed_event_types: vec!["ci.build_finished".to_owned()],
            },
            "https://nookrel.test",
            "req-in-src",
            now_ms,
        )
        .await
        .expect("inbound source");
    assert!(in_src.signing_secret_once.starts_with("whsec_"));
    let src_list = webhooks
        .list_inbound_sources("usr-root-143", &proj.project_uid)
        .await
        .expect("list in src");
    assert!(
        !serde_json::to_string(&src_list)
            .expect("json")
            .contains(&in_src.signing_secret_once)
    );

    let in_body =
        json!({ "event_type": "ci.build_finished", "summary": "build green" }).to_string();
    let now_secs = now_ms / 1_000;
    let valid_sig = compute_webhook_signature(
        &in_src.signing_secret_once,
        now_secs,
        "ext_evt_001",
        in_body.as_bytes(),
    );

    // Invalid sig -> SignatureInvalid
    assert!(matches!(
        webhooks
            .receive_inbound_event(
                &in_src.source.source_uid,
                "ext_evt_001",
                now_secs,
                "sha256=0000000000000000000000000000000000000000000000000000000000000000",
                in_body.as_bytes(),
                "req-in-bad-sig",
                now_ms,
            )
            .await,
        Err(WebhookError::SignatureInvalid)
    ));
    // Expired timestamp -> TimestampExpired
    assert!(matches!(
        webhooks
            .receive_inbound_event(
                &in_src.source.source_uid,
                "ext_evt_001",
                now_secs - 600,
                &valid_sig,
                in_body.as_bytes(),
                "req-in-exp-ts",
                now_ms,
            )
            .await,
        Err(WebhookError::TimestampExpired)
    ));

    // Valid inbound event -> registered once!
    let rec1 = webhooks
        .receive_inbound_event(
            &in_src.source.source_uid,
            "ext_evt_001",
            now_secs,
            &valid_sig,
            in_body.as_bytes(),
            "req-in-ok1",
            now_ms,
        )
        .await
        .expect("in ok 1");
    assert!(rec1.accepted);
    assert!(!rec1.deduplicated);

    // Duplicate replay -> deduplicated == true, same inbound_event_uid!
    let rec2 = webhooks
        .receive_inbound_event(
            &in_src.source.source_uid,
            "ext_evt_001",
            now_secs,
            &valid_sig,
            in_body.as_bytes(),
            "req-in-ok2",
            now_ms + 1_000,
        )
        .await
        .expect("in ok 2");
    assert!(rec2.accepted);
    assert!(rec2.deduplicated);
    assert_eq!(
        rec2.inbound_event.inbound_event_uid,
        rec1.inbound_event.inbound_event_uid
    );

    let events = webhooks
        .list_inbound_events("usr-root-143", &proj.project_uid, None, Some(20))
        .await
        .expect("list in events");
    assert_eq!(events.len(), 1);

    // Verify ZERO tasks created directly by inbound webhook receiver!
    let task_cnt: i64 = pool
        .read(|conn| {
            conn.query_row("SELECT COUNT(*) FROM tasks", [], |r| r.get(0))
                .map_err(Into::into)
        })
        .await
        .expect("task count");
    assert_eq!(task_cnt, 0);

    mock_handle.abort();
    let _ = fs::remove_dir_all(&dir);
}

//! T145 End-to-End HTTP Integration Tests.
//!
//! Covers GET /api/v1/automations/templates (6 bilingual templates),
//! POST /api/v1/projects/{puid}/automations/from-template (default disabled),
//! POST /api/v1/projects/{puid}/automations/dispatch-event deduplication,
//! signed inbound webhook triggering enabled webhook_inbound automation rule and
//! transitioning inbound_webhook_events.status to consumed, and table field
//! delete-preview listing BOTH automation_rule and ai_autofill dependencies.

use nookrel_adapters::bootstrap::InitRequest;
use nookrel_adapters::db::DbPool;
use nookrel_adapters::external_ops::RateLimitConfig;
use nookrel_adapters::projects::CreateProjectInput;
use nookrel_adapters::webhooks::compute_webhook_signature;
use nookrel_domain::sha256_b64url;
use nookrel_web::auth_api::AppServices;
use nookrel_web::{WebState, build_router_with_state};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use time::OffsetDateTime;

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
                 ) VALUES (?1, ?2, ?3, ?4, 't145-web-test', '127.0.0.1', 1, ?5, ?5, ?6)",
                (suid, user_id, hash, c, now_ms, now_ms + 3_600_000),
            )?;
            Ok(())
        })
        .await
        .expect("seed session");
    (format!("nookrel_session={raw_token}"), csrf.to_owned())
}

#[tokio::test]
async fn t145_http_templates_dispatch_webhook_inbound_and_field_delete_preview() {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();

    let mut dir: PathBuf = std::env::temp_dir();
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    dir.push(format!("nookrel-t145-web-{suffix}"));
    std::fs::create_dir_all(&dir).expect("create temp dir");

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
            Some("init-secret-t145"),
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
        ..WebState::default().with_test_fault_injection(true)
    });
    let server_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    let init = services
        .bootstrap
        .initialize(InitRequest {
            request_id: "req-init-t145".to_owned(),
            init_token: "init-secret-t145".to_owned(),
            team_name: "T145 Team".to_owned(),
            admin_username: "root145".to_owned(),
            admin_email: Some("root@t145.local".to_owned()),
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
        "ses-root-145",
        "nks_root_t145_tok",
        "csrf-root-t145",
        now_ms,
    )
    .await;

    let proj = services
        .projects
        .create_blank_project(
            root_id,
            &root_uid,
            "req-p145",
            CreateProjectInput {
                name: "T145 HTTP Project".to_owned(),
                description: String::new(),
                icon: "zap".to_owned(),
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

    // 1. List 6 bilingual templates
    let tpls = resp_json(
        client
            .get(format!("{origin}/api/v1/automations/templates"))
            .header("Cookie", &root_cookie)
            .send()
            .await
            .expect("templates"),
    )
    .await;
    assert_eq!(tpls["templates"].as_array().expect("tpls").len(), 6);

    // 2. Instantiate renewal_reminder (default disabled!) -> enable -> dispatch twice -> dedup!
    let r_resp = client
        .post(format!(
            "{origin}/api/v1/projects/{puid}/automations/from-template"
        ))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(json!({ "template_key": "renewal_reminder" }).to_string())
        .send()
        .await
        .expect("from template");
    assert_eq!(r_resp.status().as_u16(), 201);
    let rule = resp_json(r_resp).await;
    let ruid = rule["rule_uid"].as_str().expect("ruid").to_owned();
    assert_eq!(rule["enabled"], false);

    let _ = client
        .post(format!("{origin}/api/v1/automations/{ruid}/toggle"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(json!({ "enabled": true }).to_string())
        .send()
        .await
        .expect("enable");

    let ev1 = resp_json(
        client
            .post(format!(
                "{origin}/api/v1/projects/{puid}/automations/dispatch-event"
            ))
            .header("Cookie", &root_cookie)
            .header("Origin", &origin)
            .header("X-CSRF-Token", &root_csrf)
            .header("Content-Type", "application/json")
            .body(
                json!({
                    "trigger_type": "due_soon",
                    "target_key": "ssl-cert-1:2026-12-31",
                    "cycle_key": "2026-12-31:renewal"
                })
                .to_string(),
            )
            .send()
            .await
            .expect("ev1"),
    )
    .await;
    assert_eq!(ev1["runs"][0]["status"], "pending_approval");

    let ev2 = resp_json(
        client
            .post(format!(
                "{origin}/api/v1/projects/{puid}/automations/dispatch-event"
            ))
            .header("Cookie", &root_cookie)
            .header("Origin", &origin)
            .header("X-CSRF-Token", &root_csrf)
            .header("Content-Type", "application/json")
            .body(
                json!({
                    "trigger_type": "due_soon",
                    "target_key": "ssl-cert-1:2026-12-31",
                    "cycle_key": "2026-12-31:renewal"
                })
                .to_string(),
            )
            .send()
            .await
            .expect("ev2"),
    )
    .await;
    assert_eq!(ev2["runs"][0]["status"], "skipped_duplicate");

    // 3. Inbound webhook -> triggers enabled webhook_inbound rule -> marks event consumed!
    let in_src = resp_json(
        client
            .post(format!("{origin}/api/v1/projects/{puid}/inbound-webhooks"))
            .header("Cookie", &root_cookie)
            .header("Origin", &origin)
            .header("X-CSRF-Token", &root_csrf)
            .header("Content-Type", "application/json")
            .body(json!({ "name": "Deploy Hook", "allowed_event_types": ["*"] }).to_string())
            .send()
            .await
            .expect("in src"),
    )
    .await;
    let in_uid = in_src["source"]["source_uid"].as_str().expect("in uid");
    let in_secret = in_src["signing_secret_once"].as_str().expect("in sec");

    let wh_rule = resp_json(
        client
            .post(format!("{origin}/api/v1/projects/{puid}/automations"))
            .header("Cookie", &root_cookie)
            .header("Origin", &origin)
            .header("X-CSRF-Token", &root_csrf)
            .header("Content-Type", "application/json")
            .body(
                json!({
                    "name": "On Inbound Deploy",
                    "trigger_type": "webhook_inbound",
                    "action_type": "notify",
                    "action_config": { "message": "Deploy received" },
                    "executor_kind": "human",
                    "executor_uid": root_uid,
                    "approval_threshold": "always_preview"
                })
                .to_string(),
            )
            .send()
            .await
            .expect("wh rule"),
    )
    .await;
    let wh_ruid = wh_rule["rule_uid"].as_str().expect("wh ruid");
    let _ = client
        .post(format!("{origin}/api/v1/automations/{wh_ruid}/toggle"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(json!({ "enabled": true }).to_string())
        .send()
        .await
        .expect("en wh rule");

    let in_body = json!({ "event_type": "deploy.done", "summary": "ok" }).to_string();
    let ts_now = OffsetDateTime::now_utc().unix_timestamp();
    let sig = compute_webhook_signature(in_secret, ts_now, "ext_t145_01", in_body.as_bytes());
    let recv_resp = client
        .post(format!("{origin}/api/v1/webhooks/inbound/{in_uid}"))
        .header("Content-Type", "application/json")
        .header("X-Nookrel-Event-Id", "ext_t145_01")
        .header("X-Nookrel-Timestamp", ts_now.to_string())
        .header("X-Nookrel-Signature", sig)
        .body(in_body)
        .send()
        .await
        .expect("recv");
    assert_eq!(recv_resp.status().as_u16(), 201);

    let in_events = resp_json(
        client
            .get(format!("{origin}/api/v1/projects/{puid}/inbound-webhooks"))
            .header("Cookie", &root_cookie)
            .send()
            .await
            .expect("list in"),
    )
    .await;
    assert_eq!(in_events["events"][0]["status"], "consumed");

    // 4. Table Field Delete Preview lists BOTH automation_rule & ai_autofill dependencies!
    let tbl = resp_json(
        client
            .post(format!("{origin}/api/v1/projects/{puid}/tables"))
            .header("Cookie", &root_cookie)
            .header("Origin", &origin)
            .header("X-CSRF-Token", &root_csrf)
            .header("Content-Type", "application/json")
            .body(json!({ "name": "Vendors", "description": "" }).to_string())
            .send()
            .await
            .expect("create table"),
    )
    .await;
    let tuid = tbl["table"]["table_uid"]
        .as_str()
        .or_else(|| tbl["table_uid"].as_str())
        .expect("tuid")
        .to_owned();

    let status_f = resp_json(
        client
            .post(format!(
                "{origin}/api/v1/projects/{puid}/tables/{tuid}/fields"
            ))
            .header("Cookie", &root_cookie)
            .header("Origin", &origin)
            .header("X-CSRF-Token", &root_csrf)
            .header("Content-Type", "application/json")
            .body(json!({ "name": "status_col", "field_type": "text" }).to_string())
            .send()
            .await
            .expect("status f"),
    )
    .await;
    let status_fuid = status_f["field"]["field_uid"]
        .as_str()
        .or_else(|| status_f["field_uid"].as_str())
        .expect("status fuid")
        .to_owned();

    let cat_f = resp_json(
        client
            .post(format!(
                "{origin}/api/v1/projects/{puid}/tables/{tuid}/fields"
            ))
            .header("Cookie", &root_cookie)
            .header("Origin", &origin)
            .header("X-CSRF-Token", &root_csrf)
            .header("Content-Type", "application/json")
            .body(json!({ "name": "cat_col", "field_type": "ai_fill" }).to_string())
            .send()
            .await
            .expect("cat f"),
    )
    .await;
    let cat_fuid = cat_f["field"]["field_uid"]
        .as_str()
        .or_else(|| cat_f["field_uid"].as_str())
        .expect("cat fuid")
        .to_owned();

    let af_cfg = client
        .put(format!(
            "{origin}/api/v1/projects/{puid}/tables/{tuid}/fields/{cat_fuid}/autofill"
        ))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(
            json!({
                "input_field_uids": [status_fuid],
                "model_id": "gpt-4o-mini",
                "prompt_template": "Classify vendor",
                "output_type": "text",
                "trigger_mode": "on_input_change",
                "overwrite_scope": "empty_only",
                "protect_manual_values": true,
                "daily_call_limit": 20,
                "monthly_call_limit": 200,
                "enabled": true
            })
            .to_string(),
        )
        .send()
        .await
        .expect("af cfg");
    assert_eq!(af_cfg.status().as_u16(), 200);

    let dep_rule_resp = client
        .post(format!(
            "{origin}/api/v1/projects/{puid}/automations/from-template"
        ))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(
            json!({
                "template_key": "category_autofill",
                "table_uid": tuid,
                "referenced_field_uids": [status_fuid]
            })
            .to_string(),
        )
        .send()
        .await
        .expect("dep rule");
    assert_eq!(dep_rule_resp.status().as_u16(), 201);

    let preview = resp_json(
        client
            .get(format!(
                "{origin}/api/v1/projects/{puid}/tables/{tuid}/fields/{status_fuid}/delete-preview"
            ))
            .header("Cookie", &root_cookie)
            .send()
            .await
            .expect("delete preview"),
    )
    .await;
    let deps = preview["preview"]["dependencies"]
        .as_array()
        .or_else(|| preview["dependencies"].as_array())
        .expect("dependencies array");
    assert!(
        deps.iter()
            .any(|d| d["consumer_kind"] == "automation_rule" && d["dep_type"] == "automation_rule")
    );
    assert!(
        deps.iter()
            .any(|d| d["consumer_kind"] == "ai_autofill" && d["dep_type"] == "ai_autofill")
    );

    server_handle.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

//! T110: Controlled Outbound Policy, AI Model Management, Encrypted Provider Credentials,
//! Purpose Routing & Per-Hop Redirect SSRF Protection integration tests.

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use nookrel_adapters::bootstrap::InitRequest;
use nookrel_adapters::db::DbPool;
use nookrel_adapters::projects::CreateProjectInput;
use nookrel_web::auth_api::AppServices;
use nookrel_web::{WebState, build_router_with_state};
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tower::ServiceExt;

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
        dir.push(format!("nookrel-t110-{tag}-{suffix}"));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let db_path = dir.join("nookrel.sqlite");
        let pool = DbPool::open(&db_path, 1, 64).expect("open db pool");
        let services = Arc::new(
            AppServices::new(
                pool,
                &dir,
                Some("init-secret-t110"),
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
                request_id: "req-init-110".to_owned(),
                init_token: "init-secret-t110".to_owned(),
                team_name: "T110 Team".to_owned(),
                admin_username: "rootadmin".to_owned(),
                admin_email: Some("root@t110.local".to_owned()),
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
                "req-create-member",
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
}

#[tokio::test]
async fn t110_outbound_policy_models_credentials_routing_and_ssrf_redirect() {
    let h = TestHarness::new("full").await;
    let (root_cookie, root_csrf, root_id, _root_uid) = h.setup_root_and_login().await;
    let (member_cookie, member_csrf, _member_id, member_uid) = h
        .create_member_and_login(root_id, "alice", "AlicePass!123")
        .await;
    let (proj_admin_cookie, proj_admin_csrf, proj_admin_id, proj_admin_uid) = h
        .create_member_and_login(root_id, "bob_pa", "BobPass!123")
        .await;

    // Grant bob_pa create_project so he becomes project_admin of a project
    let bob_uid_db = proj_admin_uid.clone();
    h.services
        .pool
        .write(move |conn| {
            conn.execute(
                "UPDATE team_memberships SET can_create_project = 1
                 WHERE user_id = (SELECT id FROM users WHERE user_uid = ?1)",
                [bob_uid_db],
            )?;
            Ok(())
        })
        .await
        .expect("grant create_project");

    let proj = h
        .services
        .projects
        .create_blank_project(
            proj_admin_id,
            &proj_admin_uid,
            "req-proj-110",
            CreateProjectInput {
                name: "AI Project".to_owned(),
                description: "Testing AI routing".to_owned(),
                icon: "folder".to_owned(),
                color: "#2563eb".to_owned(),
                owner_user_id: Some(proj_admin_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            1_700_000_000_000,
        )
        .await
        .expect("create project as bob_pa");

    // 1. Non-root-admin (regular member & project admin) gets 403 ADMIN_REQUIRED on outbound targets & models
    for (cookie, csrf) in [
        (member_cookie.as_str(), member_csrf.as_str()),
        (proj_admin_cookie.as_str(), proj_admin_csrf.as_str()),
    ] {
        let (st, val, _) = h
            .request_json(
                Method::POST,
                "/api/v1/ai/outbound-targets",
                cookie,
                Some(csrf),
                Some(json!({ "host": "api.openai.com", "port": 443 })),
            )
            .await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        assert_eq!(val["code"], "ADMIN_REQUIRED");

        let (st, val, _) = h
            .request_json(
                Method::POST,
                "/api/v1/ai/models",
                cookie,
                Some(csrf),
                Some(json!({
                    "name": "Blocked",
                    "adapter_kind": "openai_compatible",
                    "base_url": "https://api.openai.com/v1",
                    "model_id": "gpt-4o-mini",
                    "api_key": "sk-unauth-test-key"
                })),
            )
            .await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        assert_eq!(val["code"], "ADMIN_REQUIRED");
    }

    // 2. Outbound target allowlist: cloud metadata 169.254.169.254 unconditionally rejected;
    //    private IP 127.0.0.1 rejected unless allow_private_ip=true.
    let (st, val, _) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/outbound-targets",
            &root_cookie,
            Some(&root_csrf),
            Some(json!({
                "host": "169.254.169.254",
                "port": 80,
                "allow_http": true,
                "allow_private_ip": true
            })),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(val["code"], "OUTBOUND_DENIED");

    let (st, val, _) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/outbound-targets",
            &root_cookie,
            Some(&root_csrf),
            Some(json!({
                "host": "metadata.google.internal",
                "port": 80,
                "allow_http": true,
                "allow_private_ip": true
            })),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(val["code"], "OUTBOUND_DENIED");

    let (st, val, _) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/outbound-targets",
            &root_cookie,
            Some(&root_csrf),
            Some(json!({
                "host": "127.0.0.1",
                "port": 11434,
                "allow_http": true,
                "allow_private_ip": false
            })),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(val["code"], "OUTBOUND_DENIED");

    // Approve api.openai.com:443 and 127.0.0.1:11434 (with explicit allow_private_ip=true)
    let (st, val, _) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/outbound-targets",
            &root_cookie,
            Some(&root_csrf),
            Some(json!({
                "host": "api.openai.com",
                "port": 443,
                "allow_http": false,
                "allow_private_ip": false
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(val["target"]["status"], "approved");

    let (st, val, _) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/outbound-targets",
            &root_cookie,
            Some(&root_csrf),
            Some(json!({
                "host": "127.0.0.1",
                "port": 11434,
                "allow_http": true,
                "allow_private_ip": true
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(val["target"]["allow_private_ip"], true);

    // 3. Create 2 models (chat + vision) and verify encrypted storage & zero secret leakage + rotation
    let raw_secret = "sk-test-secret-110-never-leak";
    let (st, m1_val, m1_raw) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/models",
            &root_cookie,
            Some(&root_csrf),
            Some(json!({
                "name": "Primary Chat",
                "adapter_kind": "openai_compatible",
                "base_url": "https://api.openai.com/v1",
                "model_id": "gpt-4o-mini",
                "api_key": raw_secret,
                "is_default": true,
                "daily_token_limit": 100000,
                "monthly_token_limit": 2000000,
                "allowed_member_mode": "all"
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);
    assert!(!m1_raw.contains(raw_secret));
    let model1_uid = m1_val["model"]["model_uid"].as_str().unwrap().to_owned();
    let fp1 = m1_val["model"]["key_fingerprint"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(m1_val["model"]["key_version"], 1);

    let (st, m2_val, _) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/models",
            &root_cookie,
            Some(&root_csrf),
            Some(json!({
                "name": "Restricted Vision Local",
                "adapter_kind": "openai_compatible",
                "base_url": "http://127.0.0.1:11434/v1",
                "model_id": "llava-local",
                "api_key": "sk-vision-secret-110",
                "allowed_member_mode": "restricted",
                "allowed_member_uids": [proj_admin_uid]
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);
    let model2_uid = m2_val["model"]["model_uid"].as_str().unwrap().to_owned();

    // Non-root-admin cannot update or rotate key
    let (st, val, _) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/ai/models/{model1_uid}/rotate-key"),
            &proj_admin_cookie,
            Some(&proj_admin_csrf),
            Some(json!({ "api_key": "sk-hijack" })),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(val["code"], "ADMIN_REQUIRED");

    // Verify raw_secret NEVER appears in SQLite ai_models, provider_secrets, or audit_logs
    let secret_check = raw_secret.to_owned();
    let leaked_count: i64 = h
        .services
        .pool
        .read(move |conn| {
            let pattern = format!("%{secret_check}%");
            let c1: i64 = conn.query_row(
                "SELECT COUNT(1) FROM ai_models WHERE name LIKE ?1 OR base_url LIKE ?1 OR key_fingerprint LIKE ?1 OR secret_uid LIKE ?1",
                [&pattern],
                |r| r.get(0),
            )?;
            let c2: i64 = conn.query_row(
                "SELECT COUNT(1) FROM provider_secrets WHERE wrapped_dek_hex LIKE ?1 OR ciphertext_hex LIKE ?1 OR fingerprint LIKE ?1 OR provider_name LIKE ?1",
                [&pattern],
                |r| r.get(0),
            )?;
            let c3: i64 = conn.query_row(
                "SELECT COUNT(1) FROM audit_logs WHERE detail LIKE ?1",
                [&pattern],
                |r| r.get(0),
            )?;
            Ok(c1 + c2 + c3)
        })
        .await
        .expect("query sqlite for leaked secret");
    assert_eq!(leaked_count, 0, "raw API key must never appear in SQLite");

    // Rotate key on model 1: key_version increments, fingerprint changes, secret never echoed
    let rotated_secret = "sk-test-secret-110-rotated-v2";
    let (st, rot_val, rot_raw) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/ai/models/{model1_uid}/rotate-key"),
            &root_cookie,
            Some(&root_csrf),
            Some(json!({ "api_key": rotated_secret })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert!(!rot_raw.contains(rotated_secret));
    assert_eq!(rot_val["model"]["key_version"], 2);
    let fp2 = rot_val["model"]["key_fingerprint"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_ne!(fp1, fp2);

    // 4. Member filtering + Purpose routing + Project override
    let (st, list_alice, list_alice_raw) = h
        .request_json(Method::GET, "/api/v1/ai/models", &member_cookie, None, None)
        .await;
    assert_eq!(st, StatusCode::OK);
    assert!(!list_alice_raw.contains(rotated_secret));
    let alice_models = list_alice["models"].as_array().unwrap();
    assert_eq!(alice_models.len(), 1);
    assert_eq!(alice_models[0]["model_uid"], model1_uid);

    let (st, list_bob, _) = h
        .request_json(
            Method::GET,
            "/api/v1/ai/models",
            &proj_admin_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(list_bob["models"].as_array().unwrap().len(), 2);

    // Set global chat -> model1, global vision -> model2
    let (st, _, _) = h
        .request_json(
            Method::PUT,
            "/api/v1/ai/routing",
            &root_cookie,
            Some(&root_csrf),
            Some(json!({
                "scope_type": "global",
                "purpose": "chat",
                "model_uid": model1_uid
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, _) = h
        .request_json(
            Method::PUT,
            "/api/v1/ai/routing",
            &root_cookie,
            Some(&root_csrf),
            Some(json!({
                "scope_type": "global",
                "purpose": "vision",
                "model_uid": model2_uid
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);

    // Project admin bob_pa can set project override for chat -> model2, while alice cannot
    let (st, _, _) = h
        .request_json(
            Method::PUT,
            "/api/v1/ai/routing",
            &member_cookie,
            Some(&member_csrf),
            Some(json!({
                "scope_type": "project",
                "project_uid": proj.project_uid,
                "purpose": "chat",
                "model_uid": model2_uid
            })),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    let (st, _, _) = h
        .request_json(
            Method::PUT,
            "/api/v1/ai/routing",
            &proj_admin_cookie,
            Some(&proj_admin_csrf),
            Some(json!({
                "scope_type": "project",
                "project_uid": proj.project_uid,
                "purpose": "chat",
                "model_uid": model2_uid
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);

    // Resolve for bob_pa with project_uid -> project override (model2)
    let (st, res_bob, _) = h
        .request_json(
            Method::GET,
            &format!(
                "/api/v1/ai/routing/resolve?purpose=chat&project_uid={}",
                proj.project_uid
            ),
            &proj_admin_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(res_bob["resolved"]["model_uid"], model2_uid);
    assert_eq!(res_bob["resolved"]["scope_used"], "project");

    // Resolve for alice on global vision (restricted to bob_pa) -> 403 FORBIDDEN
    let (st, _, _) = h
        .request_json(
            Method::GET,
            "/api/v1/ai/routing/resolve?purpose=vision",
            &member_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let _ = member_uid;

    // 5. Per-hop redirect SSRF test: local loopback server returns 302 -> http://169.254.169.254/latest/meta-data/
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind loopback ssrf server");
    let addr = listener.local_addr().expect("local addr");
    let server_task = tokio::spawn(async move {
        if let Ok((mut socket, _)) = listener.accept().await {
            let mut buf = [0u8; 1024];
            let _ = socket.read(&mut buf).await;
            let resp = concat!(
                "HTTP/1.1 302 Found\r\n",
                "Location: http://169.254.169.254/latest/meta-data/\r\n",
                "Content-Length: 0\r\n",
                "Connection: close\r\n\r\n"
            );
            let _ = socket.write_all(resp.as_bytes()).await;
            let _ = socket.shutdown().await;
        }
    });

    // Approve the ephemeral loopback port so hop 0 is allowed, then hop 1 MUST be blocked!
    let (st, _, _) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/outbound-targets",
            &root_cookie,
            Some(&root_csrf),
            Some(json!({
                "host": "127.0.0.1",
                "port": addr.port(),
                "allow_http": true,
                "allow_private_ip": true
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, ssrf_val, _) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/ai/models/{model2_uid}/validate-outbound"),
            &root_cookie,
            Some(&root_csrf),
            Some(json!({ "url": format!("http://127.0.0.1:{}/redirect-ssrf", addr.port()) })),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(ssrf_val["code"], "OUTBOUND_DENIED");
    assert_eq!(ssrf_val["message_id"], "ai.error.outbound_denied");
    let _ = server_task.await;
}

#[tokio::test]
async fn t110_root_admin_auto_approves_public_https_model_and_holds_highest_permissions() {
    let h = TestHarness::new("root-supreme").await;
    let (root_cookie, root_csrf, root_id, root_uid) = h.setup_root_and_login().await;
    let (_bob_cookie, _bob_csrf, bob_id, bob_uid) = h
        .create_member_and_login(root_id, "bob_owner", "BobPass!123")
        .await;

    // 1. Root admin creates a public HTTPS model WITHOUT pre-approving the outbound target first.
    let (st, created_val, _) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/models",
            &root_cookie,
            Some(&root_csrf),
            Some(json!({
                "name": "Public HTTPS Endpoint",
                "adapter_kind": "openai_compatible",
                "base_url": "https://api.openai-proxy.example/v1",
                "model_id": "group/text-mod",
                "api_key": "sk-public-https-auto-approve"
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(created_val["model"]["model_id"], "group/text-mod");

    // Outbound target is automatically recorded and approved in ai_outbound_targets.
    let (st, tgts_val, _) = h
        .request_json(
            Method::GET,
            "/api/v1/ai/outbound-targets",
            &root_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert!(tgts_val["targets"].as_array().unwrap().iter().any(|t| {
        t["host"] == "api.openai-proxy.example" && t["port"] == 443 && t["status"] == "approved"
    }));

    // 2. Unapproved HTTP/private model without auto_approve_outbound fails with ai.error.outbound_denied (NOT auth.error.forbidden).
    let (st, denied_val, _) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/models",
            &root_cookie,
            Some(&root_csrf),
            Some(json!({
                "name": "Local Unapproved",
                "adapter_kind": "openai_compatible",
                "base_url": "http://127.0.0.1:19999/v1",
                "model_id": "local-model",
                "api_key": "sk-local-test"
            })),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(denied_val["code"], "OUTBOUND_DENIED");
    assert_eq!(denied_val["message_id"], "ai.error.outbound_denied");

    // 3. Cloud metadata endpoint is STILL unconditionally blocked even with auto_approve_outbound=true.
    let (st, meta_val, _) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/models",
            &root_cookie,
            Some(&root_csrf),
            Some(json!({
                "name": "Cloud Metadata Blocked",
                "adapter_kind": "openai_compatible",
                "base_url": "http://169.254.169.254/latest/meta-data",
                "model_id": "meta-model",
                "api_key": "sk-meta-test",
                "auto_approve_outbound": true
            })),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(meta_val["code"], "OUTBOUND_DENIED");
    assert_eq!(meta_val["message_id"], "ai.error.outbound_denied");

    // 4. Root admin has highest permissions on another member's private project (even when not in project_memberships or downgraded to viewer).
    let bob_uid_db = bob_uid.clone();
    h.services
        .pool
        .write(move |conn| {
            conn.execute(
                "UPDATE team_memberships SET can_create_project = 1
                 WHERE user_id = (SELECT id FROM users WHERE user_uid = ?1)",
                [bob_uid_db],
            )?;
            Ok(())
        })
        .await
        .expect("grant bob create_project");

    let bob_proj = h
        .services
        .projects
        .create_blank_project(
            bob_id,
            &bob_uid,
            "req-bob-proj",
            CreateProjectInput {
                name: "Bob Private Project".to_owned(),
                description: "Not shared with root_admin".to_owned(),
                icon: "folder".to_owned(),
                color: "#2563eb".to_owned(),
                owner_user_id: Some(bob_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            1_700_000_000_000,
        )
        .await
        .expect("create bob project");

    // Explicitly add root_admin as a viewer to ensure root_admin is NEVER downgraded.
    h.services
        .projects
        .upsert_project_member(
            bob_id,
            &bob_uid,
            "req-add-root-viewer",
            &bob_proj.project_uid,
            &root_uid,
            "human",
            "viewer",
            "",
            1_700_000_000_001,
        )
        .await
        .expect("insert viewer row for root_admin");

    // Root admin still sees my_role == project_admin.
    let (st, proj_list, _) = h
        .request_json(Method::GET, "/api/v1/projects", &root_cookie, None, None)
        .await;
    assert_eq!(st, StatusCode::OK);
    let listed = proj_list["projects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["project_uid"] == bob_proj.project_uid)
        .expect("bob project visible to root_admin");
    assert_eq!(listed["my_role"], "project_admin");

    // Root admin can create tasks, comment, create folders, read files, view progress & activity.
    let (st, task_val, _) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{}/tasks", bob_proj.project_uid),
            &root_cookie,
            Some(&root_csrf),
            Some(json!({ "title": "Root Admin Task" })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);
    let task_uid = task_val["task_uid"].as_str().unwrap().to_owned();

    let (st, _, _) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{}/comments", bob_proj.project_uid),
            &root_cookie,
            Some(&root_csrf),
            Some(json!({
                "resource_type": "task",
                "resource_uid": task_uid,
                "body": "Root admin comment"
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, _, _) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{}/folders", bob_proj.project_uid),
            &root_cookie,
            Some(&root_csrf),
            Some(json!({ "name": "RootFolder" })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, _, _) = h
        .request_json(
            Method::GET,
            &format!("/api/v1/projects/{}/files", bob_proj.project_uid),
            &root_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, _) = h
        .request_json(
            Method::GET,
            &format!("/api/v1/projects/{}/activity", bob_proj.project_uid),
            &root_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, _) = h
        .request_json(
            Method::GET,
            &format!("/api/v1/projects/{}/progress", bob_proj.project_uid),
            &root_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, _) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{}/progress/meta", bob_proj.project_uid),
            &root_cookie,
            Some(&root_csrf),
            Some(json!({ "health_status": "normal" })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
}

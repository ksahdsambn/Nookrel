//! T114: Private AI Sessions, Pre-Call Disclosure, Controlled Outbound Filtering,
//! Revocation Guard & Personal Workbench Feed integration tests.

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{Method, Request, StatusCode, header};
use axum::response::Response;
use axum::routing::post;
use nookrel_adapters::bootstrap::InitRequest;
use nookrel_adapters::db::DbPool;
use nookrel_adapters::projects::CreateProjectInput;
use nookrel_web::auth_api::AppServices;
use nookrel_web::{WebState, build_router_with_state};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;
use tower::ServiceExt;

#[derive(Clone, Copy, PartialEq, Eq)]
enum MockReceiverMode {
    Healthy,
    Unavailable,
}

struct MockReceiverState {
    mode: Mutex<MockReceiverMode>,
    hits: AtomicUsize,
    recorded_bodies: Mutex<Vec<Value>>,
}

impl MockReceiverState {
    fn new(mode: MockReceiverMode) -> Arc<Self> {
        Arc::new(Self {
            mode: Mutex::new(mode),
            hits: AtomicUsize::new(0),
            recorded_bodies: Mutex::new(Vec::new()),
        })
    }

    fn set_mode(&self, mode: MockReceiverMode) {
        *self.mode.lock().expect("lock mock receiver mode") = mode;
    }

    fn last_body_string(&self) -> String {
        self.recorded_bodies
            .lock()
            .expect("lock recorded bodies")
            .last()
            .map(Value::to_string)
            .unwrap_or_default()
    }

    fn hits(&self) -> usize {
        self.hits.load(Ordering::SeqCst)
    }
}

async fn mock_chat_completions(
    State(st): State<Arc<MockReceiverState>>,
    body: axum::body::Bytes,
) -> Response {
    st.hits.fetch_add(1, Ordering::SeqCst);
    if let Ok(parsed) = serde_json::from_slice::<Value>(&body) {
        st.recorded_bodies
            .lock()
            .expect("lock recorded bodies")
            .push(parsed);
    }
    let mode = *st.mode.lock().expect("lock mock receiver mode");
    match mode {
        MockReceiverMode::Healthy => {
            let sse = concat!(
                "data: {\"choices\":[{\"delta\":{\"content\":\"Summary: \"}}]}\n\n",
                "data: {\"choices\":[{\"delta\":{\"content\":\"Authorized doc1 reviewed.\"},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":18,\"completion_tokens\":9,\"total_tokens\":27}}\n\n",
                "data: [DONE]\n\n"
            );
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "text/event-stream")
                .body(Body::from(sse))
                .expect("build healthy sse response")
        }
        MockReceiverMode::Unavailable => Response::builder()
            .status(StatusCode::SERVICE_UNAVAILABLE)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({ "error": { "message": "upstream model temporarily unavailable" } })
                    .to_string(),
            ))
            .expect("build unavailable response"),
    }
}

async fn spawn_mock_receiver() -> (u16, Arc<MockReceiverState>) {
    let st = MockReceiverState::new(MockReceiverMode::Healthy);
    let app = Router::new()
        .route("/v1/chat/completions", post(mock_chat_completions))
        .with_state(st.clone());
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind loopback mock receiver");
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
        dir.push(format!("nookrel-t114-{tag}-{suffix}"));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let db_path = dir.join("nookrel.sqlite");
        let pool = DbPool::open(&db_path, 1, 64).expect("open db pool");
        let services = Arc::new(
            AppServices::new(
                pool,
                &dir,
                Some("init-secret-t114"),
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
                request_id: "req-init-114".to_owned(),
                init_token: "init-secret-t114".to_owned(),
                team_name: "T114 Team".to_owned(),
                admin_username: "rootadmin".to_owned(),
                admin_email: Some("root@t114.local".to_owned()),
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
                "req-create-member-114",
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

    async fn add_project_member(&self, project_id: i64, user_uid: &str, role: &str) {
        let uid = user_uid.to_owned();
        let r = role.to_owned();
        self.services
            .pool
            .write(move |conn| {
                conn.execute(
                    "INSERT OR REPLACE INTO project_memberships (project_id, subject_uid, subject_kind, role)
                     VALUES (?1, ?2, 'human', ?3)",
                    (project_id, uid, r),
                )?;
                Ok(())
            })
            .await
            .expect("add project member");
    }

    async fn seed_doc(
        &self,
        project_id: i64,
        doc_uid: &str,
        title: &str,
        plain_text: &str,
        version: i64,
        creator_uid: &str,
    ) {
        let d_uid = doc_uid.to_owned();
        let t = title.to_owned();
        let body = plain_text.to_owned();
        let actor = creator_uid.to_owned();
        self.services
            .pool
            .write(move |conn| {
                conn.execute(
                    "INSERT INTO doc_documents (
                        doc_uid, project_id, title, current_version, plain_text,
                        block_order_json, created_by_uid, updated_by_uid, created_at_ms, updated_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, '[]', ?6, ?6, 1700000000000, 1700000000000)",
                    (d_uid, project_id, t, version, body, actor),
                )?;
                Ok(())
            })
            .await
            .expect("seed doc_documents");
    }

    async fn seed_task(
        &self,
        project_id: i64,
        task_uid: &str,
        title: &str,
        description: &str,
        creator_uid: &str,
    ) {
        let t_uid = task_uid.to_owned();
        let t = title.to_owned();
        let d = description.to_owned();
        let actor = creator_uid.to_owned();
        self.services
            .pool
            .write(move |conn| {
                conn.execute(
                    "INSERT INTO tasks (
                        task_uid, project_id, title, description, status, priority,
                        created_by_uid, updated_by_uid, created_at_ms, updated_at_ms, version
                     ) VALUES (?1, ?2, ?3, ?4, 'in_progress', 'high', ?5, ?5, 1700000000000, 1700000000000, 2)",
                    (t_uid, project_id, t, d, actor),
                )?;
                Ok(())
            })
            .await
            .expect("seed task");
    }
}

#[tokio::test]
async fn t114_private_sessions_disclosure_outbound_filtering_privacy_and_revocation() {
    let h = TestHarness::new("full").await;
    let (mock_port, mock_state) = spawn_mock_receiver().await;

    let (root_cookie, root_csrf, root_id, _root_uid) = h.setup_root_and_login().await;
    let (alice_cookie, alice_csrf, _alice_id, alice_uid) = h
        .create_member_and_login(root_id, "alice", "AlicePass!123")
        .await;
    let (bob_cookie, bob_csrf, bob_id, bob_uid) = h
        .create_member_and_login(root_id, "bob", "BobPass!123")
        .await;

    // 1. Configure loopback outbound target & AI model pointing to EC-13 mock receiver.
    let (st, _, raw) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/outbound-targets",
            &root_cookie,
            Some(&root_csrf),
            Some(json!({
                "host": "127.0.0.1",
                "port": mock_port,
                "allow_http": true,
                "allow_private_ip": true
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "create outbound target: {raw}");

    let (st, model_val, raw) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/models",
            &root_cookie,
            Some(&root_csrf),
            Some(json!({
                "name": "T114 Mock Chat Model",
                "adapter_kind": "openai_compatible",
                "base_url": format!("http://127.0.0.1:{mock_port}/v1"),
                "model_id": "mock-gpt-t114",
                "api_key": "sk-t114-secret-never-leak",
                "is_default": true
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "create model: {raw}");
    let model_uid = model_val["model"]["model_uid"]
        .as_str()
        .expect("model_uid")
        .to_owned();

    // Grant bob can_create_project and create a project where Bob is project_admin and Alice is editor.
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
        .expect("grant create_project");

    let proj = h
        .services
        .projects
        .create_blank_project(
            bob_id,
            &bob_uid,
            "req-proj-114",
            CreateProjectInput {
                name: "T114 Project".to_owned(),
                description: "Privacy & disclosure test project".to_owned(),
                icon: "shield".to_owned(),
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
        .expect("create project");
    h.add_project_member(proj.id, &alice_uid, "editor").await;

    // Seed doc1 (authorized), doc2 (to be removed before send), and task1 (with excluded description).
    h.seed_doc(
        proj.id,
        "doc-t114-one",
        "Release Architecture",
        "AUTHORIZED_DOC1_CONTENT: Nookrel private AI workbench design.",
        3,
        &alice_uid,
    )
    .await;
    h.seed_doc(
        proj.id,
        "doc-t114-two",
        "Removed Draft Doc",
        "REMOVED_DOC2_SECRET_BODY: This must NEVER reach the model!",
        5,
        &alice_uid,
    )
    .await;
    h.seed_task(
        proj.id,
        "tsk-t114-one",
        "AUTHORIZED_TASK1_TITLE: Ship T114",
        "EXCLUDED_TASK_DESCRIPTION_TOP_SECRET: Do not send description field!",
        &alice_uid,
    )
    .await;

    // Configure project AI policy: exclude `description` field and strip sensitive fields.
    let (st, _, raw) = h
        .request_json(
            Method::PUT,
            &format!("/api/v1/projects/{}/ai-config", proj.project_uid),
            &bob_cookie,
            Some(&bob_csrf),
            Some(json!({
                "background": "T114 security-first project",
                "role_prompt": "Be concise",
                "allowed_content_policy": {
                    "excluded_fields": ["description"],
                    "allow_sensitive_fields": false
                },
                "outbound_data_policy": {
                    "allow_external_model": true,
                    "allowed_target_hosts": ["127.0.0.1"],
                    "strip_sensitive_fields": true
                }
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "put project ai-config: {raw}");

    // 2. Alice creates private AI session with doc1, doc2, and task1 (with sensitive salary in selection).
    let (st, created_val, raw) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/sessions",
            &alice_cookie,
            Some(&alice_csrf),
            Some(json!({
                "project_uid": proj.project_uid,
                "title": "Alice Private Review",
                "model_uid": model_uid,
                "purpose": "chat",
                "references": [
                    {
                        "project_uid": proj.project_uid,
                        "resource_type": "doc",
                        "resource_uid": "doc-t114-one"
                    },
                    {
                        "project_uid": proj.project_uid,
                        "resource_type": "doc",
                        "resource_uid": "doc-t114-two"
                    },
                    {
                        "project_uid": proj.project_uid,
                        "resource_type": "task",
                        "resource_uid": "tsk-t114-one",
                        "selection_json": {
                            "fields": {
                                "salary": "SENSITIVE_SALARY_999999"
                            }
                        }
                    }
                ]
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "create session: {raw}");
    let session_uid = created_val["session"]["session_uid"]
        .as_str()
        .expect("session_uid")
        .to_owned();
    assert_eq!(created_val["session"]["visibility"], "private");
    let refs = created_val["session"]["references"]
        .as_array()
        .expect("references array");
    assert_eq!(refs.len(), 3);
    let ref1_uid = refs[0]["ref_uid"].as_str().expect("ref1").to_owned();
    let ref2_uid = refs[1]["ref_uid"].as_str().expect("ref2").to_owned();

    // Alice removes doc2 via PATCH (remove_ref_uids).
    let (st, patched_val, raw) = h
        .request_json(
            Method::PATCH,
            &format!("/api/v1/ai/sessions/{session_uid}"),
            &alice_cookie,
            Some(&alice_csrf),
            Some(json!({
                "remove_ref_uids": [ref2_uid]
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "patch remove_ref_uids: {raw}");
    let patched_refs = patched_val["session"]["references"]
        .as_array()
        .expect("patched refs");
    let doc2_ref = patched_refs
        .iter()
        .find(|r| r["ref_uid"] == ref2_uid)
        .expect("doc2 ref row");
    assert_eq!(doc2_ref["included"], false);

    // 3. Call POST /disclosure -> verify recipient_host, purpose, project_uid, model_uid, scope_summary,
    //    and ONLY doc1 + task1 (with source_version), NOT doc2.
    let (st, disc_val, raw) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/ai/sessions/{session_uid}/disclosure"),
            &alice_cookie,
            Some(&alice_csrf),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "disclosure: {raw}");
    let disc = &disc_val["disclosure"];
    assert_eq!(disc["recipient_host"], "127.0.0.1");
    assert_eq!(disc["purpose"], "chat");
    assert_eq!(disc["project_uid"], proj.project_uid);
    assert_eq!(disc["model_uid"], model_uid);
    assert_eq!(disc["stripped_fields_policy_active"], true);
    assert!(
        disc["scope_summary"]
            .as_str()
            .is_some_and(|s| s.contains(&proj.project_uid))
    );
    let included_refs = disc["included_references"]
        .as_array()
        .expect("included_references");
    assert_eq!(included_refs.len(), 2);
    assert!(
        included_refs
            .iter()
            .any(|r| r["resource_uid"] == "doc-t114-one" && r["source_version"] == "3")
    );
    assert!(
        !included_refs
            .iter()
            .any(|r| r["resource_uid"] == "doc-t114-two"),
        "removed doc2 MUST NOT appear in disclosure"
    );

    // 4. Call POST /messages -> inspect recorded HTTP body at mock receiver.
    let (st, msg_val, raw) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/ai/sessions/{session_uid}/messages"),
            &alice_cookie,
            Some(&alice_csrf),
            Some(json!({
                "prompt": "Summarize the attached release architecture and task.",
                "output_locale": "en"
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "send message: {raw}");
    assert_eq!(msg_val["run"]["status"], "completed");
    assert_eq!(msg_val["assistant_message"]["status"], "completed");
    assert!(mock_state.hits() >= 1);

    let outbound_body = mock_state.last_body_string();
    assert!(
        outbound_body.contains("AUTHORIZED_DOC1_CONTENT"),
        "doc1 authorized content must be sent to model: {outbound_body}"
    );
    assert!(
        outbound_body.contains("AUTHORIZED_TASK1_TITLE"),
        "task1 authorized title must be sent to model: {outbound_body}"
    );
    assert!(
        !outbound_body.contains("REMOVED_DOC2_SECRET_BODY"),
        "removed doc2 content MUST BE ABSENT from outbound payload!"
    );
    assert!(
        !outbound_body.contains("EXCLUDED_TASK_DESCRIPTION_TOP_SECRET"),
        "excluded field `description` MUST BE ABSENT from outbound payload!"
    );
    assert!(
        !outbound_body.contains("SENSITIVE_SALARY_999999"),
        "sensitive field `salary` MUST BE ABSENT from outbound payload!"
    );

    // 5. Privacy check: Bob (same-project admin) AND root_admin call GET /api/v1/ai/sessions/{uid}
    //    -> MUST get 403 or 404 (private session invisible to others!).
    let (bob_st, _, _) = h
        .request_json(
            Method::GET,
            &format!("/api/v1/ai/sessions/{session_uid}"),
            &bob_cookie,
            None,
            None,
        )
        .await;
    assert!(
        bob_st == StatusCode::FORBIDDEN || bob_st == StatusCode::NOT_FOUND,
        "Bob must NOT see Alice's private session, got {bob_st}"
    );

    let (root_st, _, _) = h
        .request_json(
            Method::GET,
            &format!("/api/v1/ai/sessions/{session_uid}"),
            &root_cookie,
            None,
            None,
        )
        .await;
    assert!(
        root_st == StatusCode::FORBIDDEN || root_st == StatusCode::NOT_FOUND,
        "EVEN root_admin must NOT see Alice's private session, got {root_st}"
    );

    // Bob's workbench list must NOT include Alice's session.
    let (st, bob_list, _) = h
        .request_json(Method::GET, "/api/v1/ai/sessions", &bob_cookie, None, None)
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        bob_list["sessions"].as_array().expect("bob sessions").len(),
        0
    );

    // 6. Personal workbench list returns Alice's session, supports `continue`, and preserves draft when model is unavailable.
    let (st, alice_list, _) = h
        .request_json(
            Method::GET,
            &format!("/api/v1/ai/sessions?project_uid={}", proj.project_uid),
            &alice_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let alice_sessions = alice_list["sessions"].as_array().expect("alice sessions");
    assert_eq!(alice_sessions.len(), 1);
    assert_eq!(alice_sessions[0]["session_uid"], session_uid);

    // Continue session works cleanly.
    let (st, cont_val, raw) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/ai/sessions/{session_uid}/continue"),
            &alice_cookie,
            Some(&alice_csrf),
            Some(json!({ "output_locale": "en" })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "continue session: {raw}");
    assert_eq!(cont_val["run"]["status"], "completed");

    // Draft persistence when model is unavailable (503).
    mock_state.set_mode(MockReceiverMode::Unavailable);
    let unsent_draft = "Important unsent prompt that must survive model outage";
    let (st, fail_val, raw) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/ai/sessions/{session_uid}/messages"),
            &alice_cookie,
            Some(&alice_csrf),
            Some(json!({ "prompt": unsent_draft })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "unavailable message response: {raw}");
    assert_eq!(fail_val["run"]["status"], "failed");
    assert_eq!(fail_val["run"]["error_code"], "UPSTREAM_UNAVAILABLE");

    let (st, detail_after_fail, _) = h
        .request_json(
            Method::GET,
            &format!("/api/v1/ai/sessions/{session_uid}"),
            &alice_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        detail_after_fail["session"]["draft_text"], unsent_draft,
        "draft_text MUST be preserved when model is unavailable"
    );

    // Before revocation, Alice CAN fetch live source of ref1.
    let (st, src_val, raw) = h
        .request_json(
            Method::GET,
            &format!("/api/v1/ai/sessions/{session_uid}/references/{ref1_uid}/source"),
            &alice_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "source before revocation: {raw}");
    assert!(
        src_val["source"]["content"]["plain_text"]
            .as_str()
            .is_some_and(|s| s.contains("AUTHORIZED_DOC1_CONTENT"))
    );

    // 7. Revocation check: Remove Alice from the project, then Alice calls
    //    GET /api/v1/ai/sessions/{uid}/references/{ref1}/source -> MUST get 403 FORBIDDEN!
    let (st, _, raw) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{}/members/remove", proj.project_uid),
            &bob_cookie,
            Some(&bob_csrf),
            Some(json!({ "subject_uid": alice_uid })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "remove Alice from project: {raw}");

    let (revoked_st, _, revoked_raw) = h
        .request_json(
            Method::GET,
            &format!("/api/v1/ai/sessions/{session_uid}/references/{ref1_uid}/source"),
            &alice_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(
        revoked_st,
        StatusCode::FORBIDDEN,
        "revoked member MUST get 403 FORBIDDEN on reference source: {revoked_raw}"
    );
    assert!(
        !revoked_raw.contains("AUTHORIZED_DOC1_CONTENT"),
        "revoked source body MUST NOT leak in 403 response"
    );
}

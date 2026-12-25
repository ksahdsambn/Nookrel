//! T115: Authorized External Embeddings, SQLite Packed f32 Vector Storage,
//! Model/Dimension Isolation, Bounded-Memory Batched Hybrid Search & Immediate Revocation.

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use nookrel_adapters::bootstrap::InitRequest;
use nookrel_adapters::db::DbPool;
use nookrel_adapters::documents::DocBlockInput;
use nookrel_adapters::projects::CreateProjectInput;
use nookrel_web::auth_api::AppServices;
use nookrel_web::{WebState, build_router_with_state};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tower::ServiceExt;

struct MockEmbeddingServer {
    addr: SocketAddr,
    request_count: Arc<AtomicUsize>,
    received_bodies: Arc<Mutex<Vec<String>>>,
}

fn deterministic_embedding(model: &str, text: &str) -> Vec<f32> {
    let is_8d = model.contains("8d");
    let is_reimbursement = text.contains("报销")
        || text.contains("费用申请")
        || text.to_ascii_lowercase().contains("reimburse")
        || text.to_ascii_lowercase().contains("expense");
    let is_travel = text.contains("差旅") || text.to_ascii_lowercase().contains("travel");

    if is_8d {
        if is_reimbursement {
            if text.contains("费用申请") {
                vec![0.89, 0.31, 0.11, 0.01, 0.19, 0.11, 0.05, 0.04]
            } else {
                vec![0.90, 0.30, 0.10, 0.00, 0.20, 0.10, 0.05, 0.05]
            }
        } else if is_travel {
            vec![0.05, 0.10, 0.85, 0.30, 0.05, 0.15, 0.10, 0.05]
        } else {
            vec![0.05, 0.05, 0.10, 0.10, 0.85, 0.30, 0.10, 0.05]
        }
    } else if is_reimbursement {
        if text.contains("费用申请") {
            vec![0.94, 0.28, 0.11, 0.04]
        } else {
            vec![0.95, 0.25, 0.10, 0.05]
        }
    } else if is_travel {
        vec![0.05, 0.92, 0.25, 0.10]
    } else {
        vec![0.05, 0.10, 0.92, 0.25]
    }
}

async fn start_mock_embedding_server() -> MockEmbeddingServer {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock embedding server");
    let addr = listener.local_addr().expect("mock local addr");
    let request_count = Arc::new(AtomicUsize::new(0));
    let received_bodies = Arc::new(Mutex::new(Vec::<String>::new()));

    let count_clone = request_count.clone();
    let bodies_clone = received_bodies.clone();

    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let count = count_clone.clone();
            let bodies = bodies_clone.clone();
            tokio::spawn(async move {
                let mut buf = Vec::with_capacity(8192);
                let mut tmp = [0u8; 4096];
                let mut header_end = None;
                let mut content_len = 0usize;

                while let Ok(n) = stream.read(&mut tmp).await {
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if header_end.is_none()
                        && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                    {
                        header_end = Some(pos + 4);
                        let hdr_str = String::from_utf8_lossy(&buf[..pos]);
                        for line in hdr_str.lines() {
                            if let Some((k, v)) = line.split_once(':')
                                && k.trim().eq_ignore_ascii_case("content-length")
                            {
                                content_len = v.trim().parse::<usize>().unwrap_or(0);
                            }
                        }
                    }
                    if let Some(hend) = header_end
                        && buf.len() >= hend + content_len
                    {
                        break;
                    }
                }

                count.fetch_add(1, Ordering::SeqCst);
                let body_bytes = match header_end {
                    Some(hend) if buf.len() >= hend => {
                        &buf[hend..buf.len().min(hend + content_len)]
                    }
                    _ => &[][..],
                };
                let body_str = String::from_utf8_lossy(body_bytes).into_owned();
                if let Ok(mut guard) = bodies.lock() {
                    guard.push(body_str.clone());
                }

                let parsed: Value = serde_json::from_str(&body_str).unwrap_or_else(|_| json!({}));
                let model = parsed
                    .get("model")
                    .and_then(Value::as_str)
                    .unwrap_or("emb-4d");
                let inputs: Vec<String> = match parsed.get("input") {
                    Some(Value::Array(arr)) => arr
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect(),
                    Some(Value::String(s)) => vec![s.clone()],
                    _ => Vec::new(),
                };

                let data: Vec<Value> = inputs
                    .iter()
                    .enumerate()
                    .map(|(i, text)| {
                        json!({
                            "object": "embedding",
                            "index": i,
                            "embedding": deterministic_embedding(model, text)
                        })
                    })
                    .collect();

                let resp_json = json!({
                    "object": "list",
                    "data": data,
                    "model": model
                })
                .to_string();

                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    resp_json.len(),
                    resp_json
                );
                let _ = stream.write_all(resp.as_bytes()).await;
            });
        }
    });

    MockEmbeddingServer {
        addr,
        request_count,
        received_bodies,
    }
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
        dir.push(format!("nookrel-t115-{tag}-{suffix}"));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let db_path = dir.join("nookrel.sqlite");
        let pool = DbPool::open(&db_path, 1, 64).expect("open db pool");
        let services = Arc::new(
            AppServices::new(
                pool,
                &dir,
                Some("init-secret-t115"),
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
                request_id: "req-init-115".to_owned(),
                init_token: "init-secret-t115".to_owned(),
                team_name: "T115 Team".to_owned(),
                admin_username: "rootadmin".to_owned(),
                admin_email: Some("root@t115.local".to_owned()),
                admin_password: "RootPassword!123".to_owned(),
                visitor_locale: Some("zh-CN".to_owned()),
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
                "req-create-member-115",
                username,
                None,
                password,
                "member",
                Some("zh-CN"),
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
    ) -> (StatusCode, Value) {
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
            .expect("request response");
        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), 2 * 1024 * 1024)
            .await
            .expect("read body");
        let val = serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({}));
        (status, val)
    }
}

#[tokio::test]
async fn t115_embeddings_hybrid_search_dimension_isolation_and_revocation() {
    let mock = start_mock_embedding_server().await;
    let h = TestHarness::new("full").await;

    let (root_cookie, root_csrf, root_id, root_uid) = h.setup_root_and_login().await;
    let (alice_cookie, alice_csrf, _alice_id, alice_uid) = h
        .create_member_and_login(root_id, "alice", "AlicePass!123")
        .await;

    // Create project P1 and add Alice as editor.
    let project = h
        .services
        .projects
        .create_blank_project(
            root_id,
            &root_uid,
            "req-proj-115",
            CreateProjectInput {
                name: "Finance Handbook".to_owned(),
                description: "Reimbursement and travel policies".to_owned(),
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
        .expect("create project");

    let proj_id = project.id;
    let alice_uid_db = alice_uid.clone();
    h.services
        .pool
        .write(move |conn| {
            conn.execute(
                "INSERT INTO project_memberships (
                    project_id, subject_uid, subject_kind, role,
                    allow_export, allow_delete_own, allow_shared_layout
                 ) VALUES (?1, ?2, 'human', 'editor', 1, 1, 1)",
                (proj_id, alice_uid_db),
            )?;
            Ok(())
        })
        .await
        .expect("add alice to project");

    // Approve mock loopback server in outbound allowlist.
    let (st, _) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/outbound-targets",
            &root_cookie,
            Some(&root_csrf),
            Some(json!({
                "host": "127.0.0.1",
                "port": mock.addr.port(),
                "allow_http": true,
                "allow_private_ip": true
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);

    let base_url = format!("http://127.0.0.1:{}/v1", mock.addr.port());

    // Create 4-dim and 8-dim embedding models.
    let (st, m4) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/models",
            &root_cookie,
            Some(&root_csrf),
            Some(json!({
                "name": "Embed 4D",
                "adapter_kind": "openai_compatible",
                "base_url": base_url,
                "model_id": "emb-4d",
                "api_key": "sk-emb-4d-secret"
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);
    let model_4d_uid = m4["model"]["model_uid"]
        .as_str()
        .expect("4d model_uid")
        .to_owned();

    let (st, m8) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/models",
            &root_cookie,
            Some(&root_csrf),
            Some(json!({
                "name": "Embed 8D",
                "adapter_kind": "openai_compatible",
                "base_url": base_url,
                "model_id": "emb-8d",
                "api_key": "sk-emb-8d-secret"
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);
    let model_8d_uid = m8["model"]["model_uid"]
        .as_str()
        .expect("8d model_uid")
        .to_owned();

    // Create two documents in P1: doc_reimb (报销制度) and doc_travel (差旅制度).
    let doc_reimb = h
        .services
        .documents
        .create_document(
            &project.project_uid,
            root_id,
            &root_uid,
            "报销审批制度",
            vec![DocBlockInput {
                block_uid: Some("blk-v1".to_owned()),
                block_type: "paragraph".to_owned(),
                attrs: json!({}),
                content: json!([{ "type": "text", "text": "旧版报销说明 v1" }]),
            }],
            1_700_000_001_000,
        )
        .await
        .expect("create doc_reimb");

    let doc_travel = h
        .services
        .documents
        .create_document(
            &project.project_uid,
            root_id,
            &root_uid,
            "差旅标准",
            vec![DocBlockInput {
                block_uid: Some("blk-travel".to_owned()),
                block_type: "paragraph".to_owned(),
                attrs: json!({}),
                content: json!([{ "type": "text", "text": "国内差旅住宿和交通标准" }]),
            }],
            1_700_000_001_500,
        )
        .await
        .expect("create doc_travel");

    // Verify disabled by default -> indexing does ZERO outbound HTTP calls.
    let (st, cfg0) = h
        .request_json(
            Method::GET,
            "/api/v1/ai/embeddings/config",
            &alice_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(cfg0["enabled"], json!(false));

    let (st, idx_disabled) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/embeddings/index",
            &alice_cookie,
            Some(&alice_csrf),
            Some(json!({
                "project_uid": project.project_uid,
                "resource_type": "doc",
                "resource_uid": doc_reimb.doc_uid,
                "source_version": 1,
                "chunks": [{ "text": "旧版报销说明 v1", "location": { "page": 1, "block_uid": "blk-v1" } }]
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(idx_disabled["disabled"], json!(true));
    assert_eq!(idx_disabled["indexed"], json!(0));
    assert_eq!(mock.request_count.load(Ordering::SeqCst), 0);

    // 1. Enable 4-dim embedding model, index v1 and then v2 with location + sensitive field check.
    let (st, cfg1) = h
        .request_json(
            Method::PUT,
            "/api/v1/ai/embeddings/config",
            &root_cookie,
            Some(&root_csrf),
            Some(json!({
                "enabled": true,
                "model_uid": model_4d_uid
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(cfg1["enabled"], json!(true));
    assert_eq!(cfg1["active_model_uid"], json!(model_4d_uid));

    let (st, idx_v1) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/embeddings/index",
            &alice_cookie,
            Some(&alice_csrf),
            Some(json!({
                "project_uid": project.project_uid,
                "resource_type": "doc",
                "resource_uid": doc_reimb.doc_uid,
                "source_version": 1,
                "chunks": [{
                    "text": "旧版报销说明 v1 CONFIDENTIAL_SALARY_998877",
                    "location": { "page": 1, "block_uid": "blk-v1" }
                }],
                "fields": {
                    "title": "报销审批制度",
                    "salary": "CONFIDENTIAL_SALARY_998877",
                    "api_key": "sk-never-send-to-embedder"
                }
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(idx_v1["indexed"], json!(1));
    assert_eq!(idx_v1["dimensions"], json!(4));
    let stripped: Vec<String> = idx_v1["stripped_fields"]
        .as_array()
        .expect("stripped_fields array")
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    assert!(stripped.contains(&"salary".to_owned()));
    assert!(stripped.contains(&"api_key".to_owned()));

    // Assert sensitive values were NEVER sent to the mock embedding server.
    {
        let bodies = mock.received_bodies.lock().expect("lock bodies");
        for b in bodies.iter() {
            assert!(
                !b.contains("CONFIDENTIAL_SALARY_998877"),
                "sensitive salary value leaked to embedding provider: {b}"
            );
            assert!(
                !b.contains("sk-never-send-to-embedder"),
                "sensitive api_key value leaked to embedding provider: {b}"
            );
        }
    }

    // Index doc_travel as well so there are multiple chunks to batch-scan.
    let (st, idx_travel) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/embeddings/index",
            &alice_cookie,
            Some(&alice_csrf),
            Some(json!({
                "project_uid": project.project_uid,
                "resource_type": "doc",
                "resource_uid": doc_travel.doc_uid,
                "source_version": 1,
                "chunks": [{
                    "text": "国内差旅住宿和交通标准",
                    "location": { "page": 1, "block_uid": "blk-travel" }
                }]
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(idx_travel["indexed"], json!(1));

    // Advance doc_reimb to v2 in DB and index v2 with updated page/block location.
    let doc_reimb_uid_db = doc_reimb.doc_uid.clone();
    h.services
        .pool
        .write(move |conn| {
            conn.execute(
                "UPDATE doc_documents
                 SET current_version = 2, plain_text = '新版报销审批流程 v2'
                 WHERE doc_uid = ?1",
                [doc_reimb_uid_db],
            )?;
            Ok(())
        })
        .await
        .expect("bump doc to v2");

    let (st, idx_v2) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/embeddings/index",
            &alice_cookie,
            Some(&alice_csrf),
            Some(json!({
                "project_uid": project.project_uid,
                "resource_type": "doc",
                "resource_uid": doc_reimb.doc_uid,
                "source_version": 2,
                "chunks": [{
                    "text": "新版报销审批流程 v2",
                    "location": { "page": 2, "block_uid": "blk-v2", "range": "0..16" }
                }]
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(idx_v2["indexed"], json!(1));
    assert!(idx_v2["removed_stale_chunks"].as_u64().unwrap_or(0) >= 1);

    // 2 & 3. Query synonym "费用申请" -> hits v2 chunk with location_json preserved,
    // old v1 chunk NOT returned, bounded batches_scanned >= 1 and candidate_bytes_peak <= max_candidate_bytes.
    let max_bytes = 2048usize;
    let (st, search_syn) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/embeddings/search",
            &alice_cookie,
            Some(&alice_csrf),
            Some(json!({
                "query": "费用申请",
                "project_uid": project.project_uid,
                "limit": 10,
                "batch_size": 1,
                "max_candidate_bytes": max_bytes
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(search_syn["mode"], json!("hybrid"));
    assert_eq!(search_syn["active_dimensions"], json!(4));
    assert!(
        search_syn["batches_scanned"].as_u64().unwrap_or(0) >= 1,
        "expected batches_scanned >= 1, got {search_syn}"
    );
    assert!(
        search_syn["candidate_bytes_peak"]
            .as_u64()
            .unwrap_or(u64::MAX)
            <= max_bytes as u64,
        "candidate_bytes_peak exceeded budget: {search_syn}"
    );

    let hits = search_syn["hits"].as_array().expect("hits array");
    assert!(
        !hits.is_empty(),
        "expected semantic synonym hit for 费用申请"
    );
    let top_hit = &hits[0];
    assert_eq!(top_hit["resource_uid"], json!(doc_reimb.doc_uid));
    assert_eq!(top_hit["source_version"], json!(2));
    assert_eq!(top_hit["location_json"]["page"], json!(2));
    assert_eq!(top_hit["location_json"]["block_uid"], json!("blk-v2"));
    assert_eq!(top_hit["location_json"]["range"], json!("0..16"));
    for hit in hits {
        if hit["resource_uid"] == json!(doc_reimb.doc_uid) {
            assert_eq!(
                hit["source_version"],
                json!(2),
                "stale v1 chunk must never be returned"
            );
        }
    }

    // Verify live stale-version exclusion even BEFORE index cleanup:
    // bump doc_reimb to v3 in DB without re-indexing, then search -> doc_reimb is excluded immediately.
    let doc_reimb_uid_v3 = doc_reimb.doc_uid.clone();
    h.services
        .pool
        .write(move |conn| {
            conn.execute(
                "UPDATE doc_documents SET current_version = 3 WHERE doc_uid = ?1",
                [doc_reimb_uid_v3],
            )?;
            Ok(())
        })
        .await
        .expect("bump doc to v3");

    let (st, stale_search) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/embeddings/search",
            &alice_cookie,
            Some(&alice_csrf),
            Some(json!({
                "query": "费用申请",
                "project_uid": project.project_uid
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let stale_hits = stale_search["hits"].as_array().expect("stale hits");
    assert!(
        !stale_hits
            .iter()
            .any(|hit| hit["resource_uid"] == json!(doc_reimb.doc_uid)),
        "v2 chunk must be excluded immediately once live doc is v3: {stale_search}"
    );

    // Restore doc_reimb to v2 for subsequent tests.
    let doc_reimb_uid_restore = doc_reimb.doc_uid.clone();
    h.services
        .pool
        .write(move |conn| {
            conn.execute(
                "UPDATE doc_documents SET current_version = 2 WHERE doc_uid = ?1",
                [doc_reimb_uid_restore],
            )?;
            Ok(())
        })
        .await
        .expect("restore doc to v2");

    // 4. Switch active embedding model to 8-dim model -> 4-dim vectors strictly isolated,
    //    indexing & searching with 8-dim works cleanly without cross-dimension errors or leaks.
    let (st, cfg8) = h
        .request_json(
            Method::PUT,
            "/api/v1/ai/embeddings/config",
            &root_cookie,
            Some(&root_csrf),
            Some(json!({
                "enabled": true,
                "model_uid": model_8d_uid
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(cfg8["active_model_uid"], json!(model_8d_uid));
    assert_eq!(cfg8["active_dimensions"], json!(0));

    // Before indexing 8-dim, searching must NOT leak 4-dim chunks or error.
    let (st, iso_search) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/embeddings/search",
            &alice_cookie,
            Some(&alice_csrf),
            Some(json!({
                "query": "费用申请",
                "project_uid": project.project_uid
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(iso_search["hits"].as_array().unwrap().len(), 0);

    // Index v2 with 8-dim model.
    let (st, idx_8d) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/embeddings/index",
            &alice_cookie,
            Some(&alice_csrf),
            Some(json!({
                "project_uid": project.project_uid,
                "resource_type": "doc",
                "resource_uid": doc_reimb.doc_uid,
                "source_version": 2,
                "chunks": [{
                    "text": "新版报销审批流程 v2 (8D)",
                    "location": { "page": 2, "block_uid": "blk-v2-8d" }
                }]
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(idx_8d["dimensions"], json!(8));

    let (st, search_8d) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/embeddings/search",
            &alice_cookie,
            Some(&alice_csrf),
            Some(json!({
                "query": "费用申请",
                "project_uid": project.project_uid
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(search_8d["active_dimensions"], json!(8));
    let hits_8d = search_8d["hits"].as_array().expect("8d hits");
    assert_eq!(hits_8d.len(), 1);
    assert_eq!(hits_8d[0]["resource_uid"], json!(doc_reimb.doc_uid));
    assert_eq!(hits_8d[0]["location_json"]["block_uid"], json!("blk-v2-8d"));

    // 5. Revoke Alice's project membership -> immediately returns 0 hits without rebuild!
    let alice_uid_rm = alice_uid.clone();
    h.services
        .pool
        .write(move |conn| {
            conn.execute(
                "DELETE FROM project_memberships WHERE project_id = ?1 AND subject_uid = ?2",
                (proj_id, alice_uid_rm),
            )?;
            Ok(())
        })
        .await
        .expect("revoke alice membership");

    let (st, revoked_sem) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/embeddings/search",
            &alice_cookie,
            Some(&alice_csrf),
            Some(json!({
                "query": "费用申请"
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(revoked_sem["total"], json!(0));
    assert!(
        revoked_sem["hits"].as_array().unwrap().is_empty(),
        "revoked member must immediately receive 0 semantic hits"
    );

    let (st, revoked_kw) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/embeddings/search",
            &alice_cookie,
            Some(&alice_csrf),
            Some(json!({
                "query": "报销"
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(revoked_kw["total"], json!(0));
    assert!(
        revoked_kw["hits"].as_array().unwrap().is_empty(),
        "revoked member must immediately receive 0 hybrid/keyword hits"
    );

    // 6. Disable embedding (enabled = false) -> reset mock hit counter, run search ->
    //    assert ZERO outbound embedding HTTP requests AND FTS5 keyword search still returns hits!
    let (st, cfg_off) = h
        .request_json(
            Method::PUT,
            "/api/v1/ai/embeddings/config",
            &root_cookie,
            Some(&root_csrf),
            Some(json!({
                "enabled": false
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(cfg_off["enabled"], json!(false));

    mock.request_count.store(0, Ordering::SeqCst);

    let (st, kw_only) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/embeddings/search",
            &root_cookie,
            Some(&root_csrf),
            Some(json!({
                "query": "报销",
                "project_uid": project.project_uid
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        mock.request_count.load(Ordering::SeqCst),
        0,
        "disabling embeddings must immediately halt all outbound embedding HTTP calls"
    );
    assert_eq!(kw_only["mode"], json!("keyword"));
    assert_eq!(kw_only["embedding_enabled"], json!(false));
    let kw_hits = kw_only["hits"].as_array().expect("keyword hits");
    assert!(
        kw_hits
            .iter()
            .any(|hit| hit["resource_uid"] == json!(doc_reimb.doc_uid)),
        "FTS5 keyword search must continue working when embeddings are disabled: {kw_only}"
    );

    // Verify rebuild clears chunks and increments index_version.
    let (st, rebuilt) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/embeddings/rebuild",
            &root_cookie,
            Some(&root_csrf),
            Some(json!({})),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert!(rebuilt["cleared_chunks"].as_u64().unwrap_or(0) >= 2);
    assert_eq!(rebuilt["index_version"], json!(2));
}

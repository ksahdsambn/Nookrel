//! T116: File-to-AI Analysis, Vision vs Non-Vision Comparison, Scanned PDF Explicit OCR Auth,
//! Unread Pages & Provenance, Archive Non-Fabrication, and Original-to-Derived Authz
//! Suspension Linkage.

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use nookrel_adapters::bootstrap::InitRequest;
use nookrel_adapters::db::DbPool;
use nookrel_adapters::file_store::FailPoint;
use nookrel_adapters::projects::CreateProjectInput;
use nookrel_web::auth_api::AppServices;
use nookrel_web::{WebState, build_router_with_state};
use serde_json::{Value, json};
use std::io::Cursor;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tower::ServiceExt;

struct MockVisionServer {
    addr: SocketAddr,
    total_hits: Arc<AtomicUsize>,
    received_bodies: Arc<Mutex<Vec<String>>>,
}

impl MockVisionServer {
    fn hits(&self) -> usize {
        self.total_hits.load(Ordering::SeqCst)
    }

    fn reset_hits(&self) {
        self.total_hits.store(0, Ordering::SeqCst);
    }
}

async fn start_mock_vision_server() -> MockVisionServer {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock vision server");
    let addr = listener.local_addr().expect("mock local addr");
    let total_hits = Arc::new(AtomicUsize::new(0));
    let received_bodies = Arc::new(Mutex::new(Vec::<String>::new()));

    let hits_clone = total_hits.clone();
    let bodies_clone = received_bodies.clone();

    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let hits = hits_clone.clone();
            let bodies = bodies_clone.clone();
            tokio::spawn(async move {
                let mut buf = Vec::with_capacity(16384);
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

                hits.fetch_add(1, Ordering::SeqCst);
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
                    .unwrap_or("vision-model-a");
                let has_image = body_str.contains("image_url");
                let is_ocr = body_str.contains("Perform OCR") || body_str.contains("scanned pages");

                // Model B does NOT support vision
                if model == "text-only-model-b" && has_image {
                    let err_json = json!({
                        "error": { "message": "model does not support image inputs" }
                    })
                    .to_string();
                    let resp = format!(
                        "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        err_json.len(),
                        err_json
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                    return;
                }

                let content = if is_ocr {
                    "OCR_EXTRACTED_PAGE_2: Signed Q4 Budget Approval Total 420000 USD"
                } else if has_image {
                    "VISION_DESCRIPTION: Architecture diagram with Rust API server and SQLite WAL database"
                } else {
                    "{\"ok\":true}"
                };

                let resp_json = json!({
                    "id": "chatcmpl-t116",
                    "object": "chat.completion",
                    "model": model,
                    "choices": [{
                        "index": 0,
                        "message": {
                            "role": "assistant",
                            "content": content
                        },
                        "finish_reason": "stop"
                    }]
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

    MockVisionServer {
        addr,
        total_hits,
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
        dir.push(format!("nookrel-t116-{tag}-{suffix}"));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let db_path = dir.join("nookrel.sqlite");
        let pool = DbPool::open(&db_path, 1, 64).expect("open db pool");
        let services = Arc::new(
            AppServices::new(
                pool,
                &dir,
                Some("init-secret-t116"),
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
                request_id: "req-init-116".to_owned(),
                init_token: "init-secret-t116".to_owned(),
                team_name: "T116 Team".to_owned(),
                admin_username: "rootadmin".to_owned(),
                admin_email: Some("root@t116.local".to_owned()),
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
                "req-create-member-116",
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
                    (uid_for_db,),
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
async fn t116_file_to_ai_vision_ocr_archive_and_authz_linkage() {
    let mock = start_mock_vision_server().await;
    let h = TestHarness::new("full").await;

    let (root_cookie, root_csrf, root_id, root_uid) = h.setup_root_and_login().await;
    let (member_cookie, member_csrf, _member_id, member_uid) = h
        .create_member_and_login(root_id, "member116", "MemberPass!123")
        .await;

    // Create project and add regular member (editor)
    let project = h
        .services
        .projects
        .create_blank_project(
            root_id,
            &root_uid,
            "req-proj-116",
            CreateProjectInput {
                name: "File AI Analysis Project".to_owned(),
                description: "T116 vision, OCR, and derivation linkage".to_owned(),
                icon: "folder".to_owned(),
                color: "#0f766e".to_owned(),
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
    let member_uid_db = member_uid.clone();
    h.services
        .pool
        .write(move |conn| {
            conn.execute(
                "INSERT INTO project_memberships (
                    project_id, subject_uid, subject_kind, role,
                    allow_export, allow_delete_own, allow_shared_layout
                 ) VALUES (?1, ?2, 'human', 'editor', 1, 1, 1)",
                (proj_id, member_uid_db),
            )?;
            Ok(())
        })
        .await
        .expect("add member to project");

    // 1. Approve loopback mock server in outbound allowlist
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

    // 2. Configure Model A (vision: true) and Model B (vision: false) and probe both
    let (st, m_a_resp) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/models",
            &root_cookie,
            Some(&root_csrf),
            Some(json!({
                "name": "Vision Model A",
                "adapter_kind": "openai_compatible",
                "base_url": base_url,
                "model_id": "vision-model-a",
                "api_key": "sk-test-vision-a-secret",
                "is_default": true
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);
    let model_a_uid = m_a_resp["model"]["model_uid"]
        .as_str()
        .expect("model A uid")
        .to_owned();

    let (st, probe_a) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/ai/models/{model_a_uid}/probe"),
            &root_cookie,
            Some(&root_csrf),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(probe_a["capabilities"]["vision"], Value::Bool(true));

    let (st, m_b_resp) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/models",
            &root_cookie,
            Some(&root_csrf),
            Some(json!({
                "name": "Text-Only Model B",
                "adapter_kind": "openai_compatible",
                "base_url": base_url,
                "model_id": "text-only-model-b",
                "api_key": "sk-test-text-b-secret"
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);
    let model_b_uid = m_b_resp["model"]["model_uid"]
        .as_str()
        .expect("model B uid")
        .to_owned();

    let (st, probe_b) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/ai/models/{model_b_uid}/probe"),
            &root_cookie,
            Some(&root_csrf),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(probe_b["capabilities"]["vision"], Value::Bool(false));

    // Reset mock hit counter after capability probing
    mock.reset_hits();

    // 3. Upload synthetic PNG, scanned PDF, ZIP archive, and TXT file
    let tiny_png_bytes: Vec<u8> = vec![
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89,
    ];
    let png_file = h
        .services
        .file_store
        .store_stream_with_failpoint(
            &root_uid,
            &project.project_uid,
            None,
            "architecture.png",
            "image/png",
            "image/png",
            "stored",
            "ok",
            "",
            "{}",
            Cursor::new(tiny_png_bytes),
            1_700_000_001_000,
            FailPoint::None,
        )
        .await
        .expect("upload png");

    let pdf_bytes = b"%PDF-1.4\n%PAGE:1:Executive summary of Q4 roadmap\n%SCANNED_PAGE:2\n%%EOF\n";
    let pdf_file = h
        .services
        .file_store
        .store_stream_with_failpoint(
            &root_uid,
            &project.project_uid,
            None,
            "q4_report.pdf",
            "application/pdf",
            "application/pdf",
            "stored",
            "ok",
            "",
            "{}",
            Cursor::new(pdf_bytes.as_slice()),
            1_700_000_002_000,
            FailPoint::None,
        )
        .await
        .expect("upload pdf");

    let mut zip_buf = Vec::new();
    {
        let mut zw = zip::ZipWriter::new(Cursor::new(&mut zip_buf));
        let opts = zip::write::SimpleFileOptions::default();
        zw.start_file("secret_inside.txt", opts)
            .expect("start zip file");
        std::io::Write::write_all(&mut zw, b"do not fabricate this").expect("write zip entry");
        zw.finish().expect("finish zip");
    }
    let zip_file = h
        .services
        .file_store
        .store_stream_with_failpoint(
            &root_uid,
            &project.project_uid,
            None,
            "bundle.zip",
            "application/zip",
            "application/zip",
            "stored",
            "unsupported",
            "",
            "{}",
            Cursor::new(zip_buf),
            1_700_000_003_000,
            FailPoint::None,
        )
        .await
        .expect("upload zip");

    let txt_bytes =
        b"title: Release Notes\npassword: super-secret-password\nsummary: Ready for launch\n";
    let txt_file = h
        .services
        .file_store
        .store_stream_with_failpoint(
            &root_uid,
            &project.project_uid,
            None,
            "notes.txt",
            "text/plain",
            "text/plain",
            "stored",
            "ok",
            "",
            "{}",
            Cursor::new(txt_bytes.as_slice()),
            1_700_000_004_000,
            FailPoint::None,
        )
        .await
        .expect("upload txt");

    // 4. Vision vs Non-Vision comparison on PNG
    // 4a. Analyze PNG with Model B (vision: false) -> unreadable, empty text, 0 mock hits
    let (st, non_vision_resp) = h
        .request_json(
            Method::POST,
            &format!(
                "/api/v1/projects/{}/files/{}/ai-analyze",
                project.project_uid, png_file.file_uid
            ),
            &member_cookie,
            Some(&member_csrf),
            Some(json!({
                "model_uid": model_b_uid
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(
        non_vision_resp["analysis"]["analysis_kind"],
        "vision_analyze"
    );
    assert_eq!(non_vision_resp["analysis"]["status"], "unreadable");
    assert_eq!(non_vision_resp["analysis"]["extracted_text"], "");
    assert!(
        non_vision_resp["analysis"]["unparsed_reason"]
            .as_str()
            .unwrap_or("")
            .contains("lacks vision capability")
    );
    assert_eq!(
        mock.hits(),
        0,
        "non-vision model MUST NOT receive any outbound request for image analysis"
    );

    // 4b. Analyze PNG with Model A (vision: true) -> completed with vision description & provenance
    let (st, vision_resp) = h
        .request_json(
            Method::POST,
            &format!(
                "/api/v1/projects/{}/files/{}/ai-analyze",
                project.project_uid, png_file.file_uid
            ),
            &member_cookie,
            Some(&member_csrf),
            Some(json!({
                "model_uid": model_a_uid
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(vision_resp["analysis"]["status"], "completed");
    assert_eq!(vision_resp["analysis"]["vision_model_uid"], model_a_uid);
    assert_eq!(
        vision_resp["analysis"]["source_file_uid"],
        png_file.file_uid
    );
    assert_eq!(
        vision_resp["analysis"]["source_sha256"],
        png_file.sha256_hex
    );
    assert!(
        vision_resp["analysis"]["extracted_text"]
            .as_str()
            .unwrap_or("")
            .contains("VISION_DESCRIPTION")
    );
    assert_eq!(mock.hits(), 1);
    let png_analysis_uid = vision_resp["analysis"]["analysis_uid"]
        .as_str()
        .expect("png analysis uid")
        .to_owned();

    // Verify base64 image_url was sent to mock server
    {
        let bodies = mock.received_bodies.lock().expect("lock bodies");
        assert!(
            bodies
                .last()
                .is_some_and(|b| b.contains("data:image/png;base64,")),
            "vision call must send data:image/png;base64 image_url"
        );
    }

    // 5. Scanned PDF explicit OCR authorization
    let hits_before_pdf = mock.hits();
    // 5a. Analyze PDF with ocr_authorized: false -> partial, unread_pages == [2], 0 OCR calls
    let (st, pdf_no_ocr) = h
        .request_json(
            Method::POST,
            &format!(
                "/api/v1/projects/{}/files/{}/ai-analyze",
                project.project_uid, pdf_file.file_uid
            ),
            &member_cookie,
            Some(&member_csrf),
            Some(json!({
                "ocr_authorized": false
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(pdf_no_ocr["analysis"]["status"], "partial");
    assert_eq!(pdf_no_ocr["analysis"]["unread_pages"], json!([2]));
    assert!(
        pdf_no_ocr["analysis"]["extracted_text"]
            .as_str()
            .unwrap_or("")
            .contains("Executive summary of Q4 roadmap")
    );
    assert_eq!(
        mock.hits(),
        hits_before_pdf,
        "OCR must NOT be invoked when ocr_authorized == false"
    );
    let pdf_anl_1 = pdf_no_ocr["analysis"]["analysis_uid"]
        .as_str()
        .expect("pdf anl 1")
        .to_owned();

    // 5b. Analyze SAME PDF again with ocr_authorized: true + Model A -> 2nd derivation, completed, unread_pages == []
    let (st, pdf_with_ocr) = h
        .request_json(
            Method::POST,
            &format!(
                "/api/v1/projects/{}/files/{}/ai-analyze",
                project.project_uid, pdf_file.file_uid
            ),
            &member_cookie,
            Some(&member_csrf),
            Some(json!({
                "ocr_authorized": true,
                "model_uid": model_a_uid
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);
    let pdf_anl_2 = pdf_with_ocr["analysis"]["analysis_uid"]
        .as_str()
        .expect("pdf anl 2")
        .to_owned();
    assert_ne!(
        pdf_anl_1, pdf_anl_2,
        "repeated analysis of same original file must create distinct analysis_uid"
    );
    assert_eq!(pdf_with_ocr["analysis"]["status"], "completed");
    assert_eq!(pdf_with_ocr["analysis"]["unread_pages"], json!([]));
    assert_eq!(
        pdf_with_ocr["analysis"]["source_file_uid"],
        pdf_file.file_uid
    );
    assert_eq!(
        pdf_with_ocr["analysis"]["source_sha256"],
        pdf_file.sha256_hex
    );
    assert!(
        pdf_with_ocr["analysis"]["extracted_text"]
            .as_str()
            .unwrap_or("")
            .contains("OCR_EXTRACTED_PAGE_2")
    );
    assert_eq!(mock.hits(), hits_before_pdf + 1);

    // 6. ZIP archive non-fabrication & TXT sensitive stripping
    let hits_before_zip = mock.hits();
    let (st, zip_resp) = h
        .request_json(
            Method::POST,
            &format!(
                "/api/v1/projects/{}/files/{}/ai-analyze",
                project.project_uid, zip_file.file_uid
            ),
            &member_cookie,
            Some(&member_csrf),
            Some(json!({})),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(zip_resp["analysis"]["analysis_kind"], "unsupported_meta");
    assert_eq!(zip_resp["analysis"]["status"], "unreadable");
    assert_eq!(zip_resp["analysis"]["extracted_text"], "");
    assert!(
        zip_resp["analysis"]["unparsed_reason"]
            .as_str()
            .unwrap_or("")
            .contains("not read")
    );
    assert_eq!(mock.hits(), hits_before_zip);

    let (st, txt_resp) = h
        .request_json(
            Method::POST,
            &format!(
                "/api/v1/projects/{}/files/{}/ai-analyze",
                project.project_uid, txt_file.file_uid
            ),
            &member_cookie,
            Some(&member_csrf),
            Some(json!({})),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(txt_resp["analysis"]["status"], "completed");
    let txt_extracted = txt_resp["analysis"]["extracted_text"]
        .as_str()
        .unwrap_or("");
    assert!(txt_extracted.contains("Release Notes"));
    assert!(
        !txt_extracted.contains("super-secret-password"),
        "sensitive field must be stripped from extracted text"
    );

    // 7. Original-to-Derived Authz Suspension Linkage
    // 7a. Admin calls reevaluate-derivations on PNG file -> suspends all linked analyses
    let (st, reeval_resp) = h
        .request_json(
            Method::POST,
            &format!(
                "/api/v1/projects/{}/files/{}/reevaluate-derivations",
                project.project_uid, png_file.file_uid
            ),
            &root_cookie,
            Some(&root_csrf),
            Some(json!({
                "reason": "Source diagram classified confidential",
                "tightened_fields": ["internal_topology"]
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(reeval_resp["suspended_count"], 2);

    // 7b. Regular project member tries GET /ai-analyses/{png_analysis_uid} -> 403 DERIVATION_SUSPENDED
    let (st, blocked_resp) = h
        .request_json(
            Method::GET,
            &format!(
                "/api/v1/projects/{}/ai-analyses/{}",
                project.project_uid, png_analysis_uid
            ),
            &member_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(blocked_resp["code"], "DERIVATION_SUSPENDED");

    // List endpoint for regular member also hides extracted_text of suspended analyses
    let (st, list_resp) = h
        .request_json(
            Method::GET,
            &format!(
                "/api/v1/projects/{}/files/{}/ai-analyses",
                project.project_uid, png_file.file_uid
            ),
            &member_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let analyses_arr = list_resp["analyses"].as_array().expect("analyses array");
    assert_eq!(analyses_arr.len(), 2);
    for item in analyses_arr {
        assert_eq!(item["sharing_suspended"], Value::Bool(true));
        assert_eq!(item["extracted_text"], "");
    }

    // 7c. Admin calls verify-release -> sharing_suspended == false, regular member can read again!
    let (st, released_resp) = h
        .request_json(
            Method::POST,
            &format!(
                "/api/v1/projects/{}/ai-analyses/{}/verify-release",
                project.project_uid, png_analysis_uid
            ),
            &root_cookie,
            Some(&root_csrf),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        released_resp["analysis"]["sharing_suspended"],
        Value::Bool(false)
    );
    assert_eq!(released_resp["analysis"]["verified_by_uid"], root_uid);

    let (st, member_after_release) = h
        .request_json(
            Method::GET,
            &format!(
                "/api/v1/projects/{}/ai-analyses/{}",
                project.project_uid, png_analysis_uid
            ),
            &member_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        member_after_release["analysis"]["sharing_suspended"],
        Value::Bool(false)
    );
    assert!(
        member_after_release["analysis"]["extracted_text"]
            .as_str()
            .unwrap_or("")
            .contains("VISION_DESCRIPTION")
    );
}

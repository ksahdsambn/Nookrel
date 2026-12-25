//! Integration tests for T051: Chunked uploads, restart resume (missing chunks only),
//! chunk immutability (409 on replace), over-quota rejection, expired session rejection &
//! temp cleanup, single-publish idempotency, live revocation blocking resume/complete/download,
//! and HTTP Range (206 Partial Content) downloads.

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use nookrel_adapters::db::DbPool;
use nookrel_web::auth_api::AppServices;
use nookrel_web::{WebState, build_router_with_state};
use serde_json::{Value, json};
use std::sync::Arc;
use time::OffsetDateTime;
use tower::ServiceExt;

async fn send_json(
    app: &axum::Router,
    method: Method,
    uri: &str,
    cookie: Option<&str>,
    csrf: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value, Vec<String>) {
    let mut b = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, "127.0.0.1:8080")
        .header(header::ORIGIN, "http://127.0.0.1:8080");
    if let Some(c) = cookie {
        b = b.header(header::COOKIE, c);
    }
    if let Some(t) = csrf {
        b = b.header("x-csrf-token", t);
    }
    let req = if let Some(val) = body {
        b.header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(val.to_string()))
            .unwrap()
    } else {
        b.body(Body::empty()).unwrap()
    };
    let resp = app.clone().oneshot(req).await.unwrap();
    let st = resp.status();
    let cookies: Vec<String> = resp
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok().map(str::to_owned))
        .collect();
    let bytes = axum::body::to_bytes(resp.into_body(), 2 * 1024 * 1024)
        .await
        .unwrap();
    let val: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (st, val, cookies)
}

async fn put_raw(
    app: &axum::Router,
    uri: &str,
    cookie: &str,
    csrf: &str,
    bytes: Vec<u8>,
) -> (StatusCode, Value) {
    let req = Request::builder()
        .method(Method::PUT)
        .uri(uri)
        .header(header::HOST, "127.0.0.1:8080")
        .header(header::ORIGIN, "http://127.0.0.1:8080")
        .header(header::COOKIE, cookie)
        .header("x-csrf-token", csrf)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .body(Body::from(bytes))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let st = resp.status();
    let out = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let val: Value = serde_json::from_slice(&out).unwrap_or(Value::Null);
    (st, val)
}

fn ck(set_cookies: &[String]) -> String {
    set_cookies
        .iter()
        .find_map(|c| c.split(';').next().map(str::to_owned))
        .unwrap_or_default()
}

#[tokio::test]
async fn t051_chunked_resume_idempotency_revocation_cleanup_and_range_download() {
    let dir = std::env::temp_dir().join(format!(
        "nk-t051-{}",
        OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("t051.db");
    let pool = DbPool::open(&db_path, 2, 16).unwrap();
    let services = Arc::new(
        AppServices::new(pool.clone(), &dir, Some("init-t051"), false, None, None)
            .await
            .unwrap(),
    );
    let app = build_router_with_state(WebState {
        services: Some(services.clone()),
        ..WebState::default()
    });

    // Setup admin + bob + project
    let (st, _, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-t051",
            "team_name": "T051 Team",
            "admin_username": "admin51",
            "admin_password": "AdminPassword123!"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (_, la, cka) = send_json(
        &app,
        Method::POST,
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "admin51", "password": "AdminPassword123!" })),
    )
    .await;
    let admin_ck = ck(&cka);
    let admin_csrf = la["csrf_token"].as_str().unwrap().to_owned();

    let (_, bob, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/auth/admin/users",
        Some(&admin_ck),
        Some(&admin_csrf),
        Some(json!({ "username": "bob51", "password": "BobPassword123!" })),
    )
    .await;
    let bob_uid = bob["user_uid"].as_str().unwrap().to_owned();

    let (_, proj, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/projects",
        Some(&admin_ck),
        Some(&admin_csrf),
        Some(json!({ "name": "Upload Proj" })),
    )
    .await;
    let puid = proj["project"]["project_uid"].as_str().unwrap().to_owned();

    let (st, _, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/projects/{puid}/members"),
        Some(&admin_ck),
        Some(&admin_csrf),
        Some(json!({ "subject_kind": "human", "subject_uid": bob_uid, "role": "editor" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (_, lb, ckb) = send_json(
        &app,
        Method::POST,
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "bob51", "password": "BobPassword123!" })),
    )
    .await;
    let bob_ck = ck(&ckb);
    let bob_csrf = lb["csrf_token"].as_str().unwrap().to_owned();

    // 1. Over-quota upload rejected (413)
    let (st, _, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/projects/{puid}/uploads"),
        Some(&bob_ck),
        Some(&bob_csrf),
        Some(json!({
            "file_name": "huge.bin",
            "total_size_bytes": 500_000_000_i64,
            "chunk_size_bytes": 1024
        })),
    )
    .await;
    assert_eq!(st, StatusCode::PAYLOAD_TOO_LARGE);

    // 2. Multi-chunk upload (3 chunks of 10 bytes = 30 bytes)
    let full = b"0123456789abcdefghijABCDEFGHIJ".to_vec();
    let expected_b3 = nookrel_domain::blake3_hex(&full);
    let (st, sess, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/projects/{puid}/uploads"),
        Some(&bob_ck),
        Some(&bob_csrf),
        Some(json!({
            "file_name": "notes.txt",
            "declared_mime": "text/plain",
            "total_size_bytes": 30,
            "chunk_size_bytes": 10,
            "expected_blake3": expected_b3
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let suid = sess["session_uid"].as_str().unwrap().to_owned();

    // Upload chunk 0 and chunk 2 (leave chunk 1 missing)
    let (st, info0) = put_raw(
        &app,
        &format!("/api/v1/projects/{puid}/uploads/{suid}/chunks/0"),
        &bob_ck,
        &bob_csrf,
        full[0..10].to_vec(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(info0["missing_chunks"], json!([1, 2]));

    // Replacing chunk 0 with DIFFERENT bytes -> 409 Conflict!
    let (st, _) = put_raw(
        &app,
        &format!("/api/v1/projects/{puid}/uploads/{suid}/chunks/0"),
        &bob_ck,
        &bob_csrf,
        b"TAMPERED!!".to_vec(),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);

    let (st, _) = put_raw(
        &app,
        &format!("/api/v1/projects/{puid}/uploads/{suid}/chunks/2"),
        &bob_ck,
        &bob_csrf,
        full[20..30].to_vec(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // 3. Simulate server restart (rebuild AppServices + Router on same DB & dir)
    let services_restarted = Arc::new(
        AppServices::new(pool.clone(), &dir, Some("init-t051"), false, None, None)
            .await
            .unwrap(),
    );
    let app2 = build_router_with_state(WebState {
        services: Some(services_restarted.clone()),
        ..WebState::default()
    });

    // Query status after restart -> ONLY chunk 1 is missing!
    let (st, resumed, _) = send_json(
        &app2,
        Method::GET,
        &format!("/api/v1/projects/{puid}/uploads/{suid}"),
        Some(&bob_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(resumed["missing_chunks"], json!([1]));

    // Upload ONLY missing chunk 1
    let (st, _) = put_raw(
        &app2,
        &format!("/api/v1/projects/{puid}/uploads/{suid}/chunks/1"),
        &bob_ck,
        &bob_csrf,
        full[10..20].to_vec(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Complete upload twice -> single-publish idempotency (same version_uid, version_no == 1)!
    let (st, pub1, _) = send_json(
        &app2,
        Method::POST,
        &format!("/api/v1/projects/{puid}/uploads/{suid}/complete"),
        Some(&bob_ck),
        Some(&bob_csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let fuid = pub1["file_uid"].as_str().unwrap().to_owned();
    let vuid1 = pub1["version_uid"].as_str().unwrap().to_owned();
    assert_eq!(pub1["version_no"], 1);
    assert!(!services_restarted.file_uploads.session_dir(&suid).exists());

    let (st, pub2, _) = send_json(
        &app2,
        Method::POST,
        &format!("/api/v1/projects/{puid}/uploads/{suid}/complete"),
        Some(&bob_ck),
        Some(&bob_csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(pub2["version_uid"], vuid1);
    assert_eq!(pub2["version_no"], 1);

    // 4. HTTP Range download -> 206 Partial Content
    let range_req = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/v1/projects/{puid}/files/{fuid}/download"))
        .header(header::HOST, "127.0.0.1:8080")
        .header(header::COOKIE, &bob_ck)
        .header(header::RANGE, "bytes=10-19")
        .body(Body::empty())
        .unwrap();
    let rresp = app2.clone().oneshot(range_req).await.unwrap();
    assert_eq!(rresp.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        rresp.headers().get(header::CONTENT_RANGE).unwrap(),
        "bytes 10-19/30"
    );
    let rbytes = axum::body::to_bytes(rresp.into_body(), 1024).await.unwrap();
    assert_eq!(&rbytes[..], b"abcdefghij");

    // 5. Cancel session reclaims temp space
    let (st, c_sess, _) = send_json(
        &app2,
        Method::POST,
        &format!("/api/v1/projects/{puid}/uploads"),
        Some(&bob_ck),
        Some(&bob_csrf),
        Some(json!({ "file_name": "cancel.txt", "total_size_bytes": 10, "chunk_size_bytes": 10 })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let c_suid = c_sess["session_uid"].as_str().unwrap().to_owned();
    assert!(
        services_restarted
            .file_uploads
            .session_dir(&c_suid)
            .exists()
    );
    let (st, _, _) = send_json(
        &app2,
        Method::POST,
        &format!("/api/v1/projects/{puid}/uploads/{c_suid}/cancel"),
        Some(&bob_ck),
        Some(&bob_csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        !services_restarted
            .file_uploads
            .session_dir(&c_suid)
            .exists()
    );

    // 6. Expired session rejected & cleaned up
    let (st, e_sess, _) = send_json(
        &app2,
        Method::POST,
        &format!("/api/v1/projects/{puid}/uploads"),
        Some(&bob_ck),
        Some(&bob_csrf),
        Some(json!({ "file_name": "exp.txt", "total_size_bytes": 10, "chunk_size_bytes": 10, "ttl_ms": 1 })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let e_suid = e_sess["session_uid"].as_str().unwrap().to_owned();
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    let (st, _) = put_raw(
        &app2,
        &format!("/api/v1/projects/{puid}/uploads/{e_suid}/chunks/0"),
        &bob_ck,
        &bob_csrf,
        b"0123456789".to_vec(),
    )
    .await;
    assert_eq!(st, StatusCode::GONE);
    let (st, cl, _) = send_json(
        &app2,
        Method::POST,
        "/api/v1/uploads/cleanup-expired",
        Some(&admin_ck),
        Some(&admin_csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(cl["cleaned"].as_u64().unwrap() >= 1);
    assert!(
        !services_restarted
            .file_uploads
            .session_dir(&e_suid)
            .exists()
    );

    // 7. Revoke Bob's project membership -> old open session CANNOT resume/put/complete, AND cannot download!
    let (st, r_sess, _) = send_json(
        &app2,
        Method::POST,
        &format!("/api/v1/projects/{puid}/uploads"),
        Some(&bob_ck),
        Some(&bob_csrf),
        Some(json!({ "file_name": "revoked.txt", "total_size_bytes": 10, "chunk_size_bytes": 10 })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let r_suid = r_sess["session_uid"].as_str().unwrap().to_owned();

    let (st, _, _) = send_json(
        &app2,
        Method::POST,
        &format!("/api/v1/projects/{puid}/members/remove"),
        Some(&admin_ck),
        Some(&admin_csrf),
        Some(json!({ "subject_uid": bob_uid })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Resume blocked
    let (st, _, _) = send_json(
        &app2,
        Method::GET,
        &format!("/api/v1/projects/{puid}/uploads/{r_suid}"),
        Some(&bob_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Chunk upload blocked
    let (st, _) = put_raw(
        &app2,
        &format!("/api/v1/projects/{puid}/uploads/{r_suid}/chunks/0"),
        &bob_ck,
        &bob_csrf,
        b"0123456789".to_vec(),
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Complete blocked
    let (st, _, _) = send_json(
        &app2,
        Method::POST,
        &format!("/api/v1/projects/{puid}/uploads/{r_suid}/complete"),
        Some(&bob_ck),
        Some(&bob_csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Download blocked
    let dl_req = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/v1/projects/{puid}/files/{fuid}/download"))
        .header(header::HOST, "127.0.0.1:8080")
        .header(header::COOKIE, &bob_ck)
        .body(Body::empty())
        .unwrap();
    let dl_resp = app2.clone().oneshot(dl_req).await.unwrap();
    assert_eq!(dl_resp.status(), StatusCode::NOT_FOUND);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn t157_max_4mib_upload_chunk_succeeds_and_over_limit_rejected_413() {
    let dir = std::env::temp_dir().join(format!(
        "nk-t157-4mib-{}",
        OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let pool = DbPool::open(&dir.join("t157-4mib.db"), 2, 16).unwrap();
    let services = Arc::new(
        AppServices::new(
            pool.clone(),
            &dir,
            Some("init-t157-chunk"),
            false,
            None,
            None,
        )
        .await
        .unwrap(),
    );
    let app = build_router_with_state(WebState {
        services: Some(services.clone()),
        ..WebState::default()
    });

    let (st, _, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-t157-chunk",
            "team_name": "T157 4MiB Team",
            "admin_username": "admin4m",
            "admin_password": "AdminPassword#12345"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, la, cka) = send_json(
        &app,
        Method::POST,
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "admin4m", "password": "AdminPassword#12345" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let cookie = ck(&cka);
    let csrf = la["csrf_token"].as_str().unwrap().to_owned();

    let (st, proj, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/projects",
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "name": "Chunk 4MiB Project" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let puid = proj["project"]["project_uid"].as_str().unwrap().to_owned();

    let max_chunk: usize = nookrel_adapters::file_uploads::MAX_CHUNK_BYTES as usize;
    assert_eq!(max_chunk, 4 * 1024 * 1024);

    // Create a 1-chunk upload session with exact MAX_CHUNK_BYTES (4 MiB)
    let (st, sess, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/projects/{puid}/uploads"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "file_name": "exact-4mib.bin",
            "declared_mime": "application/octet-stream",
            "total_size_bytes": max_chunk as i64,
            "chunk_size_bytes": max_chunk as i64
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let suid = sess["session_uid"].as_str().unwrap().to_owned();

    // 1. Sending 4 MiB + 1 byte MUST be rejected at Axum DefaultBodyLimit with 413 Payload Too Large!
    let oversize = vec![0x5Au8; max_chunk + 1];
    let req_over = Request::builder()
        .method(Method::PUT)
        .uri(format!("/api/v1/projects/{puid}/uploads/{suid}/chunks/0"))
        .header(header::HOST, "127.0.0.1:8080")
        .header(header::ORIGIN, "http://127.0.0.1:8080")
        .header(header::COOKIE, &cookie)
        .header("x-csrf-token", &csrf)
        .body(Body::from(oversize))
        .unwrap();
    let resp_over = app.clone().oneshot(req_over).await.unwrap();
    assert_eq!(resp_over.status(), StatusCode::PAYLOAD_TOO_LARGE);

    // 2. Sending exact 4 MiB chunk MUST succeed (200 OK) and complete cleanly!
    let exact_chunk = vec![0xA5u8; max_chunk];
    let (st, info) = put_raw(
        &app,
        &format!("/api/v1/projects/{puid}/uploads/{suid}/chunks/0"),
        &cookie,
        &csrf,
        exact_chunk,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(info["missing_chunks"], json!([]));

    let (st, done, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/projects/{puid}/uploads/{suid}/complete"),
        Some(&cookie),
        Some(&csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(done["size_bytes"], max_chunk as i64);

    let _ = std::fs::remove_dir_all(&dir);
}

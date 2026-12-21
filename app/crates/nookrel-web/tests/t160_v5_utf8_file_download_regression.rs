//! T160 Attempt 5 Regression Suite (`DEF-T172-01`):
//! Verifies that downloading files with Chinese / non-ASCII or special-character filenames
//! (`200 OK`, `206 Partial Content`, and version download) never panics in `file_api.rs`,
//! emits valid RFC 6266 / RFC 5987 ASCII `Content-Disposition` with `filename*=UTF-8''...`,
//! and streams exact bytes.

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

async fn upload_single(
    app: &axum::Router,
    puid: &str,
    cookie: &str,
    csrf: &str,
    file_name: &str,
    mime: &str,
    data: &[u8],
) -> Value {
    let (st, init_v, _) = send_json(
        app,
        Method::POST,
        &format!("/api/v1/projects/{puid}/uploads"),
        Some(cookie),
        Some(csrf),
        Some(json!({
            "file_name": file_name,
            "declared_mime": mime,
            "total_size_bytes": data.len(),
            "chunk_size_bytes": data.len().max(1),
            "conflict_strategy": "new_version"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "init upload failed: {init_v}");
    let suid = init_v["session_uid"].as_str().unwrap();

    let put_req = Request::builder()
        .method(Method::PUT)
        .uri(format!("/api/v1/projects/{puid}/uploads/{suid}/chunks/0"))
        .header(header::HOST, "127.0.0.1:8080")
        .header(header::ORIGIN, "http://127.0.0.1:8080")
        .header(header::COOKIE, cookie)
        .header("x-csrf-token", csrf)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .body(Body::from(data.to_vec()))
        .unwrap();
    let put_resp = app.clone().oneshot(put_req).await.unwrap();
    assert_eq!(put_resp.status(), StatusCode::OK);

    let (st_done, done_v, _) = send_json(
        app,
        Method::POST,
        &format!("/api/v1/projects/{puid}/uploads/{suid}/complete"),
        Some(cookie),
        Some(csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(st_done, StatusCode::OK, "complete upload failed: {done_v}");
    done_v
}

#[tokio::test]
async fn t160_v5_chinese_and_special_filename_download_rfc5987_no_panic() {
    let dir = std::env::temp_dir().join(format!(
        "nk-t160v5-utf8-dl-{}",
        OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("t160v5.db");
    let pool = DbPool::open(&db_path, 2, 16).unwrap();
    let services = Arc::new(
        AppServices::new(pool.clone(), &dir, Some("init-t160v5"), false, None, None)
            .await
            .unwrap(),
    );
    let app = build_router_with_state(WebState {
        services: Some(services),
        ..WebState::default()
    });

    let (st, _, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-t160v5",
            "team_name": "T160v5 Team",
            "admin_username": "admin_v5",
            "admin_password": "AdminPassword123!"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st_login, login_v, cookies) = send_json(
        &app,
        Method::POST,
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({
            "identifier": "admin_v5",
            "password": "AdminPassword123!"
        })),
    )
    .await;
    assert_eq!(st_login, StatusCode::OK);
    let cookie = cookies
        .iter()
        .find_map(|c| c.split(';').next().map(str::to_owned))
        .unwrap();
    let csrf = login_v["csrf_token"].as_str().unwrap().to_owned();

    let (st_p, proj_v, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/projects",
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "name": "UTF8 Download Test" })),
    )
    .await;
    assert_eq!(st_p, StatusCode::CREATED);
    let puid = proj_v["project"]["project_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    // 1. Upload pure-Chinese filename with .md extension
    let zh_bytes = "星云微服务网关熔断策略与季度预算核销规范文档A12中文验收内容".as_bytes();
    let zh_up = upload_single(
        &app,
        &puid,
        &cookie,
        &csrf,
        "年度架构验收说明.md",
        "text/markdown",
        zh_bytes,
    )
    .await;
    let zh_fuid = zh_up["file_uid"].as_str().unwrap();

    // 2. Full download (200 OK) must NOT panic and must carry RFC 5987 Content-Disposition
    let dl_req = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/v1/projects/{puid}/files/{zh_fuid}/download"))
        .header(header::HOST, "127.0.0.1:8080")
        .header(header::COOKIE, &cookie)
        .body(Body::empty())
        .unwrap();
    let dl_resp = app.clone().oneshot(dl_req).await.unwrap();
    assert_eq!(dl_resp.status(), StatusCode::OK);
    let cd = dl_resp
        .headers()
        .get(header::CONTENT_DISPOSITION)
        .and_then(|v| v.to_str().ok())
        .expect("valid ASCII Content-Disposition header")
        .to_owned();
    assert!(
        cd.contains("attachment; filename=\"________.md\"")
            || cd.contains("attachment; filename=\"download.md\""),
        "unexpected ASCII fallback in Content-Disposition: {cd}"
    );
    assert!(
        cd.contains("filename*=UTF-8''%E5%B9%B4%E5%BA%A6%E6%9E%B6%E6%9E%84%E9%AA%8C%E6%94%B6%E8%AF%B4%E6%98%8E.md"),
        "missing RFC 5987 UTF-8 filename*: {cd}"
    );
    let body = axum::body::to_bytes(dl_resp.into_body(), 1024 * 1024)
        .await
        .unwrap();
    assert_eq!(body.as_ref(), zh_bytes);

    // 3. Range download (206 Partial Content) on Chinese filename
    let range_req = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/v1/projects/{puid}/files/{zh_fuid}/download"))
        .header(header::HOST, "127.0.0.1:8080")
        .header(header::COOKIE, &cookie)
        .header(header::RANGE, "bytes=0-11")
        .body(Body::empty())
        .unwrap();
    let range_resp = app.clone().oneshot(range_req).await.unwrap();
    assert_eq!(range_resp.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        range_resp
            .headers()
            .get(header::CONTENT_RANGE)
            .and_then(|v| v.to_str().ok()),
        Some(format!("bytes 0-11/{}", zh_bytes.len()).as_str())
    );
    let range_body = axum::body::to_bytes(range_resp.into_body(), 1024 * 1024)
        .await
        .unwrap();
    assert_eq!(range_body.as_ref(), &zh_bytes[..12]);

    // 4. Version download link for Chinese filename
    let (st_v, vers_v, _) = send_json(
        &app,
        Method::GET,
        &format!("/api/v1/projects/{puid}/files/{zh_fuid}/versions"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st_v, StatusCode::OK);
    let v_dl_path = vers_v["versions"][0]["download_path"].as_str().unwrap();
    let vdl_req = Request::builder()
        .method(Method::GET)
        .uri(v_dl_path)
        .header(header::HOST, "127.0.0.1:8080")
        .header(header::COOKIE, &cookie)
        .body(Body::empty())
        .unwrap();
    let vdl_resp = app.clone().oneshot(vdl_req).await.unwrap();
    assert_eq!(vdl_resp.status(), StatusCode::OK);
    let vdl_body = axum::body::to_bytes(vdl_resp.into_body(), 1024 * 1024)
        .await
        .unwrap();
    assert_eq!(vdl_body.as_ref(), zh_bytes);

    // 5. Special characters (quotes/semicolons/spaces) + non-ASCII without extension
    let sp_bytes = b"special filename bytes";
    let sp_up = upload_single(
        &app,
        &puid,
        &cookie,
        &csrf,
        "报表 \"Q4\"; final.txt",
        "text/plain",
        sp_bytes,
    )
    .await;
    let sp_fuid = sp_up["file_uid"].as_str().unwrap();
    let sp_req = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/v1/projects/{puid}/files/{sp_fuid}/download"))
        .header(header::HOST, "127.0.0.1:8080")
        .header(header::COOKIE, &cookie)
        .body(Body::empty())
        .unwrap();
    let sp_resp = app.clone().oneshot(sp_req).await.unwrap();
    assert_eq!(sp_resp.status(), StatusCode::OK);
    let sp_cd = sp_resp
        .headers()
        .get(header::CONTENT_DISPOSITION)
        .and_then(|v| v.to_str().ok())
        .unwrap();
    assert!(sp_cd.contains("filename*=UTF-8''"));
    assert!(!sp_cd.contains("\"Q4\""));

    let _ = std::fs::remove_dir_all(&dir);
}

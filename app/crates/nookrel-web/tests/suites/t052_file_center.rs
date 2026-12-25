//! Integration tests for T052: File center folders, move preserving task/comment
//! references, duplicate-name new version, delete impact preview, file comments,
//! and independent old-version download link authorization.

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
    name: &str,
    bytes: &[u8],
) -> Value {
    let (st, s, _) = send_json(
        app,
        Method::POST,
        &format!("/api/v1/projects/{puid}/uploads"),
        Some(cookie),
        Some(csrf),
        Some(json!({
            "file_name": name,
            "declared_mime": "text/plain",
            "total_size_bytes": bytes.len() as i64,
            "chunk_size_bytes": bytes.len().max(1) as i64
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let suid = s["session_uid"].as_str().unwrap();

    let req = Request::builder()
        .method(Method::PUT)
        .uri(format!("/api/v1/projects/{puid}/uploads/{suid}/chunks/0"))
        .header(header::HOST, "127.0.0.1:8080")
        .header(header::ORIGIN, "http://127.0.0.1:8080")
        .header(header::COOKIE, cookie)
        .header("x-csrf-token", csrf)
        .body(Body::from(bytes.to_vec()))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let (st, done, _) = send_json(
        app,
        Method::POST,
        &format!("/api/v1/projects/{puid}/uploads/{suid}/complete"),
        Some(cookie),
        Some(csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    done
}

fn ck(set_cookies: &[String]) -> String {
    set_cookies
        .iter()
        .find_map(|c| c.split(';').next().map(str::to_owned))
        .unwrap_or_default()
}

#[tokio::test]
async fn t052_folders_move_references_versions_impact_and_old_version_authz() {
    let dir = std::env::temp_dir().join(format!(
        "nk-t052-{}",
        OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let pool = DbPool::open(&dir.join("t052.db"), 2, 16).unwrap();
    let services = Arc::new(
        AppServices::new(pool.clone(), &dir, Some("init-t052"), false, None, None)
            .await
            .unwrap(),
    );
    let app = build_router_with_state(WebState {
        services: Some(services),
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
            "init_token": "init-t052",
            "team_name": "T052 Team",
            "admin_username": "admin52",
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
        Some(json!({ "identifier": "admin52", "password": "AdminPassword123!" })),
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
        Some(json!({ "username": "bob52", "password": "BobPassword123!" })),
    )
    .await;
    let bob_uid = bob["user_uid"].as_str().unwrap().to_owned();

    let (_, proj, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/projects",
        Some(&admin_ck),
        Some(&admin_csrf),
        Some(json!({ "name": "FileCenter Proj" })),
    )
    .await;
    let puid = proj["project"]["project_uid"].as_str().unwrap().to_owned();

    let (st, _, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/projects/{puid}/members"),
        Some(&admin_ck),
        Some(&admin_csrf),
        Some(json!({ "subject_kind": "human", "subject_uid": bob_uid, "role": "viewer" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (_, _, ckb) = send_json(
        &app,
        Method::POST,
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "bob52", "password": "BobPassword123!" })),
    )
    .await;
    let bob_ck = ck(&ckb);

    // 1. Upload spec.md v1 & v2 (duplicate name creates new version)
    let v1 = upload_single(&app, &puid, &admin_ck, &admin_csrf, "spec.md", b"# Spec v1").await;
    let v2 = upload_single(&app, &puid, &admin_ck, &admin_csrf, "spec.md", b"# Spec v2").await;
    let fuid = v1["file_uid"].as_str().unwrap().to_owned();
    let v1_uid = v1["version_uid"].as_str().unwrap().to_owned();
    assert_eq!(v2["file_uid"], fuid);
    assert_eq!(v2["version_no"], 2);

    // 2. Create task & comment, attach the SAME file to BOTH
    let (_, task, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/projects/{puid}/tasks"),
        Some(&admin_ck),
        Some(&admin_csrf),
        Some(json!({ "title": "Task With Attachment" })),
    )
    .await;
    let tuid = task["task_uid"].as_str().unwrap().to_owned();

    let (st, cmt, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/projects/{puid}/comments"),
        Some(&admin_ck),
        Some(&admin_csrf),
        Some(json!({ "resource_type": "task", "resource_uid": tuid, "body": "See attached spec" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let cuid = cmt["comment_uid"].as_str().unwrap().to_owned();

    for (ttype, target) in [("task", &tuid), ("comment", &cuid)] {
        let (st, _, _) = send_json(
            &app,
            Method::POST,
            &format!("/api/v1/projects/{puid}/files/{fuid}/references"),
            Some(&admin_ck),
            Some(&admin_csrf),
            Some(json!({ "target_type": ttype, "target_uid": target })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
    }

    // 3. Create folder & move file into it -> references on task AND comment remain valid!
    let (st, folder, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/projects/{puid}/folders"),
        Some(&admin_ck),
        Some(&admin_csrf),
        Some(json!({ "name": "Specs" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let fld_uid = folder["folder_uid"].as_str().unwrap().to_owned();

    let (st, _, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/projects/{puid}/files/{fuid}/move"),
        Some(&admin_ck),
        Some(&admin_csrf),
        Some(json!({ "target_folder_uid": fld_uid })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Verify file.upload and file.move activity entries are recorded (T046+ business activity audit)
    let (st, act, _) = send_json(
        &app,
        Method::GET,
        &format!("/api/v1/projects/{puid}/activity"),
        Some(&admin_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let actions: Vec<&str> = act["activities"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|a| a["action"].as_str())
        .collect();
    assert!(
        actions.contains(&"file.upload"),
        "missing file.upload in {actions:?}"
    );
    assert!(
        actions.contains(&"file.move"),
        "missing file.move in {actions:?}"
    );

    // Check task & comment attachments after move
    for (ttype, target) in [("task", &tuid), ("comment", &cuid)] {
        let (st, att, _) = send_json(
            &app,
            Method::GET,
            &format!("/api/v1/projects/{puid}/attachments?target_type={ttype}&target_uid={target}"),
            Some(&admin_ck),
            None,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(att["attachments"].as_array().unwrap().len(), 1);
        assert_eq!(att["attachments"][0]["file_uid"], fuid);
    }

    // 4. File comment
    let (st, _, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/projects/{puid}/comments"),
        Some(&admin_ck),
        Some(&admin_csrf),
        Some(json!({ "resource_type": "file", "resource_uid": fuid, "body": "File review note" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    // 5. Delete impact preview shows 2 versions, 2 references, 1 file comment
    let (st, impact, _) = send_json(
        &app,
        Method::GET,
        &format!("/api/v1/projects/{puid}/files/{fuid}/delete-impact"),
        Some(&admin_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(impact["version_count"], 2);
    assert_eq!(impact["reference_count"], 2);
    assert_eq!(impact["comment_count"], 1);

    // 6. Old version link: list versions -> bob (viewer) CAN download v1 -> revoke bob -> 404!
    let (st, vers, _) = send_json(
        &app,
        Method::GET,
        &format!("/api/v1/projects/{puid}/files/{fuid}/versions"),
        Some(&bob_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let v1_path = vers["versions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["version_uid"] == v1_uid)
        .unwrap()["download_path"]
        .as_str()
        .unwrap()
        .to_owned();

    let dl1 = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri(&v1_path)
                .header(header::HOST, "127.0.0.1:8080")
                .header(header::COOKIE, &bob_ck)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(dl1.status(), StatusCode::OK);
    let dl1_bytes = axum::body::to_bytes(dl1.into_body(), 1024).await.unwrap();
    assert_eq!(&dl1_bytes[..], b"# Spec v1");

    // Revoke bob -> old version link immediately returns 404!
    let (st, _, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/projects/{puid}/members/remove"),
        Some(&admin_ck),
        Some(&admin_csrf),
        Some(json!({ "subject_uid": bob_uid })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let dl2 = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri(&v1_path)
                .header(header::HOST, "127.0.0.1:8080")
                .header(header::COOKIE, &bob_ck)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(dl2.status(), StatusCode::NOT_FOUND);

    let _ = std::fs::remove_dir_all(&dir);
}

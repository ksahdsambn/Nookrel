//! Integration tests for T047: Personal workspace ("我自己") — today/overdue/due_soon,
//! own subtasks listed separately, counts matching lists, in-place completion, default_home,
//! mentions, recent visits, and revoked favorite invalidation.

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use nookrel_adapters::db::DbPool;
use nookrel_web::auth_api::AppServices;
use nookrel_web::{WebState, build_router_with_state};
use serde_json::{Value, json};
use std::sync::Arc;
use time::{Duration, OffsetDateTime};
use tower::ServiceExt;

async fn send_json(
    app: &axum::Router,
    method: Method,
    uri: &str,
    cookie: Option<&str>,
    csrf: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value, Vec<String>) {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, "127.0.0.1:8080")
        .header(header::ORIGIN, "http://127.0.0.1:8080");
    if let Some(c) = cookie {
        builder = builder.header(header::COOKIE, c);
    }
    if let Some(t) = csrf {
        builder = builder.header("x-csrf-token", t);
    }
    let req = if let Some(b) = body {
        builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(b.to_string()))
            .unwrap()
    } else {
        builder.body(Body::empty()).unwrap()
    };
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let cookies: Vec<String> = resp
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok().map(str::to_owned))
        .collect();
    let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let val: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, val, cookies)
}

fn extract_cookie(set_cookies: &[String]) -> String {
    set_cookies
        .iter()
        .find_map(|c| c.split(';').next().map(str::to_owned))
        .unwrap_or_default()
}

#[tokio::test]
async fn t047_mine_subtasks_counts_default_home_and_revoked_favorite() {
    let dir = std::env::temp_dir().join(format!(
        "nk-t047-{}",
        OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let _dir_guard = crate::test_support::TempDirGuard::from_existing(dir.clone());
    let db_path = dir.join("t047.db");
    let pool = DbPool::open(&db_path, 2, 16).unwrap();
    let services = Arc::new(
        AppServices::new(pool.clone(), &dir, Some("init-t047"), false, None, None)
            .await
            .unwrap(),
    );
    let state = WebState {
        services: Some(services),
        ..WebState::default()
    };
    let app = build_router_with_state(state);

    // 1. Setup root_admin
    let (st, _, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-t047",
            "team_name": "T047 Team",
            "admin_username": "admin47",
            "admin_password": "AdminPassword123!"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, login_a, ck_a) = send_json(
        &app,
        Method::POST,
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "admin47", "password": "AdminPassword123!" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let admin_cookie = extract_cookie(&ck_a);
    let admin_csrf = login_a["csrf_token"].as_str().unwrap().to_owned();

    // 2. Create member bob
    let (st, bob_created, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/auth/admin/users",
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({ "username": "bob47", "password": "BobPassword123!" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let bob_uid = bob_created["user_uid"].as_str().unwrap().to_owned();

    // 3. Create project and add bob as editor
    let (st, proj, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/projects",
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({ "name": "Mine Alpha", "timezone": "UTC" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let puid = proj["project"]["project_uid"].as_str().unwrap().to_owned();

    let (st, _, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/projects/{puid}/members"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({ "subject_kind": "human", "subject_uid": bob_uid, "role": "editor" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Login as bob
    let (st, login_b, ck_b) = send_json(
        &app,
        Method::POST,
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "bob47", "password": "BobPassword123!" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let bob_cookie = extract_cookie(&ck_b);
    let bob_csrf = login_b["csrf_token"].as_str().unwrap().to_owned();

    // Bob stars and visits the project
    let (st, _, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/projects/{puid}/personal"),
        Some(&bob_cookie),
        Some(&bob_csrf),
        Some(json!({ "starred": true, "record_visit": true })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Create today, overdue, due_soon tasks + 1 subtask assigned to bob
    let today = OffsetDateTime::now_utc().date();
    let ymd = |d: time::Date| format!("{:04}-{:02}-{:02}", d.year(), d.month() as u8, d.day());
    let today_s = ymd(today);
    let overdue_s = ymd(today - Duration::days(2));
    let soon_s = ymd(today + Duration::days(3));

    let (st, t_today, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/projects/{puid}/tasks"),
        Some(&bob_cookie),
        Some(&bob_csrf),
        Some(json!({ "title": "Today Top Task", "assignee_uid": bob_uid, "due_date": today_s })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let t_today_uid = t_today["task_uid"].as_str().unwrap().to_owned();

    let (st, _, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/projects/{puid}/tasks"),
        Some(&bob_cookie),
        Some(&bob_csrf),
        Some(json!({ "title": "Overdue Task", "assignee_uid": bob_uid, "due_date": overdue_s })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, _, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/projects/{puid}/tasks"),
        Some(&bob_cookie),
        Some(&bob_csrf),
        Some(json!({ "title": "Soon Task", "assignee_uid": bob_uid, "due_date": soon_s })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, _, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/projects/{puid}/tasks"),
        Some(&bob_cookie),
        Some(&bob_csrf),
        Some(json!({
            "title": "Bob Own Subtask",
            "parent_task_uid": t_today_uid,
            "assignee_uid": bob_uid,
            "due_date": today_s
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    // Admin mentions bob in a comment
    let (st, _, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/projects/{puid}/comments"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({
            "resource_type": "task",
            "resource_uid": t_today_uid,
            "body": "Please check @bob47"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    // Update bob's default_home to "mine"
    let (st, _, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/preferences",
        Some(&bob_cookie),
        Some(&bob_csrf),
        Some(json!({ "default_home": "mine" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Query GET /api/v1/mine
    let (st, mine, _) = send_json(
        &app,
        Method::GET,
        "/api/v1/mine",
        Some(&bob_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(mine["default_home"], "mine");
    assert_eq!(mine["counts"]["assigned_to_me"], 3);
    assert_eq!(mine["counts"]["my_subtasks"], 1);
    assert_eq!(mine["assigned_to_me"].as_array().unwrap().len(), 3);
    assert_eq!(mine["my_subtasks"].as_array().unwrap().len(), 1);
    assert_eq!(mine["my_subtasks"][0]["parent_task_uid"], t_today_uid);
    assert_eq!(mine["counts"]["today"], 2); // top task + subtask due today
    assert_eq!(mine["counts"]["overdue"], 1);
    assert_eq!(mine["counts"]["due_soon"], 1);
    assert_eq!(mine["counts"]["favorites_accessible"], 1);
    assert_eq!(mine["counts"]["favorites_invalid"], 0);
    assert_eq!(mine["counts"]["mentions"], 1);
    assert_eq!(mine["recent_visits"].as_array().unwrap().len(), 1);

    // Complete today task in-place
    let (st, _, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/projects/{puid}/tasks/{t_today_uid}/status"),
        Some(&bob_cookie),
        Some(&bob_csrf),
        Some(json!({ "status": "done", "expected_version": 1 })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, mine2, _) = send_json(
        &app,
        Method::GET,
        "/api/v1/mine",
        Some(&bob_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(mine2["counts"]["assigned_to_me"], 2);
    assert_eq!(mine2["counts"]["completed_by_me"], 1);

    // Admin revokes bob from project -> favorite becomes invalid & tasks/mentions vanish!
    let (st, _, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/projects/{puid}/members/remove"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({ "subject_uid": bob_uid })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, mine3, _) = send_json(
        &app,
        Method::GET,
        "/api/v1/mine",
        Some(&bob_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(mine3["counts"]["assigned_to_me"], 0);
    assert_eq!(mine3["counts"]["my_subtasks"], 0);
    assert_eq!(mine3["counts"]["mentions"], 0);
    assert_eq!(mine3["counts"]["favorites_accessible"], 0);
    assert_eq!(mine3["counts"]["favorites_invalid"], 1);
    assert_eq!(mine3["favorites"][0]["accessible"], false);
    assert_eq!(mine3["favorites"][0]["project_name"], ""); // zero title leak!
}

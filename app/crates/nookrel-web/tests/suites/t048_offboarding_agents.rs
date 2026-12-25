//! Integration tests for T048: Member offboarding/handover (preserving original
//! attribution), Agent owner transfer, pause/resume, and preventing project_admin
//! (non-root_admin) from issuing global Agent credentials.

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
async fn t048_offboarding_preserves_attribution_and_agent_governance() {
    let dir = std::env::temp_dir().join(format!(
        "nk-t048-{}",
        OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let _dir_guard = crate::test_support::TempDirGuard::from_existing(dir.clone());
    let db_path = dir.join("t048.db");
    let pool = DbPool::open(&db_path, 2, 16).unwrap();
    let services = Arc::new(
        AppServices::new(pool.clone(), &dir, Some("init-t048"), false, None, None)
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
            "init_token": "init-t048",
            "team_name": "T048 Team",
            "admin_username": "admin48",
            "admin_password": "AdminPassword123!"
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
        Some(json!({ "identifier": "admin48", "password": "AdminPassword123!" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let admin_cookie = extract_cookie(&cka);
    let admin_csrf = la["csrf_token"].as_str().unwrap().to_owned();

    // 2. Create departing user (bob) and recipient / project_admin (carol)
    let (st, bob, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/auth/admin/users",
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({ "username": "bob48", "password": "BobPassword123!" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let bob_uid = bob["user_uid"].as_str().unwrap().to_owned();

    let (st, carol, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/auth/admin/users",
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({ "username": "carol48", "password": "CarolPassword123!" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let carol_uid = carol["user_uid"].as_str().unwrap().to_owned();

    // 3. Create project, add bob as editor, carol as project_admin
    let (st, proj, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/projects",
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({ "name": "Handover Proj" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let puid = proj["project"]["project_uid"].as_str().unwrap().to_owned();

    for (uid, role) in [(&bob_uid, "editor"), (&carol_uid, "project_admin")] {
        let (st, _, _) = send_json(
            &app,
            Method::POST,
            &format!("/api/v1/projects/{puid}/members"),
            Some(&admin_cookie),
            Some(&admin_csrf),
            Some(json!({ "subject_kind": "human", "subject_uid": uid, "role": role })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
    }

    // Bob creates a task assigned to himself and posts a comment
    let (st, lb, ckb) = send_json(
        &app,
        Method::POST,
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "bob48", "password": "BobPassword123!" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let bob_cookie = extract_cookie(&ckb);
    let bob_csrf = lb["csrf_token"].as_str().unwrap().to_owned();

    let (st, task, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/projects/{puid}/tasks"),
        Some(&bob_cookie),
        Some(&bob_csrf),
        Some(json!({ "title": "Bob Open Task", "assignee_uid": bob_uid })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let task_uid = task["task_uid"].as_str().unwrap().to_owned();

    let (st, _, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/projects/{puid}/comments"),
        Some(&bob_cookie),
        Some(&bob_csrf),
        Some(json!({
            "resource_type": "task",
            "resource_uid": task_uid,
            "body": "Bob authored note"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    // 4. Root admin creates an Agent owned by Bob
    let (st, agent, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/agents",
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({
            "display_name": "ReleaseBot",
            "responsibility": "Release automation",
            "owner_user_uid": bob_uid,
            "rest_enabled": true,
            "mcp_enabled": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let agent_uid = agent["agent_uid"].as_str().unwrap().to_owned();

    // 5. Offboarding preview for Bob shows open task, project membership, and owned Agent
    let (st, prev, _) = send_json(
        &app,
        Method::GET,
        &format!("/api/v1/admin/members/{bob_uid}/offboarding-preview"),
        Some(&admin_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(prev["open_tasks"].as_array().unwrap().len(), 1);
    assert_eq!(prev["project_memberships"].as_array().unwrap().len(), 1);
    assert_eq!(prev["owned_agents"].as_array().unwrap().len(), 1);

    // 6. Execute handover from Bob -> Carol and disable Bob
    let (st, ho, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/admin/members/{bob_uid}/handover"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({ "handover_to_user_uid": carol_uid, "disable_member": true })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(ho["tasks_transferred"], 1);
    assert_eq!(ho["agents_transferred"], 1);
    assert_eq!(ho["member_disabled"], true);

    // Verify task is now assigned to Carol, while original created_by_uid & comment author remain Bob!
    let (st, task_after, _) = send_json(
        &app,
        Method::GET,
        &format!("/api/v1/projects/{puid}/tasks/{task_uid}"),
        Some(&admin_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(task_after["assignee_uid"], carol_uid);
    assert_eq!(task_after["created_by_uid"], bob_uid);

    let (st, comments_after, _) = send_json(
        &app,
        Method::GET,
        &format!("/api/v1/projects/{puid}/comments?resource_type=task&resource_uid={task_uid}"),
        Some(&admin_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(comments_after["comments"][0]["author_uid"], bob_uid);

    // 7. Transferred Agent is paused pending service-identity reconfirmation (T146 / PRD 11.2#3c);
    //    naive status="active" MUST be blocked (409) until explicit reconfirmation, after which
    //    pause & resume work normally.
    let (st, blocked_resume, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/agents/{agent_uid}/status"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({ "status": "active" })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(
        blocked_resume["code"],
        "SERVICE_IDENTITY_RECONFIRM_REQUIRED"
    );

    let (st, reconfirmed, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/agents/{agent_uid}/reconfirm-service-identity"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(reconfirmed["status"], "active");
    assert_eq!(reconfirmed["needs_owner_reconfirmation"], false);

    let (st, paused, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/agents/{agent_uid}/status"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({ "status": "paused" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(paused["status"], "paused");

    let (st, resumed, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/agents/{agent_uid}/status"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({ "status": "active" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(resumed["status"], "active");

    // 8. Carol (project_admin, NOT root_admin) CANNOT issue global Agent credentials -> 403!
    let (st, lc, ckc) = send_json(
        &app,
        Method::POST,
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "carol48", "password": "CarolPassword123!" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let carol_cookie = extract_cookie(&ckc);
    let carol_csrf = lc["csrf_token"].as_str().unwrap().to_owned();

    let (st, _, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/agents/{agent_uid}/credentials"),
        Some(&carol_cookie),
        Some(&carol_csrf),
        Some(json!({ "label": "illegal" })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Root admin CAN issue credential
    let (st, cred, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/agents/{agent_uid}/credentials"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({ "label": "ci-token" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert!(cred["raw_token"].as_str().unwrap().starts_with("nk_live_"));
}

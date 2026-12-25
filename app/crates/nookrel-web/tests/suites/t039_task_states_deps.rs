//! T039 integration tests: 4 task statuses, blocked reason + next step & unblock restore,
//! reopen, independent cancel flag (preserves status, excludes from reminders, re-checks
//! assignee & due date on restore), and predecessor dependencies (cycle rejection + warning).

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use nookrel_adapters::db::DbPool;
use nookrel_web::auth_api::AppServices;
use nookrel_web::{WebState, build_router_with_state};
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;

async fn setup_app() -> (
    crate::test_support::TempDirGuard,
    axum::Router,
    Arc<AppServices>,
) {
    let dir = std::env::temp_dir().join(format!(
        "nookrel-t039-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let pool = DbPool::open(&dir.join("t039.db"), 2, 32).unwrap();
    let svc = Arc::new(
        AppServices::new(
            pool,
            dir.join("state"),
            Some("t039-init-token"),
            false,
            Some("http://localhost".to_owned()),
            None,
        )
        .await
        .unwrap(),
    );
    let app = build_router_with_state(WebState {
        services: Some(svc.clone()),
        ..WebState::default()
    });
    (
        crate::test_support::TempDirGuard::from_existing(dir),
        app,
        svc,
    )
}

async fn json_resp(app: &axum::Router, req: Request<Body>) -> (StatusCode, Value, Option<String>) {
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let set_cookie = resp
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find_map(|s| s.split(';').next().map(str::to_owned));
    let bytes = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
    let body: Value = serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({}));
    (status, body, set_cookie)
}

fn post_json(uri: &str, cookie: Option<&str>, csrf: Option<&str>, body: Value) -> Request<Body> {
    let mut b = Request::builder()
        .method("POST")
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ORIGIN, "http://localhost");
    if let Some(c) = cookie {
        b = b.header(header::COOKIE, c);
    }
    if let Some(t) = csrf {
        b = b.header("x-csrf-token", t);
    }
    b.body(Body::from(body.to_string())).unwrap()
}

fn get_req(uri: &str, cookie: &str) -> Request<Body> {
    Request::builder()
        .method("GET")
        .uri(uri)
        .header(header::COOKIE, cookie)
        .body(Body::empty())
        .unwrap()
}

#[tokio::test]
async fn t039_states_block_unblock_cancel_restore_reminders_and_dependency_cycles() {
    let (_dir, app, _svc) = setup_app().await;

    // 1. Setup owner & login
    let (s0, _, _) = json_resp(
        &app,
        post_json(
            "/api/v1/auth/setup",
            None,
            None,
            json!({
                "init_token": "t039-init-token",
                "team_name": "States Team",
                "admin_username": "alice",
                "admin_password": "StrongPassword!123"
            }),
        ),
    )
    .await;
    assert_eq!(s0, StatusCode::CREATED);

    let (_, ob, oc) = json_resp(
        &app,
        post_json(
            "/api/v1/auth/login",
            None,
            None,
            json!({ "identifier": "alice", "password": "StrongPassword!123" }),
        ),
    )
    .await;
    let cookie = oc.unwrap();
    let csrf = ob["csrf_token"].as_str().unwrap().to_owned();

    // Create member bob
    let (sb, _, _) = json_resp(
        &app,
        post_json(
            "/api/v1/auth/admin/users",
            Some(&cookie),
            Some(&csrf),
            json!({ "username": "bob", "password": "TempPassword!123" }),
        ),
    )
    .await;
    assert_eq!(sb, StatusCode::CREATED);
    let (_, bob_login, _) = json_resp(
        &app,
        post_json(
            "/api/v1/auth/login",
            None,
            None,
            json!({ "identifier": "bob", "password": "TempPassword!123" }),
        ),
    )
    .await;
    let bob_uid = bob_login["user"]["user_uid"].as_str().unwrap().to_owned();

    // Create project & add bob
    let (_, pbody, _) = json_resp(
        &app,
        post_json(
            "/api/v1/projects",
            Some(&cookie),
            Some(&csrf),
            json!({ "name": "T039 Project" }),
        ),
    )
    .await;
    let puid = pbody["project"]["project_uid"].as_str().unwrap().to_owned();

    let (sm, _, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/members"),
            Some(&cookie),
            Some(&csrf),
            json!({ "subject_uid": bob_uid, "subject_kind": "human", "role": "editor" }),
        ),
    )
    .await;
    assert_eq!(sm, StatusCode::OK);

    // 2. Create tasks A, B, C
    let (_, ta, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/tasks"),
            Some(&cookie),
            Some(&csrf),
            json!({ "title": "Task A", "assignee_uid": bob_uid, "due_date": "2026-12-10" }),
        ),
    )
    .await;
    let ta_uid = ta["task_uid"].as_str().unwrap().to_owned();

    let (_, tb, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/tasks"),
            Some(&cookie),
            Some(&csrf),
            json!({ "title": "Task B", "due_date": "2026-12-15" }),
        ),
    )
    .await;
    let tb_uid = tb["task_uid"].as_str().unwrap().to_owned();

    let (_, tc, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/tasks"),
            Some(&cookie),
            Some(&csrf),
            json!({ "title": "Task C" }),
        ),
    )
    .await;
    let tc_uid = tc["task_uid"].as_str().unwrap().to_owned();

    // 3. Dependencies: B depends on A, C depends on B -> B has incomplete predecessor A
    let (sd1, tb_dep, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/tasks/{tb_uid}/dependencies"),
            Some(&cookie),
            Some(&csrf),
            json!({ "depends_on_task_uid": ta_uid }),
        ),
    )
    .await;
    assert_eq!(sd1, StatusCode::OK);
    assert_eq!(tb_dep["has_incomplete_predecessors"], true);
    assert_eq!(tb_dep["incomplete_predecessor_uids"], json!([ta_uid]));

    let (sd2, _, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/tasks/{tc_uid}/dependencies"),
            Some(&cookie),
            Some(&csrf),
            json!({ "depends_on_task_uid": tb_uid }),
        ),
    )
    .await;
    assert_eq!(sd2, StatusCode::OK);

    // Self-cycle & 3-node cycle A -> C -> B -> A MUST be rejected
    let (sc1, bc1, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/tasks/{ta_uid}/dependencies"),
            Some(&cookie),
            Some(&csrf),
            json!({ "depends_on_task_uid": ta_uid }),
        ),
    )
    .await;
    assert_eq!(sc1, StatusCode::BAD_REQUEST);
    assert_eq!(bc1["code"], "DEPENDENCY_CYCLE");

    let (sc2, bc2, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/tasks/{ta_uid}/dependencies"),
            Some(&cookie),
            Some(&csrf),
            json!({ "depends_on_task_uid": tc_uid }),
        ),
    )
    .await;
    assert_eq!(sc2, StatusCode::BAD_REQUEST);
    assert_eq!(bc2["code"], "DEPENDENCY_CYCLE");

    // 4. Status transitions on A: todo -> in_progress -> blocked (missing reason rejected) -> blocked (valid) -> unblock (restores in_progress) -> done -> reopen (todo)
    let (st_ip, a_ip, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/tasks/{ta_uid}/status"),
            Some(&cookie),
            Some(&csrf),
            json!({ "status": "in_progress" }),
        ),
    )
    .await;
    assert_eq!(st_ip, StatusCode::OK);
    assert_eq!(a_ip["status"], "in_progress");

    // Missing reason or next step -> rejected
    let (st_blk_bad, b_blk_bad, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/tasks/{ta_uid}/status"),
            Some(&cookie),
            Some(&csrf),
            json!({ "status": "blocked", "blocked_reason": "Waiting on spec" }),
        ),
    )
    .await;
    assert_eq!(st_blk_bad, StatusCode::BAD_REQUEST);
    assert_eq!(b_blk_bad["code"], "BLOCKED_REASON_REQUIRED");

    // Valid block
    let (st_blk, a_blk, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/tasks/{ta_uid}/status"),
            Some(&cookie),
            Some(&csrf),
            json!({
                "status": "blocked",
                "blocked_reason": "Waiting on upstream schema",
                "blocked_next_step": "Review schema draft with team"
            }),
        ),
    )
    .await;
    assert_eq!(st_blk, StatusCode::OK);
    assert_eq!(a_blk["status"], "blocked");
    assert_eq!(a_blk["prior_status"], "in_progress");
    assert_eq!(a_blk["blocked_reason"], "Waiting on upstream schema");
    assert_eq!(a_blk["blocked_next_step"], "Review schema draft with team");

    // Unblock restores prior_status = in_progress
    let (st_unb, a_unb, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/tasks/{ta_uid}/status"),
            Some(&cookie),
            Some(&csrf),
            json!({ "status": "unblock" }),
        ),
    )
    .await;
    assert_eq!(st_unb, StatusCode::OK);
    assert_eq!(a_unb["status"], "in_progress");
    assert!(a_unb["prior_status"].is_null());

    // Mark A done -> B's incomplete predecessor warning clears!
    let (st_dn, a_dn, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/tasks/{ta_uid}/status"),
            Some(&cookie),
            Some(&csrf),
            json!({ "status": "done" }),
        ),
    )
    .await;
    assert_eq!(st_dn, StatusCode::OK);
    assert_eq!(a_dn["status"], "done");

    let (_, tb_after, _) = json_resp(
        &app,
        get_req(&format!("/api/v1/projects/{puid}/tasks/{tb_uid}"), &cookie),
    )
    .await;
    assert_eq!(tb_after["has_incomplete_predecessors"], false);

    // Reopen A -> returns to todo
    let (st_re, a_re, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/tasks/{ta_uid}/status"),
            Some(&cookie),
            Some(&csrf),
            json!({ "status": "reopen" }),
        ),
    )
    .await;
    assert_eq!(st_re, StatusCode::OK);
    assert_eq!(a_re["status"], "todo");

    // Move A to in_progress, then cancel it -> preserves status=in_progress, excludes from reminders!
    let (_, _, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/tasks/{ta_uid}/status"),
            Some(&cookie),
            Some(&csrf),
            json!({ "status": "in_progress" }),
        ),
    )
    .await;
    let (_, rem_before, _) = json_resp(
        &app,
        get_req(
            &format!("/api/v1/projects/{puid}/tasks/reminders?through=2026-12-20"),
            &cookie,
        ),
    )
    .await;
    assert_eq!(rem_before["tasks"].as_array().unwrap().len(), 2);

    let (st_can, a_can, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/tasks/{ta_uid}/cancel"),
            Some(&cookie),
            Some(&csrf),
            json!({}),
        ),
    )
    .await;
    assert_eq!(st_can, StatusCode::OK);
    assert_eq!(a_can["is_cancelled"], true);
    assert_eq!(a_can["status"], "in_progress");

    // Reminders MUST now exclude cancelled task A!
    let (_, rem_after, _) = json_resp(
        &app,
        get_req(
            &format!("/api/v1/projects/{puid}/tasks/reminders?through=2026-12-20"),
            &cookie,
        ),
    )
    .await;
    let rem_tasks = rem_after["tasks"].as_array().unwrap();
    assert_eq!(rem_tasks.len(), 1);
    assert_eq!(rem_tasks[0]["task_uid"], tb_uid);

    // 5. Remove bob from project, then restore A on 2026-12-14 (after due_date 2026-12-10)
    // -> restore MUST clear invalid assignee AND warn overdue!
    let (srm, _, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/members/remove"),
            Some(&cookie),
            Some(&csrf),
            json!({ "subject_uid": bob_uid }),
        ),
    )
    .await;
    assert_eq!(srm, StatusCode::OK);

    let (st_res, a_res, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/tasks/{ta_uid}/restore"),
            Some(&cookie),
            Some(&csrf),
            json!({ "today_date": "2026-12-14" }),
        ),
    )
    .await;
    assert_eq!(st_res, StatusCode::OK, "restore failed: {a_res}");
    assert_eq!(a_res["task"]["is_cancelled"], false);
    assert_eq!(a_res["task"]["status"], "in_progress");
    assert_eq!(a_res["assignee_cleared"], true);
    assert!(a_res["task"]["assignee_uid"].is_null());
    assert_eq!(a_res["due_date_overdue"], true);
}

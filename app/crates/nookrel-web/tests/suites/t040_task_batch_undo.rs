//! T040 integration tests: batch assign, reschedule, add_tag, move_list, complete,
//! and conflict-aware batch undo (only non-conflicting items restored; source/target list counts exact).

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use nookrel_adapters::db::DbPool;
use nookrel_web::auth_api::AppServices;
use nookrel_web::{WebState, build_router_with_state};
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;

async fn setup_app() -> (crate::test_support::TempDirGuard, axum::Router) {
    let dir = std::env::temp_dir().join(format!(
        "nookrel-t040-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let pool = DbPool::open(&dir.join("t040.db"), 2, 32).unwrap();
    let svc = Arc::new(
        AppServices::new(
            pool,
            dir.join("state"),
            Some("t040-init-token"),
            false,
            Some("http://localhost".to_owned()),
            None,
        )
        .await
        .unwrap(),
    );
    let app = build_router_with_state(WebState {
        services: Some(svc),
        ..WebState::default()
    });
    (crate::test_support::TempDirGuard::from_existing(dir), app)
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
async fn t040_batch_ops_and_conflict_aware_undo_preserve_manual_edits_and_list_counts() {
    let (_dir, app) = setup_app().await;

    let (s0, _, _) = json_resp(
        &app,
        post_json(
            "/api/v1/auth/setup",
            None,
            None,
            json!({
                "init_token": "t040-init-token",
                "team_name": "Batch Team",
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
    let alice_uid = ob["user"]["user_uid"].as_str().unwrap().to_owned();

    let (_, pbody, _) = json_resp(
        &app,
        post_json(
            "/api/v1/projects",
            Some(&cookie),
            Some(&csrf),
            json!({ "name": "T040 Project" }),
        ),
    )
    .await;
    let puid = pbody["project"]["project_uid"].as_str().unwrap().to_owned();

    // Create List A and List B
    let (_, la, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/task-lists"),
            Some(&cookie),
            Some(&csrf),
            json!({ "name": "List A" }),
        ),
    )
    .await;
    let la_uid = la["list_uid"].as_str().unwrap().to_owned();

    let (_, lb, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/task-lists"),
            Some(&cookie),
            Some(&csrf),
            json!({ "name": "List B" }),
        ),
    )
    .await;
    let lb_uid = lb["list_uid"].as_str().unwrap().to_owned();

    // Create 3 tasks in List A
    let mut tids = Vec::new();
    for name in ["T1", "T2", "T3"] {
        let (_, tb, _) = json_resp(
            &app,
            post_json(
                &format!("/api/v1/projects/{puid}/tasks"),
                Some(&cookie),
                Some(&csrf),
                json!({ "title": name, "list_uid": la_uid }),
            ),
        )
        .await;
        tids.push(tb["task_uid"].as_str().unwrap().to_owned());
    }

    // 1. Batch move all 3 from List A -> List B
    let (sb_mv, mv_res, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/tasks/batch"),
            Some(&cookie),
            Some(&csrf),
            json!({
                "task_uids": tids,
                "op": "move_list",
                "list_uid": lb_uid
            }),
        ),
    )
    .await;
    assert_eq!(sb_mv, StatusCode::OK, "batch move failed: {mv_res}");
    assert_eq!(mv_res["updated_count"], 3);
    let move_batch_uid = mv_res["batch_uid"].as_str().unwrap().to_owned();

    // Verify counts: List A = 0, List B = 3
    let (_, ws1, _) = json_resp(
        &app,
        get_req(&format!("/api/v1/projects/{puid}/tasks/workspace"), &cookie),
    )
    .await;
    let tasks1 = ws1["tasks"].as_array().unwrap();
    assert_eq!(tasks1.iter().filter(|t| t["list_uid"] == la_uid).count(), 0);
    assert_eq!(tasks1.iter().filter(|t| t["list_uid"] == lb_uid).count(), 3);

    // 2. Manually edit T2 (creating a conflict for T2!)
    let (se, _, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/tasks/{}", tids[1]),
            Some(&cookie),
            Some(&csrf),
            json!({ "title": "T2 manually edited" }),
        ),
    )
    .await;
    assert_eq!(se, StatusCode::OK);

    // 3. Undo batch move -> T1 and T3 return to List A; T2 stays in List B with manual edit!
    let (su, undo_res, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/tasks/batch/{move_batch_uid}/undo"),
            Some(&cookie),
            Some(&csrf),
            json!({}),
        ),
    )
    .await;
    assert_eq!(su, StatusCode::OK, "undo failed: {undo_res}");
    assert_eq!(undo_res["restored_count"], 2);
    assert_eq!(undo_res["conflicted_count"], 1);
    assert_eq!(undo_res["conflicted_task_uids"], json!([tids[1]]));

    // Verify exact list counts: List A = 2 (T1, T3), List B = 1 (T2)
    let (_, ws2, _) = json_resp(
        &app,
        get_req(&format!("/api/v1/projects/{puid}/tasks/workspace"), &cookie),
    )
    .await;
    let tasks2 = ws2["tasks"].as_array().unwrap();
    assert_eq!(tasks2.iter().filter(|t| t["list_uid"] == la_uid).count(), 2);
    assert_eq!(tasks2.iter().filter(|t| t["list_uid"] == lb_uid).count(), 1);
    let t2_after = tasks2.iter().find(|t| t["task_uid"] == tids[1]).unwrap();
    assert_eq!(t2_after["title"], "T2 manually edited");
    assert_eq!(t2_after["list_uid"], lb_uid);

    // 4. Verify batch assign, reschedule, add_tag, complete & undo
    for (op, extra) in [
        ("assign", json!({ "assignee_uid": alice_uid })),
        ("reschedule", json!({ "due_date": "2026-12-25" })),
        ("add_tag", json!({ "tag_name": "batch-tag" })),
        ("complete", json!({})),
    ] {
        let mut payload = json!({ "task_uids": [tids[0], tids[2]], "op": op });
        if let Some(obj) = extra.as_object() {
            for (k, v) in obj {
                payload[k] = v.clone();
            }
        }
        let (st, res, _) = json_resp(
            &app,
            post_json(
                &format!("/api/v1/projects/{puid}/tasks/batch"),
                Some(&cookie),
                Some(&csrf),
                payload,
            ),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "batch {op} failed: {res}");
        assert_eq!(res["updated_count"], 2);
    }

    let (_, t1_done, _) = json_resp(
        &app,
        get_req(
            &format!("/api/v1/projects/{puid}/tasks/{}", tids[0]),
            &cookie,
        ),
    )
    .await;
    assert_eq!(t1_done["assignee_uid"], alice_uid);
    assert_eq!(t1_done["due_date"], "2026-12-25");
    assert_eq!(t1_done["status"], "done");
    assert!(
        t1_done["tags"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tg| tg["name"] == "batch-tag")
    );
}

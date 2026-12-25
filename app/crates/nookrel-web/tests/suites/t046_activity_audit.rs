//! T046 integration tests: global & project activity feed (reverse chronological,
//! batch with success + failed items shown ONCE with expandable details, project/actor/action/date filters,
//! version traceability) and separate root_admin-only Security Audit UI (403 for members, cross-project isolation).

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
        "nookrel-t046-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let pool = DbPool::open(&dir.join("t046.db"), 2, 32).unwrap();
    let svc = Arc::new(
        AppServices::new(
            pool,
            dir.join("state"),
            Some("t046-init-token"),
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
async fn t046_activity_reverse_order_single_batch_expansion_and_audit_isolation() {
    let (_dir, app) = setup_app().await;

    // 1. Setup root_admin (alice) and regular member (bob)
    let (s0, _, _) = json_resp(
        &app,
        post_json(
            "/api/v1/auth/setup",
            None,
            None,
            json!({
                "init_token": "t046-init-token",
                "team_name": "Activity Team",
                "admin_username": "alice",
                "admin_password": "StrongPassword!123"
            }),
        ),
    )
    .await;
    assert_eq!(s0, StatusCode::CREATED);

    let (_, ab, ac) = json_resp(
        &app,
        post_json(
            "/api/v1/auth/login",
            None,
            None,
            json!({ "identifier": "alice", "password": "StrongPassword!123" }),
        ),
    )
    .await;
    let alice_cookie = ac.unwrap();
    let alice_csrf = ab["csrf_token"].as_str().unwrap().to_owned();

    let (sb, _, _) = json_resp(
        &app,
        post_json(
            "/api/v1/auth/admin/users",
            Some(&alice_cookie),
            Some(&alice_csrf),
            json!({ "username": "bob", "password": "BobPass!2026" }),
        ),
    )
    .await;
    assert_eq!(sb, StatusCode::CREATED);
    let (_, bb, bc) = json_resp(
        &app,
        post_json(
            "/api/v1/auth/login",
            None,
            None,
            json!({ "identifier": "bob", "password": "BobPass!2026" }),
        ),
    )
    .await;
    let bob_uid = bb["user"]["user_uid"].as_str().unwrap().to_owned();
    let bob_cookie = bc.unwrap();

    // Create P1 (bob is member) and P2 (alice only — bob MUST NOT see P2 events!)
    let (_, p1, _) = json_resp(
        &app,
        post_json(
            "/api/v1/projects",
            Some(&alice_cookie),
            Some(&alice_csrf),
            json!({ "name": "Shared P1" }),
        ),
    )
    .await;
    let p1_uid = p1["project"]["project_uid"].as_str().unwrap().to_owned();
    let _ = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{p1_uid}/members"),
            Some(&alice_cookie),
            Some(&alice_csrf),
            json!({ "subject_uid": bob_uid, "subject_kind": "human", "role": "editor" }),
        ),
    )
    .await;

    let (_, p2, _) = json_resp(
        &app,
        post_json(
            "/api/v1/projects",
            Some(&alice_cookie),
            Some(&alice_csrf),
            json!({ "name": "Secret P2" }),
        ),
    )
    .await;
    let p2_uid = p2["project"]["project_uid"].as_str().unwrap().to_owned();

    // Create tasks in P1 & P2
    let (_, t1, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{p1_uid}/tasks"),
            Some(&alice_cookie),
            Some(&alice_csrf),
            json!({ "title": "P1 Task 1" }),
        ),
    )
    .await;
    let t1_uid = t1["task_uid"].as_str().unwrap().to_owned();

    let (_, _, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{p2_uid}/tasks"),
            Some(&alice_cookie),
            Some(&alice_csrf),
            json!({ "title": "P2 Secret Task" }),
        ),
    )
    .await;

    // 2. Batch complete in P1 with 1 valid task + 1 nonexistent task -> mixed success(1) & failed(1) shown ONCE!
    let (sbat, bat, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{p1_uid}/tasks/batch"),
            Some(&alice_cookie),
            Some(&alice_csrf),
            json!({
                "task_uids": [t1_uid, "tsk_missing_item"],
                "op": "complete"
            }),
        ),
    )
    .await;
    assert_eq!(sbat, StatusCode::OK);
    let batch_uid = bat["batch_uid"].as_str().unwrap().to_owned();

    // 3. Alice's global activity: reverse chronological (batch entry first!), batch shown ONCE with success=1, failed=1, 2 items!
    let (sa, act_alice, _) = json_resp(&app, get_req("/api/v1/activity", &alice_cookie)).await;
    assert_eq!(sa, StatusCode::OK);
    let list_a = act_alice["activities"].as_array().unwrap();
    assert_eq!(list_a.len(), 3);
    assert_eq!(list_a[0]["action"], "task.batch_updated");
    assert_eq!(list_a[0]["batch_uid"], batch_uid);
    assert_eq!(list_a[0]["batch_success_count"], 1);
    assert_eq!(list_a[0]["batch_failed_count"], 1);
    assert_eq!(list_a[0]["batch_items"].as_array().unwrap().len(), 2);
    assert_eq!(list_a[0]["channel"], "web");
    assert_eq!(list_a[0]["actor_kind"], "human");

    // Action filter works
    let (_, act_filtered, _) = json_resp(
        &app,
        get_req("/api/v1/activity?action=task.batch_updated", &alice_cookie),
    )
    .await;
    assert_eq!(act_filtered["activities"].as_array().unwrap().len(), 1);

    // 4. Bob's global activity: sees ONLY P1 events (2 entries), ZERO P2 events!
    let (_, act_bob, _) = json_resp(&app, get_req("/api/v1/activity", &bob_cookie)).await;
    let list_b = act_bob["activities"].as_array().unwrap();
    assert_eq!(list_b.len(), 2);
    assert!(list_b.iter().all(|e| e["project_uid"] == p1_uid));

    // Bob querying P2 activity directly -> 404!
    let (sp2, _, _) = json_resp(
        &app,
        get_req(&format!("/api/v1/projects/{p2_uid}/activity"), &bob_cookie),
    )
    .await;
    assert_eq!(sp2, StatusCode::NOT_FOUND);

    // 5. Security Audit: root_admin (Alice) gets 200 with logs; regular member (Bob) gets 403!
    let (sau_a, aud_a, _) = json_resp(&app, get_req("/api/v1/security/audit", &alice_cookie)).await;
    assert_eq!(sau_a, StatusCode::OK);
    assert!(!aud_a["audit_logs"].as_array().unwrap().is_empty());

    let (sau_b, _, _) = json_resp(&app, get_req("/api/v1/security/audit", &bob_cookie)).await;
    assert_eq!(sau_b, StatusCode::FORBIDDEN);
}

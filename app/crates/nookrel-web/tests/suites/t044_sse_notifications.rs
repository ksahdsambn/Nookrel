//! T044 integration tests: Axum SSE shared stream (cursor resume, expired cursor resync,
//! slow-consumer lag resync, proxy headers, revocation stop, zero cross-project leak),
//! and notifications (assign/mention/reply/takeover/cancel/due_reminder, aggregation,
//! single & batch read, mute suppresses email, cancelled tasks get zero due reminders).

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::notifications::{EVENT_HUB_CAPACITY, MAX_CURSOR_GAP, ReplayOutcome};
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
        "nookrel-t044-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let pool = DbPool::open(&dir.join("t044.db"), 2, 32).unwrap();
    let svc = Arc::new(
        AppServices::new(
            pool,
            dir.join("state"),
            Some("t044-init-token"),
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
async fn t044_sse_cursor_resync_lag_revocation_and_notifications_lifecycle() {
    let (_dir, app, svc) = setup_app().await;

    // 1. Setup alice (owner), bob (project editor), dave (outsider)
    let (s0, _, _) = json_resp(
        &app,
        post_json(
            "/api/v1/auth/setup",
            None,
            None,
            json!({
                "init_token": "t044-init-token",
                "team_name": "SSE Team",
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

    let make_user = async |u: &str| -> (String, String, String) {
        let (sc, _, _) = json_resp(
            &app,
            post_json(
                "/api/v1/auth/admin/users",
                Some(&alice_cookie),
                Some(&alice_csrf),
                json!({ "username": u, "password": "UserPass!2026" }),
            ),
        )
        .await;
        assert_eq!(sc, StatusCode::CREATED);
        let (_, lb, lc) = json_resp(
            &app,
            post_json(
                "/api/v1/auth/login",
                None,
                None,
                json!({ "identifier": u, "password": "UserPass!2026" }),
            ),
        )
        .await;
        (
            lb["user"]["user_uid"].as_str().unwrap().to_owned(),
            lc.unwrap(),
            lb["csrf_token"].as_str().unwrap().to_owned(),
        )
    };
    let (bob_uid, bob_cookie, bob_csrf) = make_user("bob").await;
    let (_dave_uid, dave_cookie, _dave_csrf) = make_user("dave").await;

    let (_, pbody, _) = json_resp(
        &app,
        post_json(
            "/api/v1/projects",
            Some(&alice_cookie),
            Some(&alice_csrf),
            json!({ "name": "T044 Project" }),
        ),
    )
    .await;
    let puid = pbody["project"]["project_uid"].as_str().unwrap().to_owned();
    let (sm, _, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/members"),
            Some(&alice_cookie),
            Some(&alice_csrf),
            json!({ "subject_uid": bob_uid, "subject_kind": "human", "role": "editor" }),
        ),
    )
    .await;
    assert_eq!(sm, StatusCode::OK);

    // 2. Enable email_enabled=true, muted=false for Bob -> assign triggers 1 email!
    let (sp1, _, _) = json_resp(
        &app,
        post_json(
            "/api/v1/notifications/prefs",
            Some(&bob_cookie),
            Some(&bob_csrf),
            json!({ "muted": false, "email_enabled": true }),
        ),
    )
    .await;
    assert_eq!(sp1, StatusCode::OK);

    let cursor_before = svc.notifications.latest_seq().await.unwrap();

    // Assign task to Bob (with due_date) -> triggers 'assign' notification & 1 queued email
    let (_, t1, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/tasks"),
            Some(&alice_cookie),
            Some(&alice_csrf),
            json!({ "title": "Notify Task 1", "assignee_uid": bob_uid, "due_date": "2026-12-10" }),
        ),
    )
    .await;
    let t1_uid = t1["task_uid"].as_str().unwrap().to_owned();
    assert_eq!(
        svc.notifications
            .count_queued_emails(&bob_uid)
            .await
            .unwrap(),
        1
    );

    // Mute Bob (muted=true, email_enabled=true) -> subsequent notifications MUST NOT send email!
    let (sp2, _, _) = json_resp(
        &app,
        post_json(
            "/api/v1/notifications/prefs",
            Some(&bob_cookie),
            Some(&bob_csrf),
            json!({ "muted": true, "email_enabled": true }),
        ),
    )
    .await;
    assert_eq!(sp2, StatusCode::OK);

    // Trigger TWO @bob mentions on the same task -> aggregated into 1 unread notification with aggregate_count=2, ZERO extra emails!
    let (_, c1, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/comments"),
            Some(&alice_cookie),
            Some(&alice_csrf),
            json!({ "resource_type": "task", "resource_uid": t1_uid, "body": "First ping @bob" }),
        ),
    )
    .await;
    let c1_uid = c1["comment_uid"].as_str().unwrap().to_owned();
    let (_, _, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/comments"),
            Some(&alice_cookie),
            Some(&alice_csrf),
            json!({ "resource_type": "task", "resource_uid": t1_uid, "body": "Second ping @bob" }),
        ),
    )
    .await;
    assert_eq!(
        svc.notifications
            .count_queued_emails(&bob_uid)
            .await
            .unwrap(),
        1,
        "muted user must NOT receive any new emails"
    );

    // Bob comments, Alice replies -> triggers 'reply' notification for Bob
    let (_, cbob, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/comments"),
            Some(&bob_cookie),
            Some(&bob_csrf),
            json!({ "resource_type": "task", "resource_uid": t1_uid, "body": "Bob note" }),
        ),
    )
    .await;
    let cbob_uid = cbob["comment_uid"].as_str().unwrap().to_owned();
    let (_, _, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/comments"),
            Some(&alice_cookie),
            Some(&alice_csrf),
            json!({
                "resource_type": "task",
                "resource_uid": t1_uid,
                "parent_comment_uid": cbob_uid,
                "body": "Alice reply"
            }),
        ),
    )
    .await;

    // Trigger 'takeover' notification for Bob
    let (stk, _, _) = json_resp(
        &app,
        post_json(
            "/api/v1/notifications/takeover",
            Some(&alice_cookie),
            Some(&alice_csrf),
            json!({
                "project_uid": puid,
                "recipient_uid": bob_uid,
                "resource_type": "task",
                "resource_uid": t1_uid,
                "title": "Edit takeover"
            }),
        ),
    )
    .await;
    assert_eq!(stk, StatusCode::OK);

    // Cancel task -> triggers 'cancel' notification AND ensures due-reminders skips cancelled task!
    let (_, _, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/tasks/{t1_uid}/cancel"),
            Some(&alice_cookie),
            Some(&alice_csrf),
            json!({}),
        ),
    )
    .await;
    let (_, rem_res, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/notifications/due-reminders"),
            Some(&alice_cookie),
            Some(&alice_csrf),
            json!({ "through_date": "2026-12-31" }),
        ),
    )
    .await;
    assert_eq!(
        rem_res["sent_count"], 0,
        "cancelled task must NOT generate due reminders"
    );

    // 3. Check Bob's inbox: assign, mention (aggregate_count=2), reply, takeover, cancel = 5 unread!
    let (_, inbox, _) = json_resp(&app, get_req("/api/v1/notifications", &bob_cookie)).await;
    assert_eq!(inbox["unread_count"], 5);
    let notifs = inbox["notifications"].as_array().unwrap();
    let mention_n = notifs.iter().find(|n| n["kind"] == "mention").unwrap();
    assert_eq!(mention_n["aggregate_count"], 2);
    let first_nuid = notifs[0]["notif_uid"].as_str().unwrap().to_owned();

    // Single read -> unread=4; Batch read-all -> unread=0
    let (sr1, _, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/notifications/{first_nuid}/read"),
            Some(&bob_cookie),
            Some(&bob_csrf),
            json!({}),
        ),
    )
    .await;
    assert_eq!(sr1, StatusCode::OK);
    let (_, inbox2, _) = json_resp(&app, get_req("/api/v1/notifications", &bob_cookie)).await;
    assert_eq!(inbox2["unread_count"], 4);

    let (sr_all, r_all, _) = json_resp(
        &app,
        post_json(
            "/api/v1/notifications/read-all",
            Some(&bob_cookie),
            Some(&bob_csrf),
            json!({}),
        ),
    )
    .await;
    assert_eq!(sr_all, StatusCode::OK);
    assert_eq!(r_all["marked_count"], 4);

    // 4. SSE one-shot replay from cursor_before: proxy headers present, Bob gets events, Dave (outsider) gets ZERO!
    let bob_sse_req = Request::builder()
        .method("GET")
        .uri(format!(
            "/api/v1/events/stream?cursor={cursor_before}&once=true"
        ))
        .header(header::COOKIE, &bob_cookie)
        .body(Body::empty())
        .unwrap();
    let bob_sse_resp = app.clone().oneshot(bob_sse_req).await.unwrap();
    assert_eq!(bob_sse_resp.status(), StatusCode::OK);
    assert_eq!(
        bob_sse_resp
            .headers()
            .get("x-accel-buffering")
            .and_then(|v| v.to_str().ok()),
        Some("no")
    );
    assert_eq!(
        bob_sse_resp
            .headers()
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("no-cache, no-transform")
    );
    let bob_sse_text = String::from_utf8(
        to_bytes(bob_sse_resp.into_body(), 1024 * 1024)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    assert!(bob_sse_text.contains("event: notification.created"));
    assert!(bob_sse_text.contains("event: connected"));

    let dave_sse_req = Request::builder()
        .method("GET")
        .uri(format!(
            "/api/v1/events/stream?cursor={cursor_before}&once=true"
        ))
        .header(header::COOKIE, &dave_cookie)
        .body(Body::empty())
        .unwrap();
    let dave_sse_resp = app.clone().oneshot(dave_sse_req).await.unwrap();
    let dave_sse_text = String::from_utf8(
        to_bytes(dave_sse_resp.into_body(), 1024 * 1024)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    assert!(
        !dave_sse_text.contains("Notify Task 1") && !dave_sse_text.contains(&c1_uid),
        "outsider must NEVER receive project events"
    );

    // 5. Slow consumer lag detection on bounded broadcast channel
    let mut slow_rx = svc.notifications.subscribe();
    for i in 0..(EVENT_HUB_CAPACITY + 5) {
        let _ = svc
            .notifications
            .publish_stream_event(
                Some(puid.clone()),
                None,
                "task.ping".to_owned(),
                json!({ "i": i }).to_string(),
            )
            .await
            .unwrap();
    }
    assert!(matches!(
        slow_rx.recv().await,
        Err(tokio::sync::broadcast::error::RecvError::Lagged(_))
    ));

    // 6. Expired cursor triggers ResyncRequired
    for i in 0..(MAX_CURSOR_GAP + 5) {
        let _ = svc
            .notifications
            .publish_stream_event(
                Some(puid.clone()),
                None,
                "task.gap".to_owned(),
                json!({ "i": i }).to_string(),
            )
            .await
            .unwrap();
    }
    let replay_expired = svc
        .notifications
        .replay_from_cursor(&bob_uid, 1)
        .await
        .unwrap();
    assert!(matches!(
        replay_expired,
        ReplayOutcome::ResyncRequired { .. }
    ));

    // 7. Revocation: remove Bob from project -> Bob's replay & inbox immediately exclude project events!
    let (srm, _, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/members/remove"),
            Some(&alice_cookie),
            Some(&alice_csrf),
            json!({ "subject_uid": bob_uid }),
        ),
    )
    .await;
    assert_eq!(srm, StatusCode::OK);
    let (_, bob_inbox_after_revoke, _) =
        json_resp(&app, get_req("/api/v1/notifications", &bob_cookie)).await;
    assert_eq!(
        bob_inbox_after_revoke["notifications"]
            .as_array()
            .unwrap()
            .len(),
        0,
        "revoked member must no longer see revoked project's notifications"
    );
}

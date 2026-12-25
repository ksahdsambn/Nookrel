//! T043 integration tests: comments, replies, @mentions (rejecting cross-project mentions),
//! edit/soft-delete, watch, reusable location anchors (invalidated anchor notice preserved,
//! unauthorized outsider receives 404 with zero anchor summary leak).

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
        "nookrel-t043-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let pool = DbPool::open(&dir.join("t043.db"), 2, 32).unwrap();
    let svc = Arc::new(
        AppServices::new(
            pool,
            dir.join("state"),
            Some("t043-init-token"),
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
async fn t043_comments_mentions_anchors_invalidation_and_outsider_isolation() {
    let (_dir, app) = setup_app().await;

    let (s0, _, _) = json_resp(
        &app,
        post_json(
            "/api/v1/auth/setup",
            None,
            None,
            json!({
                "init_token": "t043-init-token",
                "team_name": "Comment Team",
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

    // Create bob (in project) and dave (outsider)
    let make_user = async |u: &str| -> (String, String, String) {
        let (sc, _, _) = json_resp(
            &app,
            post_json(
                "/api/v1/auth/admin/users",
                Some(&cookie),
                Some(&csrf),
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
    let (dave_uid, dave_cookie, _dave_csrf) = make_user("dave").await;

    let (_, pbody, _) = json_resp(
        &app,
        post_json(
            "/api/v1/projects",
            Some(&cookie),
            Some(&csrf),
            json!({ "name": "T043 Project" }),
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

    let (_, tbody, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/tasks"),
            Some(&cookie),
            Some(&csrf),
            json!({ "title": "Anchored Task" }),
        ),
    )
    .await;
    let tuid = tbody["task_uid"].as_str().unwrap().to_owned();

    // 1. Cross-project mention via @dave AND via explicit mention_uids MUST be rejected!
    let (s_xm1, b_xm1, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/comments"),
            Some(&cookie),
            Some(&csrf),
            json!({
                "resource_type": "task",
                "resource_uid": tuid,
                "body": "Hey @dave check this secret"
            }),
        ),
    )
    .await;
    assert_eq!(s_xm1, StatusCode::BAD_REQUEST);
    assert_eq!(b_xm1["code"], "CROSS_PROJECT_MENTION");

    let (s_xm2, b_xm2, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/comments"),
            Some(&cookie),
            Some(&csrf),
            json!({
                "resource_type": "task",
                "resource_uid": tuid,
                "body": "Explicit cross mention",
                "mention_uids": [dave_uid]
            }),
        ),
    )
    .await;
    assert_eq!(s_xm2, StatusCode::BAD_REQUEST);
    assert_eq!(b_xm2["code"], "CROSS_PROJECT_MENTION");

    // 2. Valid comment with @bob + location anchor
    let (sc1, c1, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/comments"),
            Some(&cookie),
            Some(&csrf),
            json!({
                "resource_type": "task",
                "resource_uid": tuid,
                "anchor_kind": "doc_block",
                "anchor_ref": "block-42",
                "anchor_quote": "Confidential budget summary $99k",
                "body": "Please review @bob"
            }),
        ),
    )
    .await;
    assert_eq!(sc1, StatusCode::CREATED, "create comment failed: {c1}");
    let c1_uid = c1["comment_uid"].as_str().unwrap().to_owned();
    assert_eq!(c1["mentioned_uids"], json!([bob_uid]));
    assert_eq!(c1["anchor_invalidated"], false);

    // 3. Reply from bob + watch toggle
    let (sc2, c2, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/comments"),
            Some(&bob_cookie),
            Some(&bob_csrf),
            json!({
                "resource_type": "task",
                "resource_uid": tuid,
                "parent_comment_uid": c1_uid,
                "body": "Looks good!"
            }),
        ),
    )
    .await;
    assert_eq!(sc2, StatusCode::CREATED);
    assert_eq!(c2["parent_comment_uid"], c1_uid);

    let (sw, wb, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/watch"),
            Some(&bob_cookie),
            Some(&bob_csrf),
            json!({ "resource_type": "task", "resource_uid": tuid, "watch": true }),
        ),
    )
    .await;
    assert_eq!(sw, StatusCode::OK);
    assert_eq!(wb["watching"], true);

    // 4. Edit comment c1
    let (se, c1_ed, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/comments/{c1_uid}"),
            Some(&cookie),
            Some(&csrf),
            json!({ "body": "Please review @bob (updated)" }),
        ),
    )
    .await;
    assert_eq!(se, StatusCode::OK);
    assert_eq!(c1_ed["edited"], true);

    // 5. Invalidate anchor (simulating original target deleted) -> notice preserved & anchor_quote retained for authorized member!
    let (si, ib, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/comments/anchors/invalidate"),
            Some(&cookie),
            Some(&csrf),
            json!({
                "resource_type": "task",
                "resource_uid": tuid,
                "anchor_ref": "block-42",
                "reason": "target_deleted"
            }),
        ),
    )
    .await;
    assert_eq!(si, StatusCode::OK);
    assert_eq!(ib["invalidated_count"], 1);

    let (st_bob, th_bob, _) = json_resp(
        &app,
        get_req(
            &format!("/api/v1/projects/{puid}/comments?resource_type=task&resource_uid={tuid}"),
            &bob_cookie,
        ),
    )
    .await;
    assert_eq!(st_bob, StatusCode::OK);
    assert_eq!(th_bob["watching"], true);
    let cmts = th_bob["comments"].as_array().unwrap();
    assert_eq!(cmts.len(), 2);
    assert_eq!(cmts[0]["anchor_invalidated"], true);
    assert_eq!(cmts[0]["anchor_quote"], "Confidential budget summary $99k");

    // 6. Unauthorized outsider (dave) MUST get 404 and ZERO anchor summary leak!
    let (st_dave, th_dave, _) = json_resp(
        &app,
        get_req(
            &format!("/api/v1/projects/{puid}/comments?resource_type=task&resource_uid={tuid}"),
            &dave_cookie,
        ),
    )
    .await;
    assert_eq!(st_dave, StatusCode::NOT_FOUND);
    assert!(!th_dave.to_string().contains("Confidential budget"));

    // 7. Soft-delete c1 -> body cleared, tombstone preserved, reply c2 still present!
    let (sd, _, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/comments/{c1_uid}/delete"),
            Some(&cookie),
            Some(&csrf),
            json!({}),
        ),
    )
    .await;
    assert_eq!(sd, StatusCode::OK);

    let (_, th_after, _) = json_resp(
        &app,
        get_req(
            &format!("/api/v1/projects/{puid}/comments?resource_type=task&resource_uid={tuid}"),
            &bob_cookie,
        ),
    )
    .await;
    let cmts2 = th_after["comments"].as_array().unwrap();
    assert_eq!(cmts2.len(), 2);
    assert_eq!(cmts2[0]["deleted"], true);
    assert_eq!(cmts2[0]["body"], "");
    assert_eq!(cmts2[1]["body"], "Looks good!");
}

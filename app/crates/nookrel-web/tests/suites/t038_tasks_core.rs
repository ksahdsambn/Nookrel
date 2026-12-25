//! T038 integration tests: task lists, details, single primary assignee (human & Agent),
//! watchers, tags, priority, dates, subtasks (cycle rejection), milestones, and zero pre-T140 dispatch.

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use nookrel_adapters::agent_identity::AgentIdentityService;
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
        "nookrel-t038-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("t038.db");
    let pool = DbPool::open(&db_path, 2, 32).unwrap();
    let svc = Arc::new(
        AppServices::new(
            pool,
            dir.join("state"),
            Some("t038-init-token"),
            false,
            Some("http://localhost".to_owned()),
            None,
        )
        .await
        .unwrap(),
    );
    let state = WebState {
        services: Some(svc.clone()),
        ..WebState::default()
    };
    let app = build_router_with_state(state);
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
async fn t038_tasks_core_fields_agent_assignee_and_guards() {
    let (_dir, app, svc) = setup_app().await;

    // 1. Bootstrap owner (alice) and login.
    let (st, setup_body, _) = json_resp(
        &app,
        post_json(
            "/api/v1/auth/setup",
            None,
            None,
            json!({
                "init_token": "t038-init-token",
                "team_name": "Nookrel Team",
                "admin_username": "alice",
                "admin_password": "StrongPassword!123"
            }),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "init failed: {setup_body}");

    let (stl, owner_body, owner_cookie_opt) = json_resp(
        &app,
        post_json(
            "/api/v1/auth/login",
            None,
            None,
            json!({ "identifier": "alice", "password": "StrongPassword!123" }),
        ),
    )
    .await;
    assert_eq!(stl, StatusCode::OK, "owner login failed: {owner_body}");
    let owner_cookie = owner_cookie_opt.unwrap();
    let owner_csrf = owner_body["csrf_token"].as_str().unwrap().to_owned();
    let owner_uid = owner_body["user"]["user_uid"].as_str().unwrap().to_owned();

    // 2. Create editor (bob), viewer (carol), outsider (dave).
    let create_user = async |uname: &str| -> (String, String, String) {
        let (s1, b1, _) = json_resp(
            &app,
            post_json(
                "/api/v1/auth/admin/users",
                Some(&owner_cookie),
                Some(&owner_csrf),
                json!({
                    "username": uname,
                    "password": "TempPassword!123"
                }),
            ),
        )
        .await;
        assert_eq!(s1, StatusCode::CREATED, "create {uname} failed: {b1}");
        let (s2, b2, c2) = json_resp(
            &app,
            post_json(
                "/api/v1/auth/login",
                None,
                None,
                json!({ "identifier": uname, "password": "TempPassword!123" }),
            ),
        )
        .await;
        assert_eq!(s2, StatusCode::OK);
        let ck = c2.unwrap();
        let cs = b2["csrf_token"].as_str().unwrap().to_owned();
        let uid = b2["user"]["user_uid"].as_str().unwrap().to_owned();
        let (s3, b3, _) = json_resp(
            &app,
            post_json(
                "/api/v1/auth/password/change",
                Some(&ck),
                Some(&cs),
                json!({
                    "current_password": "TempPassword!123",
                    "new_password": "NewStrongPassword!123"
                }),
            ),
        )
        .await;
        assert_eq!(s3, StatusCode::OK, "pw change failed: {b3}");
        let (s4, b4, c4) = json_resp(
            &app,
            post_json(
                "/api/v1/auth/login",
                None,
                None,
                json!({ "identifier": uname, "password": "NewStrongPassword!123" }),
            ),
        )
        .await;
        assert_eq!(s4, StatusCode::OK, "re-login after pw change failed: {b4}");
        (
            uid,
            c4.unwrap(),
            b4["csrf_token"].as_str().unwrap().to_owned(),
        )
    };

    let (bob_uid, bob_cookie, bob_csrf) = create_user("bob").await;
    let (carol_uid, carol_cookie, carol_csrf) = create_user("carol").await;
    let (dave_uid, dave_cookie, _dave_csrf) = create_user("dave").await;

    // 3. Create project P1 and add bob (editor) and carol (viewer).
    let (stp, p1_body, _) = json_resp(
        &app,
        post_json(
            "/api/v1/projects",
            Some(&owner_cookie),
            Some(&owner_csrf),
            json!({ "name": "Alpha Tasks" }),
        ),
    )
    .await;
    assert_eq!(stp, StatusCode::CREATED);
    let p1_uid = p1_body["project"]["project_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    for (uid, role) in [(&bob_uid, "editor"), (&carol_uid, "viewer")] {
        let (sm, bm, _) = json_resp(
            &app,
            post_json(
                &format!("/api/v1/projects/{p1_uid}/members"),
                Some(&owner_cookie),
                Some(&owner_csrf),
                json!({ "subject_uid": uid, "subject_kind": "human", "role": role }),
            ),
        )
        .await;
        assert_eq!(sm, StatusCode::OK, "add member failed: {bm}");
    }

    // 4. Register two Agents: agent_in (granted to P1) and agent_out (not granted to P1).
    let agent_svc =
        AgentIdentityService::new(svc.pool.clone(), svc.hasher.clone(), svc.sessions.clone());
    let owner_id: i64 = svc
        .sessions
        .find_user_id_by_username("alice")
        .await
        .unwrap()
        .unwrap();
    let agent_in = agent_svc
        .create_agent(
            owner_id,
            "Alpha Bot",
            "Execute coding tasks",
            1_700_000_000_000,
        )
        .await
        .unwrap();
    let agent_out = agent_svc
        .create_agent(
            owner_id,
            "External Bot",
            "Other project only",
            1_700_000_000_000,
        )
        .await
        .unwrap();

    let (sag, bag, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{p1_uid}/members"),
            Some(&owner_cookie),
            Some(&owner_csrf),
            json!({
                "subject_uid": agent_in.agent_uid,
                "subject_kind": "agent",
                "role": "agent",
                "granted_actions": "read,write"
            }),
        ),
    )
    .await;
    assert_eq!(sag, StatusCode::OK, "grant agent failed: {bag}");

    // 5. Create a task list and a milestone.
    let (stl, list_body, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{p1_uid}/task-lists"),
            Some(&bob_cookie),
            Some(&bob_csrf),
            json!({ "name": "Sprint 1" }),
        ),
    )
    .await;
    assert_eq!(stl, StatusCode::CREATED, "create list failed: {list_body}");
    let list_uid = list_body["list_uid"].as_str().unwrap().to_owned();

    let (stm, ms_body, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{p1_uid}/milestones"),
            Some(&bob_cookie),
            Some(&bob_csrf),
            json!({
                "title": "M1 Core",
                "description": "Milestone 1",
                "due_date": "2026-12-31"
            }),
        ),
    )
    .await;
    assert_eq!(
        stm,
        StatusCode::CREATED,
        "create milestone failed: {ms_body}"
    );
    let ms_uid = ms_body["milestone_uid"].as_str().unwrap().to_owned();

    // 6. Create a task with ALL fields (human primary assignee, watchers, tags, priority, dates, milestone, list).
    let (stt, t1_body, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{p1_uid}/tasks"),
            Some(&bob_cookie),
            Some(&bob_csrf),
            json!({
                "list_uid": list_uid,
                "milestone_uid": ms_uid,
                "title": "Design core schema",
                "description": "Detailed task description",
                "priority": "high",
                "assignee_uid": bob_uid,
                "watcher_uids": [owner_uid, carol_uid],
                "tag_names": ["backend", "v1"],
                "start_date": "2026-12-14",
                "due_date": "2026-12-20"
            }),
        ),
    )
    .await;
    assert_eq!(stt, StatusCode::CREATED, "create task failed: {t1_body}");
    let t1_uid = t1_body["task_uid"].as_str().unwrap().to_owned();
    assert_eq!(t1_body["status"], "todo");
    assert_eq!(t1_body["assignee_uid"], bob_uid);
    assert_eq!(t1_body["assignee_kind"], "human");
    assert!(t1_body["agent_exec_state"].is_null());
    assert_eq!(t1_body["priority"], "high");
    assert_eq!(t1_body["start_date"], "2026-12-14");
    assert_eq!(t1_body["due_date"], "2026-12-20");
    assert_eq!(t1_body["watcher_uids"].as_array().unwrap().len(), 2);
    assert_eq!(t1_body["tags"].as_array().unwrap().len(), 2);

    // 7. Re-read task detail and verify every field persisted identically.
    let (stg, t1_get, _) = json_resp(
        &app,
        get_req(
            &format!("/api/v1/projects/{p1_uid}/tasks/{t1_uid}"),
            &carol_cookie,
        ),
    )
    .await;
    assert_eq!(stg, StatusCode::OK);
    assert_eq!(t1_get["title"], "Design core schema");
    assert_eq!(t1_get["description"], "Detailed task description");
    assert_eq!(t1_get["list_uid"], list_uid);
    assert_eq!(t1_get["milestone_uid"], ms_uid);
    assert_eq!(t1_get["assignee_uid"], bob_uid);
    assert_eq!(t1_get["watcher_uids"].as_array().unwrap().len(), 2);
    assert_eq!(t1_get["tags"].as_array().unwrap().len(), 2);

    // 8. Assign a task to project-authorized Agent -> todo + awaiting_claim, ZERO job_queue dispatch!
    let (sta, ta_body, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{p1_uid}/tasks"),
            Some(&bob_cookie),
            Some(&bob_csrf),
            json!({
                "list_uid": list_uid,
                "title": "Agent drafted checklist",
                "assignee_uid": agent_in.agent_uid,
                "priority": "urgent"
            }),
        ),
    )
    .await;
    assert_eq!(sta, StatusCode::CREATED, "agent task failed: {ta_body}");
    assert_eq!(ta_body["status"], "todo");
    assert_eq!(ta_body["assignee_kind"], "agent");
    assert_eq!(ta_body["agent_exec_state"], "awaiting_claim");

    let job_count: i64 = svc
        .pool
        .read(|conn| {
            conn.query_row("SELECT COUNT(*) FROM job_queue", [], |r| r.get(0))
                .map_err(Into::into)
        })
        .await
        .unwrap();
    assert_eq!(job_count, 0, "T038 must NOT dispatch jobs before T140");

    // 9. Reject multiple primary assignees.
    let (stm_err, bm_err, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{p1_uid}/tasks"),
            Some(&bob_cookie),
            Some(&bob_csrf),
            json!({
                "title": "Invalid multi assignee",
                "assignee_uids": [owner_uid, bob_uid]
            }),
        ),
    )
    .await;
    assert_eq!(stm_err, StatusCode::BAD_REQUEST);
    assert_eq!(bm_err["code"], "MULTIPLE_ASSIGNEES");

    // 10. Reject cross-project human assignee, unauthorized Agent assignee, and cross-project watcher.
    let (st_xh, b_xh, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{p1_uid}/tasks"),
            Some(&bob_cookie),
            Some(&bob_csrf),
            json!({ "title": "Cross project human", "assignee_uid": dave_uid }),
        ),
    )
    .await;
    assert_eq!(st_xh, StatusCode::BAD_REQUEST);
    assert_eq!(b_xh["code"], "CROSS_PROJECT_ASSIGNEE");

    let (st_xa, b_xa, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{p1_uid}/tasks"),
            Some(&bob_cookie),
            Some(&bob_csrf),
            json!({ "title": "Unauthorized agent", "assignee_uid": agent_out.agent_uid }),
        ),
    )
    .await;
    assert_eq!(st_xa, StatusCode::BAD_REQUEST);
    assert_eq!(b_xa["code"], "CROSS_PROJECT_ASSIGNEE");

    let (st_xw, b_xw, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{p1_uid}/tasks"),
            Some(&bob_cookie),
            Some(&bob_csrf),
            json!({ "title": "Cross project watcher", "watcher_uids": [dave_uid] }),
        ),
    )
    .await;
    assert_eq!(st_xw, StatusCode::BAD_REQUEST);
    assert_eq!(b_xw["code"], "CROSS_PROJECT_WATCHER");

    // 11. Subtasks & cycle detection (self-cycle & 3-node cycle A -> B -> C -> A).
    let (sts1, sub1, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{p1_uid}/tasks"),
            Some(&bob_cookie),
            Some(&bob_csrf),
            json!({ "title": "Subtask B", "parent_task_uid": t1_uid }),
        ),
    )
    .await;
    assert_eq!(sts1, StatusCode::CREATED);
    let sub1_uid = sub1["task_uid"].as_str().unwrap().to_owned();

    let (sts2, sub2, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{p1_uid}/tasks"),
            Some(&bob_cookie),
            Some(&bob_csrf),
            json!({ "title": "Subtask C", "parent_task_uid": sub1_uid }),
        ),
    )
    .await;
    assert_eq!(sts2, StatusCode::CREATED);
    let sub2_uid = sub2["task_uid"].as_str().unwrap().to_owned();

    // Self-cycle
    let (sc1, bc1, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{p1_uid}/tasks/{t1_uid}"),
            Some(&bob_cookie),
            Some(&bob_csrf),
            json!({ "parent_task_uid": t1_uid }),
        ),
    )
    .await;
    assert_eq!(sc1, StatusCode::BAD_REQUEST);
    assert_eq!(bc1["code"], "SUBTASK_CYCLE");

    // Deep cycle: setting t1.parent = sub2 (where sub2 -> sub1 -> t1)
    let (sc2, bc2, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{p1_uid}/tasks/{t1_uid}"),
            Some(&bob_cookie),
            Some(&bob_csrf),
            json!({ "parent_task_uid": sub2_uid }),
        ),
    )
    .await;
    assert_eq!(sc2, StatusCode::BAD_REQUEST);
    assert_eq!(bc2["code"], "SUBTASK_CYCLE");

    // 12. Viewer read-only (403) & Outsider isolation (404).
    let (stv, _, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{p1_uid}/tasks"),
            Some(&carol_cookie),
            Some(&carol_csrf),
            json!({ "title": "Viewer write attempt" }),
        ),
    )
    .await;
    assert_eq!(stv, StatusCode::FORBIDDEN);

    let (sto, _, _) = json_resp(
        &app,
        get_req(
            &format!("/api/v1/projects/{p1_uid}/tasks/workspace"),
            &dave_cookie,
        ),
    )
    .await;
    assert_eq!(sto, StatusCode::NOT_FOUND);
}

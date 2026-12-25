//! T042 integration tests: recurring tasks (daily/weekly/monthly/custom_days,
//! fixed_date vs after_completion, month-end, leap day, DST-safe calendar math,
//! once-per-cycle dedup under repeated runs, skip once, edit following without
//! mutating historical instances, and end series).

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::tasks::{advance_recurrence_date, format_iso_date, parse_iso_date};
use nookrel_web::auth_api::AppServices;
use nookrel_web::{WebState, build_router_with_state};
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;

async fn setup_app() -> (crate::test_support::TempDirGuard, axum::Router) {
    let dir = std::env::temp_dir().join(format!(
        "nookrel-t042-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let pool = DbPool::open(&dir.join("t042.db"), 2, 32).unwrap();
    let svc = Arc::new(
        AppServices::new(
            pool,
            dir.join("state"),
            Some("t042-init-token"),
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

#[test]
fn t042_calendar_math_month_end_leap_day_and_dst_transitions() {
    // 1. Month-end anchor=31: Jan 31 -> Feb 28 -> Mar 31 -> Apr 30 -> May 31
    let mut d = parse_iso_date("2026-01-31").unwrap();
    let expected_month_end = ["2026-02-28", "2026-03-31", "2026-04-30", "2026-05-31"];
    for exp in expected_month_end {
        d = advance_recurrence_date(d, "monthly", 1, Some(31)).unwrap();
        assert_eq!(format_iso_date(d), exp);
    }

    // 2. Leap day anchor=29 (every 12 months): 2024-02-29 -> 2025-02-28 -> 2026-02-28 -> 2027-02-28 -> 2028-02-29
    let mut ld = parse_iso_date("2024-02-29").unwrap();
    let expected_leap = ["2025-02-28", "2026-02-28", "2027-02-28", "2028-02-29"];
    for exp in expected_leap {
        ld = advance_recurrence_date(ld, "monthly", 12, Some(29)).unwrap();
        assert_eq!(format_iso_date(ld), exp);
    }

    // 3. DST spring-forward (2026-03-08) and fall-back (2026-11-01) daily & weekly: zero calendar drift
    let dst_spring = parse_iso_date("2026-03-07").unwrap();
    let d1 = advance_recurrence_date(dst_spring, "daily", 1, None).unwrap();
    let d2 = advance_recurrence_date(d1, "daily", 1, None).unwrap();
    assert_eq!(format_iso_date(d1), "2026-03-08");
    assert_eq!(format_iso_date(d2), "2026-03-09");

    let dst_fall = parse_iso_date("2026-10-31").unwrap();
    let f1 = advance_recurrence_date(dst_fall, "daily", 1, None).unwrap();
    let f2 = advance_recurrence_date(f1, "custom_days", 3, None).unwrap();
    assert_eq!(format_iso_date(f1), "2026-11-01");
    assert_eq!(format_iso_date(f2), "2026-11-04");
}

#[tokio::test]
async fn t042_recurrence_fixed_after_completion_skip_edit_following_dedup_and_end() {
    let (_dir, app) = setup_app().await;

    let (s0, _, _) = json_resp(
        &app,
        post_json(
            "/api/v1/auth/setup",
            None,
            None,
            json!({
                "init_token": "t042-init-token",
                "team_name": "Recur Team",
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

    let (_, pbody, _) = json_resp(
        &app,
        post_json(
            "/api/v1/projects",
            Some(&cookie),
            Some(&csrf),
            json!({ "name": "T042 Project" }),
        ),
    )
    .await;
    let puid = pbody["project"]["project_uid"].as_str().unwrap().to_owned();

    // 1. Create monthly month-end fixed_date series starting 2026-01-31 -> next_due_date = 2026-02-28
    let (sc, cbody, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/recurrences"),
            Some(&cookie),
            Some(&csrf),
            json!({
                "title": "Monthly Close",
                "frequency": "monthly",
                "interval_value": 1,
                "schedule_mode": "fixed_date",
                "timezone": "America/New_York",
                "first_due_date": "2026-01-31"
            }),
        ),
    )
    .await;
    assert_eq!(sc, StatusCode::CREATED, "create recurrence failed: {cbody}");
    let series_uid = cbody["series"]["series_uid"].as_str().unwrap().to_owned();
    let init_task_uid = cbody["initial_task"]["task_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(cbody["series"]["next_due_date"], "2026-02-28");
    assert_eq!(cbody["initial_task"]["due_date"], "2026-01-31");

    // 2. Skip once -> next_due_date jumps 2026-02-28 -> 2026-03-31 (no Feb instance!)
    let (ss, sbody, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/recurrences/{series_uid}/skip"),
            Some(&cookie),
            Some(&csrf),
            json!({}),
        ),
    )
    .await;
    assert_eq!(ss, StatusCode::OK);
    assert_eq!(sbody["next_due_date"], "2026-03-31");

    // 3. Edit following -> title changes to "Monthly Close v2"; historical Jan 31 task stays "Monthly Close"!
    let (su, ubody, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/recurrences/{series_uid}"),
            Some(&cookie),
            Some(&csrf),
            json!({ "title": "Monthly Close v2" }),
        ),
    )
    .await;
    assert_eq!(su, StatusCode::OK);
    assert_eq!(ubody["title"], "Monthly Close v2");

    let (_, hist_task, _) = json_resp(
        &app,
        get_req(
            &format!("/api/v1/projects/{puid}/tasks/{init_task_uid}"),
            &cookie,
        ),
    )
    .await;
    assert_eq!(hist_task["title"], "Monthly Close");

    // 4. Run scheduler TWICE for as_of_date=2026-04-30 -> generates Mar 31 & Apr 30 ONCE each (2 created on 1st run, 0 on 2nd run!)
    let (sr1, r1, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/recurrences/run"),
            Some(&cookie),
            Some(&csrf),
            json!({ "as_of_date": "2026-04-30" }),
        ),
    )
    .await;
    assert_eq!(sr1, StatusCode::OK);
    assert_eq!(r1["created_count"], 2);

    let (sr2, r2, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/recurrences/run"),
            Some(&cookie),
            Some(&csrf),
            json!({ "as_of_date": "2026-04-30" }),
        ),
    )
    .await;
    assert_eq!(sr2, StatusCode::OK);
    assert_eq!(r2["created_count"], 0);

    let (_, ws, _) = json_resp(
        &app,
        get_req(&format!("/api/v1/projects/{puid}/tasks/workspace"), &cookie),
    )
    .await;
    let tasks = ws["tasks"].as_array().unwrap();
    // Should have Jan 31 ("Monthly Close"), Mar 31 ("Monthly Close v2"), Apr 30 ("Monthly Close v2") — NO Feb 28!
    assert_eq!(tasks.len(), 3);
    assert!(
        tasks
            .iter()
            .any(|t| t["due_date"] == "2026-01-31" && t["title"] == "Monthly Close")
    );
    assert!(
        tasks
            .iter()
            .any(|t| t["due_date"] == "2026-03-31" && t["title"] == "Monthly Close v2")
    );
    assert!(
        tasks
            .iter()
            .any(|t| t["due_date"] == "2026-04-30" && t["title"] == "Monthly Close v2")
    );

    // 5. End series -> status=ended, next_due_date=null, future run creates 0
    let (se, ebody, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/recurrences/{series_uid}/end"),
            Some(&cookie),
            Some(&csrf),
            json!({}),
        ),
    )
    .await;
    assert_eq!(se, StatusCode::OK);
    assert_eq!(ebody["status"], "ended");
    assert!(ebody["next_due_date"].is_null());

    let (_, r3, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/recurrences/run"),
            Some(&cookie),
            Some(&csrf),
            json!({ "as_of_date": "2026-12-31" }),
        ),
    )
    .await;
    assert_eq!(r3["created_count"], 0);

    // 6. After-completion series: completing initial task spawns next occurrence automatically!
    let (sa, abody, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/recurrences"),
            Some(&cookie),
            Some(&csrf),
            json!({
                "title": "Water Plants",
                "frequency": "custom_days",
                "interval_value": 5,
                "schedule_mode": "after_completion",
                "first_due_date": "2026-12-10"
            }),
        ),
    )
    .await;
    assert_eq!(sa, StatusCode::CREATED);
    let ac_task_uid = abody["initial_task"]["task_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (sdn, _, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{puid}/tasks/{ac_task_uid}/status"),
            Some(&cookie),
            Some(&csrf),
            json!({ "status": "done" }),
        ),
    )
    .await;
    assert_eq!(sdn, StatusCode::OK);

    let (_, ws2, _) = json_resp(
        &app,
        get_req(&format!("/api/v1/projects/{puid}/tasks/workspace"), &cookie),
    )
    .await;
    let plant_tasks: Vec<&Value> = ws2["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| t["title"] == "Water Plants")
        .collect();
    assert_eq!(
        plant_tasks.len(),
        2,
        "completing after_completion task must spawn next instance"
    );
}

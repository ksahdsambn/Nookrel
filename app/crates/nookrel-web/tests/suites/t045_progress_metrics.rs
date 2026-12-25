//! T045 integration tests: PRD 5.2 exact progress formulas (two-project weighted progress,
//! zero-task project, cancelled/reopened/subtask exclusion, date-only end-of-day in project timezone,
//! adjustable due-soon window, Monday 00:00 completed-this-week boundary, manual health & progress,
//! and project card backfill consistency).

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::progress::{due_deadline_ms, monday_start_of_week_ms};
use nookrel_web::auth_api::AppServices;
use nookrel_web::{WebState, build_router_with_state};
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;

async fn setup_app() -> (crate::test_support::TempDirGuard, axum::Router) {
    let dir = std::env::temp_dir().join(format!(
        "nookrel-t045-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let pool = DbPool::open(&dir.join("t045.db"), 2, 32).unwrap();
    let svc = Arc::new(
        AppServices::new(
            pool,
            dir.join("state"),
            Some("t045-init-token"),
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
fn t045_timezone_end_of_day_and_monday_week_boundary() {
    // Date-only "2026-12-14":
    // - In Asia/Shanghai (+08:00): 23:59:59.999 +08:00 == 2026-12-14T15:59:59.999Z
    // - In America/New_York (-05:00): 23:59:59.999 -05:00 == 2026-12-15T04:59:59.999Z
    let shanghai_end = due_deadline_ms("2026-12-14", "Asia/Shanghai").unwrap();
    let ny_end = due_deadline_ms("2026-12-14", "America/New_York").unwrap();
    assert_eq!(ny_end - shanghai_end, 13 * 3600 * 1000);

    // At 2026-12-14T18:00:00Z -> overdue in Shanghai, NOT overdue in New York!
    let probe = time::OffsetDateTime::parse(
        "2026-12-14T18:00:00Z",
        &time::format_description::well_known::Rfc3339,
    )
    .unwrap();
    let probe_ms = (probe.unix_timestamp_nanos() / 1_000_000) as i64;
    assert!(probe_ms > shanghai_end);
    assert!(probe_ms < ny_end);

    // Monday 00:00 boundary: 2026-12-16 (Wednesday) -> Monday is 2026-12-14 00:00:00 in stats_tz
    let wed = time::OffsetDateTime::parse(
        "2026-12-16T12:00:00Z",
        &time::format_description::well_known::Rfc3339,
    )
    .unwrap();
    let wed_ms = (wed.unix_timestamp_nanos() / 1_000_000) as i64;
    let mon_utc = monday_start_of_week_ms(wed_ms, "UTC");
    let mon_expected = (time::OffsetDateTime::parse(
        "2026-12-14T00:00:00Z",
        &time::format_description::well_known::Rfc3339,
    )
    .unwrap()
    .unix_timestamp_nanos()
        / 1_000_000) as i64;
    assert_eq!(mon_utc, mon_expected);
}

#[tokio::test]
async fn t045_weighted_progress_zero_tasks_cancel_reopen_subtasks_due_window_and_card_match() {
    let (_dir, app) = setup_app().await;

    let (s0, _, _) = json_resp(
        &app,
        post_json(
            "/api/v1/auth/setup",
            None,
            None,
            json!({
                "init_token": "t045-init-token",
                "team_name": "Progress Team",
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
    let cookie = ac.unwrap();
    let csrf = ab["csrf_token"].as_str().unwrap().to_owned();
    let alice_uid = ab["user"]["user_uid"].as_str().unwrap().to_owned();

    // Create 3 projects:
    // P_empty (0 tasks), P_shanghai (Asia/Shanghai, 2 top tasks: 1 done, 1 open), P_ny (America/New_York, 4 top tasks: 4 done -> 100%)
    let (_, p0, _) = json_resp(
        &app,
        post_json(
            "/api/v1/projects",
            Some(&cookie),
            Some(&csrf),
            json!({ "name": "Empty Project", "timezone": "UTC" }),
        ),
    )
    .await;
    let p0_uid = p0["project"]["project_uid"].as_str().unwrap().to_owned();

    let (_, p1, _) = json_resp(
        &app,
        post_json(
            "/api/v1/projects",
            Some(&cookie),
            Some(&csrf),
            json!({ "name": "Shanghai Project", "timezone": "Asia/Shanghai" }),
        ),
    )
    .await;
    let p1_uid = p1["project"]["project_uid"].as_str().unwrap().to_owned();

    let (_, p2, _) = json_resp(
        &app,
        post_json(
            "/api/v1/projects",
            Some(&cookie),
            Some(&csrf),
            json!({ "name": "NY Project", "timezone": "America/New_York" }),
        ),
    )
    .await;
    let p2_uid = p2["project"]["project_uid"].as_str().unwrap().to_owned();

    // In P1:
    // - T1: done
    // - T2: open, due 2026-12-14 (overdue at 2026-12-14T18:00:00Z in Asia/Shanghai!)
    // - T3: cancelled (MUST be excluded from counts!)
    // - T4: done then reopened -> open, due 2026-12-20 (due within 7 days of Dec 14, NOT within 3 days!)
    // - Sub1: child of T2 (MUST be counted in subtask_total, NOT total_top_tasks!)
    let create_t =
        async |puid: &str, title: &str, due: Option<&str>, parent: Option<&str>| -> String {
            let (_, tb, _) = json_resp(
                &app,
                post_json(
                    &format!("/api/v1/projects/{puid}/tasks"),
                    Some(&cookie),
                    Some(&csrf),
                    json!({
                        "title": title,
                        "assignee_uid": alice_uid,
                        "due_date": due,
                        "parent_task_uid": parent
                    }),
                ),
            )
            .await;
            tb["task_uid"].as_str().unwrap().to_owned()
        };

    let t1 = create_t(&p1_uid, "P1 Done", None, None).await;
    let t2 = create_t(&p1_uid, "P1 Overdue SH", Some("2026-12-14"), None).await;
    let t3 = create_t(&p1_uid, "P1 Cancelled", Some("2026-12-14"), None).await;
    let t4 = create_t(&p1_uid, "P1 Reopened", Some("2026-12-20"), None).await;
    let _sub1 = create_t(&p1_uid, "P1 Subtask", None, Some(&t2)).await;

    // Mark t1 done
    let _ = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{p1_uid}/tasks/{t1}/status"),
            Some(&cookie),
            Some(&csrf),
            json!({ "status": "done" }),
        ),
    )
    .await;
    // Cancel t3
    let _ = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{p1_uid}/tasks/{t3}/cancel"),
            Some(&cookie),
            Some(&csrf),
            json!({}),
        ),
    )
    .await;
    // Mark t4 done then reopen -> must NOT count as done or completed_this_week!
    let _ = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{p1_uid}/tasks/{t4}/status"),
            Some(&cookie),
            Some(&csrf),
            json!({ "status": "done" }),
        ),
    )
    .await;
    let _ = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{p1_uid}/tasks/{t4}/status"),
            Some(&cookie),
            Some(&csrf),
            json!({ "status": "reopen" }),
        ),
    )
    .await;

    // In P2: 3 top tasks: 2 done, 1 open due 2026-12-14 (NOT overdue at 2026-12-14T18:00:00Z in America/New_York -> due_soon!)
    for i in 1..=2 {
        let tid = create_t(&p2_uid, &format!("P2 Done {i}"), None, None).await;
        let _ = json_resp(
            &app,
            post_json(
                &format!("/api/v1/projects/{p2_uid}/tasks/{tid}/status"),
                Some(&cookie),
                Some(&csrf),
                json!({ "status": "done" }),
            ),
        )
        .await;
    }
    let _p2_ny_open = create_t(&p2_uid, "P2 NY EOD", Some("2026-12-14"), None).await;

    // Update manual health & manual progress on P1
    let (sm, _, _) = json_resp(
        &app,
        post_json(
            &format!("/api/v1/projects/{p1_uid}/progress/meta"),
            Some(&cookie),
            Some(&csrf),
            json!({
                "health_status": "at_risk",
                "manual_progress": 45,
                "manual_progress_note": "Waiting on vendor signoff"
            }),
        ),
    )
    .await;
    assert_eq!(sm, StatusCode::OK);

    // Evaluate at deterministic clock: 2026-12-14T18:00:00Z
    let as_of_ms = (time::OffsetDateTime::parse(
        "2026-12-14T18:00:00Z",
        &time::format_description::well_known::Rfc3339,
    )
    .unwrap()
    .unix_timestamp_nanos()
        / 1_000_000) as i64;

    // 1. Global progress with 7-day window:
    // P0: 0/0 (None)
    // P1: 1/3 done (33.3%), 1 overdue (t2), 1 due_soon (t4 due Dec 20 <= Dec 21), 1 subtask
    // P2: 2/3 done (66.7%), 0 overdue (NY EOD is Dec 15 04:59Z!), 1 due_soon (p2_ny_open)
    // Global weighted: (1 + 2) / (3 + 3) = 3/6 = 50.0%!
    let (sg, g7, _) = json_resp(
        &app,
        get_req(
            &format!("/api/v1/progress?due_soon_days=7&as_of_ms={as_of_ms}"),
            &cookie,
        ),
    )
    .await;
    assert_eq!(sg, StatusCode::OK);
    assert_eq!(g7["total_top_tasks"], 6);
    assert_eq!(g7["done_top_tasks"], 3);
    assert_eq!(g7["open_task_count"], 3);
    assert_eq!(g7["completion_percent"], 50.0);
    assert_eq!(g7["overdue_count"], 1);
    assert_eq!(g7["due_soon_count"], 2);
    assert_eq!(g7["subtask_total"], 1);

    // 2. Adjustable window: due_soon_days=3 -> t4 (Dec 20) drops out of due_soon! Only p2_ny_open remains -> due_soon_count = 1!
    let (_, g3, _) = json_resp(
        &app,
        get_req(
            &format!("/api/v1/progress?due_soon_days=3&as_of_ms={as_of_ms}"),
            &cookie,
        ),
    )
    .await;
    assert_eq!(g3["due_soon_count"], 1);

    // 3. Zero-task project P0 has completion_percent = null
    let (_, rep_p0, _) = json_resp(
        &app,
        get_req(&format!("/api/v1/projects/{p0_uid}/progress"), &cookie),
    )
    .await;
    assert_eq!(rep_p0["total_top_tasks"], 0);
    assert!(rep_p0["completion_percent"].is_null());

    // 4. Project cards (GET /api/v1/projects) MUST match progress detail 100%!
    let (_, cards, _) = json_resp(&app, get_req("/api/v1/projects", &cookie)).await;
    let list = cards["projects"].as_array().unwrap();
    let card_p0 = list.iter().find(|p| p["project_uid"] == p0_uid).unwrap();
    assert_eq!(card_p0["total_top_tasks"], 0);
    assert!(card_p0["completion_percent"].is_null());

    let card_p1 = list.iter().find(|p| p["project_uid"] == p1_uid).unwrap();
    assert_eq!(card_p1["total_top_tasks"], 3);
    assert_eq!(card_p1["done_top_tasks"], 1);
    assert_eq!(card_p1["open_task_count"], 2);
    assert_eq!(card_p1["completion_percent"], 33.3);
    assert_eq!(card_p1["health_status"], "at_risk");
    assert_eq!(card_p1["manual_progress"], 45);
}

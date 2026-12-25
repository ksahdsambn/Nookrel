//! T037 integration tests: project archive (read & export auth preserved, writes & T012 jobs
//! rejected, paused jobs do NOT auto-start on restore), delete impact preview, soft delete,
//! permanent purge with re-auth and audit preservation.

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode, header};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::queue::{EnqueueRequest, JobQueue};
use nookrel_web::auth_api::AppServices;
use nookrel_web::{PeerAddr, WebState, build_router_with_state};
use serde_json::{Value, json};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use tower::ServiceExt;

async fn req_json(
    app: &axum::Router,
    method: &str,
    path: &str,
    cookie: Option<&str>,
    origin: Option<&str>,
    csrf: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, axum::http::HeaderMap, Value) {
    let mut b = Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, "127.0.0.1:8080");
    if let Some(c) = cookie {
        b = b.header(header::COOKIE, c);
    }
    if let Some(o) = origin {
        b = b.header(header::ORIGIN, o);
    }
    if let Some(t) = csrf {
        b = b.header("x-csrf-token", t);
    }
    let mut r = if let Some(val) = body {
        b.header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(val.to_string()))
            .unwrap()
    } else {
        b.body(Body::empty()).unwrap()
    };
    r.extensions_mut()
        .insert(ConnectInfo(PeerAddr(SocketAddr::new(
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            45684,
        ))));
    let resp = app.clone().oneshot(r).await.unwrap();
    let st = resp.status();
    let hdrs = resp.headers().clone();
    let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let v = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (st, hdrs, v)
}

fn cookie_of(hdrs: &axum::http::HeaderMap) -> String {
    hdrs.get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned()
}

#[tokio::test]
async fn t037_archive_blocks_writes_and_jobs_restore_keeps_jobs_paused_and_purge_preserves_audit() {
    let nanos = time::OffsetDateTime::now_utc().unix_timestamp_nanos();
    let dir = std::env::temp_dir().join(format!("nookrel-t037-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    let db = DbPool::open(&dir.join("nookrel.db"), 1, 64).unwrap();
    let svc = Arc::new(
        AppServices::new(
            db.clone(),
            dir.join("state"),
            Some("init-t037"),
            false,
            Some("http://127.0.0.1:8080".to_owned()),
            None,
        )
        .await
        .unwrap(),
    );
    let app = build_router_with_state(WebState {
        services: Some(svc.clone()),
        ..WebState::default()
    });
    let origin = Some("http://127.0.0.1:8080");

    let (_, _, _) = req_json(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        None,
        Some(json!({
            "init_token": "init-t037",
            "team_name": "Lifecycle Team",
            "admin_username": "lc_admin",
            "admin_password": "LifecycleAdmin!2026"
        })),
    )
    .await;
    let (_, ahdrs, alogin) = req_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        None,
        Some(json!({ "identifier": "lc_admin", "password": "LifecycleAdmin!2026" })),
    )
    .await;
    let admin_cookie = cookie_of(&ahdrs);
    let admin_csrf = alogin["csrf_token"].as_str().unwrap().to_owned();

    let (_, _, proj) = req_json(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&admin_cookie),
        origin,
        Some(&admin_csrf),
        Some(json!({ "name": "Archive Target" })),
    )
    .await;
    let puid = proj["project"]["project_uid"].as_str().unwrap().to_owned();

    // Enqueue a synthetic T012 job targeting this project while active -> admitted
    assert!(
        svc.projects
            .assert_project_job_admissible(&puid, "usr-admin", "req-admit-1")
            .await
            .is_ok()
    );
    let queue = JobQueue::new(db.clone());
    let (job_id, _) = queue
        .enqueue(
            EnqueueRequest {
                kind: "synthetic.automation".to_owned(),
                priority: 5,
                run_after_ms: 1_700_000_000_000,
                max_attempts: 3,
                idempotency_key: Some(format!("job-{puid}-1")),
                payload_json: json!({ "project_uid": puid }).to_string(),
            },
            1_700_000_000_000,
        )
        .await
        .unwrap();

    // Archive project -> pauses synthetic job
    let (st, _, arch) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/archive"),
        Some(&admin_cookie),
        origin,
        Some(&admin_csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(arch["paused_jobs"], 1);

    // Hidden from default active list, visible with include_archived=true, readable via GET, export auth unchanged!
    let (_, _, active_list) = req_json(
        &app,
        "GET",
        "/api/v1/projects",
        Some(&admin_cookie),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(active_list["projects"].as_array().unwrap().len(), 0);

    let (_, _, all_list) = req_json(
        &app,
        "GET",
        "/api/v1/projects?include_archived=true",
        Some(&admin_cookie),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(all_list["projects"].as_array().unwrap().len(), 1);

    let (st, _, _) = req_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}"),
        Some(&admin_cookie),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, exp) = req_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/export-check"),
        Some(&admin_cookie),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(exp["can_export"], true);

    // Writes to archived project rejected (409) & T012 job admission rejected!
    let (st, _, _) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/home"),
        Some(&admin_cookie),
        origin,
        Some(&admin_csrf),
        Some(json!({ "modules": [] })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);

    assert!(
        svc.projects
            .assert_project_job_admissible(&puid, "usr-admin", "req-admit-2")
            .await
            .is_err()
    );

    // Restore archived project -> paused job MUST stay paused ('waiting'), NOT auto-restarted!
    let (st, _, _) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/restore"),
        Some(&admin_cookie),
        origin,
        Some(&admin_csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let job_status: String = db
        .read(move |conn| {
            let s: String = conn.query_row(
                "SELECT status FROM job_queue WHERE job_id = ?1",
                [job_id],
                |r| r.get(0),
            )?;
            Ok(s)
        })
        .await
        .unwrap();
    assert_eq!(job_status, "waiting");

    // Delete impact preview -> soft delete -> permanent purge (with name check & recent reauth)
    let (st, _, impact) = req_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/delete-impact"),
        Some(&admin_cookie),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(impact["impact"]["project_name"], "Archive Target");
    assert_eq!(impact["impact"]["active_or_paused_jobs"], 1);

    let (st, _, _) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/delete"),
        Some(&admin_cookie),
        origin,
        Some(&admin_csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Wrong confirm_name rejected on purge
    let (st, _, _) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/purge"),
        Some(&admin_cookie),
        origin,
        Some(&admin_csrf),
        Some(json!({ "confirm_name": "Wrong Name" })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // Matching confirm_name purges project while preserving audit_logs
    let (st, _, _) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/purge"),
        Some(&admin_cookie),
        origin,
        Some(&admin_csrf),
        Some(json!({ "confirm_name": "Archive Target" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let audit_count: i64 = db
        .read(|conn| {
            let c: i64 = conn.query_row(
                "SELECT COUNT(*) FROM audit_logs WHERE action = 'project.permanently_purged'",
                [],
                |r| r.get(0),
            )?;
            Ok(c)
        })
        .await
        .unwrap();
    assert_eq!(audit_count, 1);

    let _ = std::fs::remove_dir_all(&dir);
}

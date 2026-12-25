//! T035 integration tests: per-user starring, personal sort order, recently visited,
//! and strict unauthorized project exclusion from counts & personal prefs.

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode, header};
use nookrel_adapters::db::DbPool;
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
            45682,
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
async fn t035_two_users_independent_star_and_sort_without_counting_unauthorized() {
    let nanos = time::OffsetDateTime::now_utc().unix_timestamp_nanos();
    let dir = std::env::temp_dir().join(format!("nookrel-t035-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    let db = DbPool::open(&dir.join("nookrel.db"), 1, 64).unwrap();
    let svc = Arc::new(
        AppServices::new(
            db,
            dir.join("state"),
            Some("init-t035"),
            false,
            Some("http://127.0.0.1:8080".to_owned()),
            None,
        )
        .await
        .unwrap(),
    );
    let app = build_router_with_state(WebState {
        services: Some(svc),
        ..WebState::default()
    });
    let origin = Some("http://127.0.0.1:8080");

    // Setup admin & login
    let (st, _, _) = req_json(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        None,
        Some(json!({
            "init_token": "init-t035",
            "team_name": "List Team",
            "admin_username": "list_admin",
            "admin_password": "ListAdminPassword!2026"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, ahdrs, alogin) = req_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        None,
        Some(json!({
            "identifier": "list_admin",
            "password": "ListAdminPassword!2026"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let admin_cookie = cookie_of(&ahdrs);
    let admin_csrf = alogin["csrf_token"].as_str().unwrap().to_owned();

    // Create 3 projects: Alpha, Beta, SecretGamma
    let (_, _, pa) = req_json(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&admin_cookie),
        origin,
        Some(&admin_csrf),
        Some(json!({ "name": "Alpha", "group_name": "Core" })),
    )
    .await;
    let uid_a = pa["project"]["project_uid"].as_str().unwrap().to_owned();

    let (_, _, pb) = req_json(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&admin_cookie),
        origin,
        Some(&admin_csrf),
        Some(json!({ "name": "Beta", "group_name": "Ops" })),
    )
    .await;
    let uid_b = pb["project"]["project_uid"].as_str().unwrap().to_owned();

    let (_, _, pg) = req_json(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&admin_cookie),
        origin,
        Some(&admin_csrf),
        Some(json!({ "name": "SecretGamma" })),
    )
    .await;
    let uid_g = pg["project"]["project_uid"].as_str().unwrap().to_owned();

    // Create member_two and grant access ONLY to Alpha & Beta
    let (_, _, m2) = req_json(
        &app,
        "POST",
        "/api/v1/auth/admin/users",
        Some(&admin_cookie),
        origin,
        Some(&admin_csrf),
        Some(json!({ "username": "member_two", "password": "MemberTwoPass!2026" })),
    )
    .await;
    let m2_uid = m2["user_uid"].as_str().unwrap().to_owned();

    for puid in [&uid_a, &uid_b] {
        let (st, _, _) = req_json(
            &app,
            "POST",
            &format!("/api/v1/projects/{puid}/members"),
            Some(&admin_cookie),
            origin,
            Some(&admin_csrf),
            Some(json!({ "subject_uid": m2_uid, "role": "editor" })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
    }

    let (st, mhdrs, mlogin) = req_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        None,
        Some(json!({ "identifier": "member_two", "password": "MemberTwoPass!2026" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let m_cookie = cookie_of(&mhdrs);
    let m_csrf = mlogin["csrf_token"].as_str().unwrap().to_owned();

    // Admin stars Alpha (sort 1) and puts Beta at sort 2
    let (st, _, _) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{uid_a}/personal"),
        Some(&admin_cookie),
        origin,
        Some(&admin_csrf),
        Some(json!({ "starred": true, "sort_order": 1 })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _, _) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{uid_b}/personal"),
        Some(&admin_cookie),
        origin,
        Some(&admin_csrf),
        Some(json!({ "starred": false, "sort_order": 2 })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // member_two stars Beta (sort 1) and puts Alpha at sort 2 + records visit on Beta
    let (st, _, _) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{uid_b}/personal"),
        Some(&m_cookie),
        origin,
        Some(&m_csrf),
        Some(json!({ "starred": true, "sort_order": 1, "record_visit": true })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _, _) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{uid_a}/personal"),
        Some(&m_cookie),
        origin,
        Some(&m_csrf),
        Some(json!({ "starred": false, "sort_order": 2 })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // member_two cannot star unauthorized SecretGamma -> 404
    let (st, _, _) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{uid_g}/personal"),
        Some(&m_cookie),
        origin,
        Some(&m_csrf),
        Some(json!({ "starred": true })),
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Verify member_two sees count=2, Beta first (starred=true, visited), Alpha second (starred=false)
    let (_, _, mlist) = req_json(
        &app,
        "GET",
        "/api/v1/projects",
        Some(&m_cookie),
        None,
        None,
        None,
    )
    .await;
    let mp = mlist["projects"].as_array().unwrap();
    assert_eq!(mp.len(), 2);
    assert_eq!(mp[0]["project_uid"], uid_b);
    assert_eq!(mp[0]["starred"], true);
    assert!(mp[0]["last_visited_at_ms"].is_i64());
    assert_eq!(mp[1]["project_uid"], uid_a);
    assert_eq!(mp[1]["starred"], false);

    // Verify Admin's order & stars are untouched (Alpha starred=true, Beta starred=false)
    let (_, _, alist) = req_json(
        &app,
        "GET",
        "/api/v1/projects",
        Some(&admin_cookie),
        None,
        None,
        None,
    )
    .await;
    let ap = alist["projects"].as_array().unwrap();
    assert_eq!(ap.len(), 3);
    let a_alpha = ap.iter().find(|p| p["project_uid"] == uid_a).unwrap();
    let a_beta = ap.iter().find(|p| p["project_uid"] == uid_b).unwrap();
    assert_eq!(a_alpha["starred"], true);
    assert_eq!(a_beta["starred"], false);

    let _ = std::fs::remove_dir_all(&dir);
}

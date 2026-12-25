//! T031 integration tests: V018 user_preferences persistence and /api/v1/preferences default_home API.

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
            45679,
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

#[tokio::test]
async fn t031_default_home_preferences_persistence_and_guards() {
    let nanos = time::OffsetDateTime::now_utc().unix_timestamp_nanos();
    let dir = std::env::temp_dir().join(format!("nookrel-t031-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    let db = DbPool::open(&dir.join("nookrel.db"), 1, 64).unwrap();
    let svc = Arc::new(
        AppServices::new(
            db,
            dir.join("state"),
            Some("init-t031"),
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

    // Unauthenticated rejected
    let (st, _, _) = req_json(&app, "GET", "/api/v1/preferences", None, None, None, None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    // Setup & login
    let (st, _, _) = req_json(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        None,
        Some(json!({
            "init_token": "init-t031",
            "team_name": "Nav Team",
            "admin_username": "nav_admin",
            "admin_password": "NavAdminPassword!2026"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, hdrs, login) = req_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        None,
        Some(json!({
            "identifier": "nav_admin",
            "password": "NavAdminPassword!2026"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let cookie = hdrs
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let csrf = login["csrf_token"].as_str().unwrap().to_owned();

    // Default home is "projects"
    let (st, _, prefs) = req_json(
        &app,
        "GET",
        "/api/v1/preferences",
        Some(&cookie),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(prefs["default_home"], "projects");

    // Missing CSRF rejected
    let (st, _, _) = req_json(
        &app,
        "POST",
        "/api/v1/preferences",
        Some(&cookie),
        origin,
        None,
        Some(json!({ "default_home": "mine" })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Invalid default_home rejected
    let (st, _, _) = req_json(
        &app,
        "POST",
        "/api/v1/preferences",
        Some(&cookie),
        origin,
        Some(&csrf),
        Some(json!({ "default_home": "invalid_tab" })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // Valid switch to "mine" persists
    let (st, _, updated) = req_json(
        &app,
        "POST",
        "/api/v1/preferences",
        Some(&cookie),
        origin,
        Some(&csrf),
        Some(json!({ "default_home": "mine" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(updated["default_home"], "mine");

    let (st, _, reread) = req_json(
        &app,
        "GET",
        "/api/v1/preferences",
        Some(&cookie),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(reread["default_home"], "mine");

    let _ = std::fs::remove_dir_all(&dir);
}

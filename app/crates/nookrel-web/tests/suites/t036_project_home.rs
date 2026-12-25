//! T036 integration tests: project home shared layout (duplicate module kinds with distinct configs,
//! reset to default, viewer cannot edit shared layout) and personal module collapse isolation.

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
            45683,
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
async fn t036_project_home_layout_duplicate_modules_and_personal_collapse_isolation() {
    let nanos = time::OffsetDateTime::now_utc().unix_timestamp_nanos();
    let dir = std::env::temp_dir().join(format!("nookrel-t036-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    let db = DbPool::open(&dir.join("nookrel.db"), 1, 64).unwrap();
    let svc = Arc::new(
        AppServices::new(
            db,
            dir.join("state"),
            Some("init-t036"),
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

    let (_, _, _) = req_json(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        None,
        Some(json!({
            "init_token": "init-t036",
            "team_name": "Home Team",
            "admin_username": "h_admin",
            "admin_password": "HomeAdminPassword!2026"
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
        Some(json!({ "identifier": "h_admin", "password": "HomeAdminPassword!2026" })),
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
        Some(json!({ "name": "Alpha Home" })),
    )
    .await;
    let puid = proj["project"]["project_uid"].as_str().unwrap().to_owned();

    // Add a viewer member
    let (_, _, vuser) = req_json(
        &app,
        "POST",
        "/api/v1/auth/admin/users",
        Some(&admin_cookie),
        origin,
        Some(&admin_csrf),
        Some(json!({ "username": "h_viewer", "password": "HomeViewerPassword!2026" })),
    )
    .await;
    let vuid = vuser["user_uid"].as_str().unwrap().to_owned();
    let (st, _, _) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/members"),
        Some(&admin_cookie),
        origin,
        Some(&admin_csrf),
        Some(json!({ "subject_uid": vuid, "role": "viewer" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (_, vhdrs, vlogin) = req_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        None,
        Some(json!({ "identifier": "h_viewer", "password": "HomeViewerPassword!2026" })),
    )
    .await;
    let v_cookie = cookie_of(&vhdrs);
    let v_csrf = vlogin["csrf_token"].as_str().unwrap().to_owned();

    // Default layout has 7 modules
    let (st, _, def) = req_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/home"),
        Some(&admin_cookie),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(def["modules"].as_array().unwrap().len(), 7);

    // Admin saves layout with TWO differently configured "tables" modules
    let custom_mods = json!({
        "modules": [
            { "module_id": "mod-tables-1", "kind": "tables", "config_label": "Assets View", "width": "half" },
            { "module_id": "mod-tables-2", "kind": "tables", "config_label": "Vendors View", "width": "full" }
        ]
    });
    let (st, _, saved) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/home"),
        Some(&admin_cookie),
        origin,
        Some(&admin_csrf),
        Some(custom_mods.clone()),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(saved["version"], 1);

    // Viewer CANNOT save shared layout (403)
    let (st, _, _) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/home"),
        Some(&v_cookie),
        origin,
        Some(&v_csrf),
        Some(custom_mods),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Viewer CAN personally collapse mod-tables-1 without affecting admin!
    let (st, _, _) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/home/collapse"),
        Some(&v_cookie),
        origin,
        Some(&v_csrf),
        Some(json!({ "module_id": "mod-tables-1", "collapsed": true })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (_, _, v_home) = req_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/home"),
        Some(&v_cookie),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(v_home["collapsed_ids"], json!(["mod-tables-1"]));

    let (_, _, a_home) = req_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/home"),
        Some(&admin_cookie),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(a_home["collapsed_ids"], json!([]));
    assert_eq!(a_home["modules"].as_array().unwrap().len(), 2);

    // Reset to default restores 7 modules
    let (st, _, reset) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/home/reset"),
        Some(&admin_cookie),
        origin,
        Some(&admin_csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(reset["modules"].as_array().unwrap().len(), 7);

    let _ = std::fs::remove_dir_all(&dir);
}

//! T033 integration tests: team role promotion/demotion, can_create_project toggle,
//! last-admin protection, immediate cross-device permission enforcement, and member 403 rejection.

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
            45680,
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
async fn t033_role_changes_take_effect_immediately_and_block_member_direct_calls() {
    let nanos = time::OffsetDateTime::now_utc().unix_timestamp_nanos();
    let dir = std::env::temp_dir().join(format!("nookrel-t033-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    let db = DbPool::open(&dir.join("nookrel.db"), 1, 64).unwrap();
    let svc = Arc::new(
        AppServices::new(
            db,
            dir.join("state"),
            Some("init-t033"),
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
    let (st, _, setup) = req_json(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        None,
        Some(json!({
            "init_token": "init-t033",
            "team_name": "Settings Team",
            "admin_username": "root_boss",
            "admin_password": "RootBossPassword!2026"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let admin_uid = setup["admin_user_uid"].as_str().unwrap().to_owned();

    let (st, ahdrs, alogin) = req_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        None,
        Some(json!({
            "identifier": "root_boss",
            "password": "RootBossPassword!2026"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let admin_cookie = cookie_of(&ahdrs);
    let admin_csrf = alogin["csrf_token"].as_str().unwrap().to_owned();

    // Last admin cannot demote self
    let (st, _, last_err) = req_json(
        &app,
        "POST",
        "/api/v1/admin/members/role",
        Some(&admin_cookie),
        origin,
        Some(&admin_csrf),
        Some(json!({ "target_user_uid": admin_uid, "team_role": "member" })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(last_err["code"], "LAST_ADMIN_PROTECTED");

    // Create member & login on second device
    let (st, _, mcreate) = req_json(
        &app,
        "POST",
        "/api/v1/auth/admin/users",
        Some(&admin_cookie),
        origin,
        Some(&admin_csrf),
        Some(json!({
            "username": "normal_dev",
            "password": "NormalDevPassword!2026"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let member_uid = mcreate["user_uid"].as_str().unwrap().to_owned();

    let (st, mhdrs, mlogin) = req_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        None,
        Some(json!({
            "identifier": "normal_dev",
            "password": "NormalDevPassword!2026"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let member_cookie = cookie_of(&mhdrs);
    let member_csrf = mlogin["csrf_token"].as_str().unwrap().to_owned();

    // Normal member direct call to admin role API -> 403
    let (st, _, _) = req_json(
        &app,
        "POST",
        "/api/v1/admin/members/role",
        Some(&member_cookie),
        origin,
        Some(&member_csrf),
        Some(json!({ "target_user_uid": member_uid, "team_role": "root_admin" })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Admin grants can_create_project to member -> member immediately sees can_create_project = true
    let (st, _, _) = req_json(
        &app,
        "POST",
        "/api/v1/admin/members/role",
        Some(&admin_cookie),
        origin,
        Some(&admin_csrf),
        Some(json!({ "target_user_uid": member_uid, "can_create_project": true })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, mstatus) = req_json(
        &app,
        "GET",
        "/api/v1/auth/status",
        Some(&member_cookie),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(mstatus["user"]["can_create_project"], true);

    // Admin promotes member to root_admin -> member immediately accesses /api/v1/auth/admin/users
    let (st, _, _) = req_json(
        &app,
        "POST",
        "/api/v1/admin/members/role",
        Some(&admin_cookie),
        origin,
        Some(&admin_csrf),
        Some(json!({ "target_user_uid": member_uid, "team_role": "root_admin" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, m_list) = req_json(
        &app,
        "GET",
        "/api/v1/auth/admin/users",
        Some(&member_cookie),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(m_list["users"].as_array().unwrap().len(), 2);

    // Admin demotes member back -> demotion revokes old privileged session (401);
    // re-login receives member role and gets 403 on admin endpoint!
    let (st, _, _) = req_json(
        &app,
        "POST",
        "/api/v1/admin/members/role",
        Some(&admin_cookie),
        origin,
        Some(&admin_csrf),
        Some(json!({ "target_user_uid": member_uid, "team_role": "member" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, _) = req_json(
        &app,
        "GET",
        "/api/v1/auth/admin/users",
        Some(&member_cookie),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    let (st, mhdrs2, _) = req_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        None,
        Some(json!({
            "identifier": "normal_dev",
            "password": "NormalDevPassword!2026"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let member_cookie2 = cookie_of(&mhdrs2);

    let (st, _, _) = req_json(
        &app,
        "GET",
        "/api/v1/auth/admin/users",
        Some(&member_cookie2),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    let _ = std::fs::remove_dir_all(&dir);
}

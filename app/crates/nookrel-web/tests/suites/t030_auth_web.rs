//! T030 integration tests for HTTP auth, onboarding, password/identifier management,
//! session device management, bilingual locale preference, and host-local owner recovery.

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

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let nanos = time::OffsetDateTime::now_utc().unix_timestamp_nanos();
    let dir = std::env::temp_dir().join(format!("nookrel-t030-{tag}-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

async fn build_test_app(tag: &str) -> (axum::Router, std::path::PathBuf, Arc<AppServices>) {
    let dir = temp_dir(tag);
    let db = DbPool::open(&dir.join("nookrel.db"), 1, 64).unwrap();
    let services = Arc::new(
        AppServices::new(
            db,
            dir.join("state"),
            Some("owner-secret-token-2026"),
            false,
            Some("http://127.0.0.1:8080".to_owned()),
            None,
        )
        .await
        .unwrap(),
    );
    let state = WebState {
        services: Some(services.clone()),
        ..WebState::default()
    };
    (build_router_with_state(state), dir, services)
}

#[allow(clippy::too_many_arguments)]
async fn send_json(
    app: &axum::Router,
    method: &str,
    path: &str,
    peer: IpAddr,
    cookie: Option<&str>,
    origin: Option<&str>,
    csrf: Option<&str>,
    extra_header: Option<(&str, &str)>,
    body: Option<Value>,
) -> (StatusCode, axum::http::HeaderMap, Value) {
    let mut builder = Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, "127.0.0.1:8080");
    if let Some(c) = cookie {
        builder = builder.header(header::COOKIE, c);
    }
    if let Some(o) = origin {
        builder = builder.header(header::ORIGIN, o);
    }
    if let Some(t) = csrf {
        builder = builder.header("x-csrf-token", t);
    }
    if let Some((k, v)) = extra_header {
        builder = builder.header(k, v);
    }
    let req = if let Some(b) = body {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
        builder.body(Body::from(b.to_string())).unwrap()
    } else {
        builder.body(Body::empty()).unwrap()
    };
    let mut req = req;
    req.extensions_mut()
        .insert(ConnectInfo(PeerAddr(SocketAddr::new(peer, 45678))));
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let val = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, headers, val)
}

fn cookie_pair(headers: &axum::http::HeaderMap) -> String {
    let raw = headers
        .get(header::SET_COOKIE)
        .expect("missing Set-Cookie")
        .to_str()
        .unwrap();
    raw.split(';').next().unwrap().to_owned()
}

#[tokio::test]
async fn t030_full_auth_onboarding_sessions_and_local_recovery() {
    let (app, dir, services) = build_test_app("full").await;
    let loopback = IpAddr::V4(Ipv4Addr::LOCALHOST);
    let public_ip = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 10));
    let origin = Some("http://127.0.0.1:8080");

    // 1. Fresh instance status: default zh-CN, uninitialized, public registration off
    let (st, _, status_body) = send_json(
        &app,
        "GET",
        "/api/v1/auth/status",
        loopback,
        None,
        None,
        None,
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(status_body["initialized"], false);
    assert_eq!(status_body["default_locale"], "zh-CN");
    assert_eq!(status_body["public_registration_enabled"], false);

    // Public registration rejected
    let (st, _, reg_body) = send_json(
        &app,
        "POST",
        "/api/v1/auth/public-register",
        loopback,
        None,
        None,
        None,
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(reg_body["code"], "PUBLIC_REGISTRATION_DISABLED");

    // 2. Setup rejects wrong token, succeeds with valid token and saves visitor locale "en"
    let (st, _, _) = send_json(
        &app,
        "POST",
        "/api/v1/auth/setup",
        loopback,
        None,
        None,
        None,
        None,
        Some(json!({
            "init_token": "wrong-token",
            "team_name": "Nookrel Alpha",
            "admin_username": "admin_one",
            "admin_email": "admin@example.test",
            "admin_password": "StrongAdminPassword!2026",
            "visitor_locale": "en"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    let (st, _, setup_body) = send_json(
        &app,
        "POST",
        "/api/v1/auth/setup",
        loopback,
        None,
        None,
        None,
        None,
        Some(json!({
            "init_token": "owner-secret-token-2026",
            "team_name": "Nookrel Alpha",
            "admin_username": "admin_one",
            "admin_email": "admin@example.test",
            "admin_password": "StrongAdminPassword!2026",
            "visitor_locale": "en"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(setup_body["saved_locale"], "en");
    let recovery_cred = setup_body["recovery_credential_once"]
        .as_str()
        .unwrap()
        .to_owned();

    // Repeat setup rejected
    let (st, _, _) = send_json(
        &app,
        "POST",
        "/api/v1/auth/setup",
        loopback,
        None,
        None,
        None,
        None,
        Some(json!({
            "init_token": "owner-secret-token-2026",
            "team_name": "Second",
            "admin_username": "admin_two",
            "admin_password": "StrongAdminPassword!2026"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);

    // 3. Login with wrong password -> 401, then username -> 200 (saved locale "en" overrides visitor "zh-CN")
    let (st, _, _) = send_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        loopback,
        None,
        None,
        None,
        None,
        Some(json!({
            "identifier": "admin_one",
            "password": "WrongPassword!2026",
            "visitor_locale": "zh-CN"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    let (st, hdrs, login_body) = send_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        loopback,
        None,
        None,
        None,
        None,
        Some(json!({
            "identifier": "admin_one",
            "password": "StrongAdminPassword!2026",
            "visitor_locale": "zh-CN",
            "device_label": "device-A"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(login_body["effective_locale"], "en");
    let admin_cookie_a = cookie_pair(&hdrs);
    let admin_csrf_a = login_body["csrf_token"].as_str().unwrap().to_owned();

    // Login via bound email on device-B
    let (st, hdrs_b, login_b) = send_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        loopback,
        None,
        None,
        None,
        None,
        Some(json!({
            "identifier": "ADMIN@example.test",
            "password": "StrongAdminPassword!2026",
            "device_label": "device-B"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let admin_cookie_b = cookie_pair(&hdrs_b);
    let session_b_uid = login_b["session_uid"].as_str().unwrap().to_owned();

    // 4. CSRF & Origin enforcement on locale update, then cross-device inheritance
    let (st, _, _) = send_json(
        &app,
        "POST",
        "/api/v1/auth/locale",
        loopback,
        Some(&admin_cookie_a),
        Some("https://evil.example"),
        Some(&admin_csrf_a),
        None,
        Some(json!({ "locale": "zh-CN" })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    let (st, _, loc_body) = send_json(
        &app,
        "POST",
        "/api/v1/auth/locale",
        loopback,
        Some(&admin_cookie_a),
        origin,
        Some(&admin_csrf_a),
        None,
        Some(json!({ "locale": "zh-CN" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(loc_body["locale"], "zh-CN");

    // List sessions shows 2 devices; revoke device-B from device-A
    let (st, _, sess_list) = send_json(
        &app,
        "GET",
        "/api/v1/auth/sessions",
        loopback,
        Some(&admin_cookie_a),
        None,
        None,
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(sess_list["sessions"].as_array().unwrap().len(), 2);

    let (st, _, _) = send_json(
        &app,
        "POST",
        "/api/v1/auth/sessions/revoke",
        loopback,
        Some(&admin_cookie_a),
        origin,
        Some(&admin_csrf_a),
        None,
        Some(json!({ "session_uid": session_b_uid })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Device-B cookie is now rejected
    let (st, _, _) = send_json(
        &app,
        "GET",
        "/api/v1/auth/sessions",
        loopback,
        Some(&admin_cookie_b),
        None,
        None,
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    // 5. Admin creates member (no mail), issues temp password, forced password change
    let (st, _, created_m) = send_json(
        &app,
        "POST",
        "/api/v1/auth/admin/users",
        loopback,
        Some(&admin_cookie_a),
        origin,
        Some(&admin_csrf_a),
        None,
        Some(json!({
            "username": "member_no_mail",
            "password": "InitialMemberPassword!2026"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let member_uid = created_m["user_uid"].as_str().unwrap().to_owned();

    let (st, _, temp_res) = send_json(
        &app,
        "POST",
        "/api/v1/auth/admin/temp-password",
        loopback,
        Some(&admin_cookie_a),
        origin,
        Some(&admin_csrf_a),
        None,
        Some(json!({ "target_user_uid": member_uid })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let temp_pwd = temp_res["temp_password_once"].as_str().unwrap().to_owned();

    // Member logs in with temp password -> must_change_password = true
    let (st, m_hdrs, m_login) = send_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        loopback,
        None,
        None,
        None,
        None,
        Some(json!({
            "identifier": "member_no_mail",
            "password": temp_pwd,
            "visitor_locale": "en"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(m_login["user"]["must_change_password"], true);
    let m_cookie = cookie_pair(&m_hdrs);
    let m_csrf = m_login["csrf_token"].as_str().unwrap().to_owned();

    // Normal sessions list blocked until password changed
    let (st, _, blk) = send_json(
        &app,
        "GET",
        "/api/v1/auth/sessions",
        loopback,
        Some(&m_cookie),
        None,
        None,
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(blk["code"], "PASSWORD_CHANGE_REQUIRED");

    // Forced password change succeeds
    let (st, _, _) = send_json(
        &app,
        "POST",
        "/api/v1/auth/password/change",
        loopback,
        Some(&m_cookie),
        origin,
        Some(&m_csrf),
        None,
        Some(json!({
            "current_password": temp_pwd,
            "new_password": "FreshMemberPassword!2026"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // 6. Invite creation & target-bound acceptance
    let (st, _, inv_body) = send_json(
        &app,
        "POST",
        "/api/v1/auth/admin/invites",
        loopback,
        Some(&admin_cookie_a),
        origin,
        Some(&admin_csrf_a),
        None,
        Some(json!({ "target_username": "invited_bob" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let inv_token = inv_body["raw_token_once"].as_str().unwrap().to_owned();

    // Wrong username rejected
    let (st, _, _) = send_json(
        &app,
        "POST",
        "/api/v1/auth/invites/accept",
        loopback,
        None,
        None,
        None,
        None,
        Some(json!({
            "token": inv_token,
            "username": "wrong_person",
            "password": "InvitedUserPass!2026"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // Correct username accepted
    let (st, _, _) = send_json(
        &app,
        "POST",
        "/api/v1/auth/invites/accept",
        loopback,
        None,
        None,
        None,
        None,
        Some(json!({
            "token": inv_token,
            "username": "invited_bob",
            "password": "InvitedUserPass!2026",
            "visitor_locale": "en"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    // 7. Local owner recovery: public IP rejected, proxied loopback rejected, missing permit rejected, valid permit succeeds
    let recover_payload = json!({
        "target_username": "admin_one",
        "recovery_credential": recovery_cred,
        "new_password": "RecoveredAdminPassword!2026"
    });
    let (st, _, r_pub) = send_json(
        &app,
        "POST",
        "/api/v1/local/owner-recover",
        public_ip,
        None,
        None,
        None,
        None,
        Some(recover_payload.clone()),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(r_pub["code"], "LOCAL_HOST_ONLY");

    let (st, _, r_proxied) = send_json(
        &app,
        "POST",
        "/api/v1/local/owner-recover",
        loopback,
        None,
        None,
        None,
        Some(("x-forwarded-for", "203.0.113.10")),
        Some(recover_payload.clone()),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(r_proxied["code"], "LOCAL_HOST_ONLY");

    let (st, _, r_no_permit) = send_json(
        &app,
        "POST",
        "/api/v1/local/owner-recover",
        loopback,
        None,
        None,
        None,
        None,
        Some(recover_payload.clone()),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(r_no_permit["code"], "HOST_CONTROL_REQUIRED");

    // Write host-local recovery.permit file and execute valid recovery
    let permit_path = services.governance.host_recovery_permit_path();
    std::fs::create_dir_all(permit_path.parent().unwrap()).unwrap();
    std::fs::write(&permit_path, "host-approved").unwrap();

    let (st, _, r_ok) = send_json(
        &app,
        "POST",
        "/api/v1/local/owner-recover",
        loopback,
        None,
        None,
        None,
        None,
        Some(recover_payload.clone()),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        r_ok["next_recovery_credential_once"]
            .as_str()
            .unwrap()
            .len()
            > 16
    );

    // Old admin session is now invalidated by auth_generation bump
    let (st, _, _) = send_json(
        &app,
        "GET",
        "/api/v1/auth/sessions",
        loopback,
        Some(&admin_cookie_a),
        None,
        None,
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    // New password logs in cleanly
    let (st, _, _) = send_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        loopback,
        None,
        None,
        None,
        None,
        Some(json!({
            "identifier": "admin_one",
            "password": "RecoveredAdminPassword!2026"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let _ = std::fs::remove_dir_all(&dir);
}

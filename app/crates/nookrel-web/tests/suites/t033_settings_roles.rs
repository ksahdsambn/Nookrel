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

#[tokio::test]
async fn t033_root_admin_can_create_admins_members_invites_and_reenable_accounts() {
    let nanos = time::OffsetDateTime::now_utc().unix_timestamp_nanos();
    let dir = std::env::temp_dir().join(format!("nookrel-t033-create-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    let db = DbPool::open(&dir.join("nookrel.db"), 1, 64).unwrap();
    let svc = Arc::new(
        AppServices::new(
            db,
            dir.join("state"),
            Some("init-t033-c"),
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

    // Setup initial root_admin
    let (st, _, _) = req_json(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        None,
        Some(json!({
            "init_token": "init-t033-c",
            "team_name": "Admin Power Team",
            "admin_username": "nookrel_owner",
            "admin_password": "OwnerPassword!2026"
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
            "identifier": "nookrel_owner",
            "password": "OwnerPassword!2026"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let owner_cookie = cookie_of(&ahdrs);
    let owner_csrf = alogin["csrf_token"].as_str().unwrap().to_owned();

    // 1. Initial root_admin creates a second root_admin
    let (st, _, a2) = req_json(
        &app,
        "POST",
        "/api/v1/auth/admin/users",
        Some(&owner_cookie),
        origin,
        Some(&owner_csrf),
        Some(json!({
            "username": "co_admin",
            "email": "coadmin@example.test",
            "password": "CoAdminPassword!2026",
            "team_role": "root_admin",
            "can_create_project": false
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(a2["team_role"], "root_admin");
    assert_eq!(a2["can_create_project"], true);

    // 2. Newly created root_admin logs in and creates a third root_admin + members
    let (st, a2hdrs, a2login) = req_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        None,
        Some(json!({
            "identifier": "co_admin",
            "password": "CoAdminPassword!2026"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let a2_cookie = cookie_of(&a2hdrs);
    let a2_csrf = a2login["csrf_token"].as_str().unwrap().to_owned();

    let (st, _, a3) = req_json(
        &app,
        "POST",
        "/api/v1/auth/admin/users",
        Some(&a2_cookie),
        origin,
        Some(&a2_csrf),
        Some(json!({
            "username": "third_admin",
            "password": "ThirdAdminPassword!2026",
            "team_role": "root_admin"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(a3["team_role"], "root_admin");
    assert_eq!(a3["can_create_project"], true);
    let third_admin_uid = a3["user_uid"].as_str().unwrap().to_owned();

    let (st, _, m_creator) = req_json(
        &app,
        "POST",
        "/api/v1/auth/admin/users",
        Some(&a2_cookie),
        origin,
        Some(&a2_csrf),
        Some(json!({
            "username": "member_creator",
            "password": "MemberCreatorPass!2026",
            "team_role": "member",
            "can_create_project": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(m_creator["team_role"], "member");
    assert_eq!(m_creator["can_create_project"], true);
    let member_creator_uid = m_creator["user_uid"].as_str().unwrap().to_owned();

    let (st, _, m_plain) = req_json(
        &app,
        "POST",
        "/api/v1/auth/admin/users",
        Some(&a2_cookie),
        origin,
        Some(&a2_csrf),
        Some(json!({
            "username": "member_plain",
            "password": "MemberPlainPass!2026",
            "team_role": "member",
            "can_create_project": false
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(m_plain["team_role"], "member");
    assert_eq!(m_plain["can_create_project"], false);

    let (st, _, users_list) = req_json(
        &app,
        "GET",
        "/api/v1/auth/admin/users",
        Some(&a2_cookie),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let arr = users_list["users"].as_array().unwrap();
    assert_eq!(arr.len(), 5);
    let find_user = |uname: &str| arr.iter().find(|u| u["username_norm"] == uname).unwrap();
    assert_eq!(find_user("co_admin")["team_role"], "root_admin");
    assert_eq!(find_user("co_admin")["can_create_project"], true);
    assert_eq!(find_user("third_admin")["team_role"], "root_admin");
    assert_eq!(find_user("member_creator")["team_role"], "member");
    assert_eq!(find_user("member_creator")["can_create_project"], true);
    assert_eq!(find_user("member_plain")["team_role"], "member");
    assert_eq!(find_user("member_plain")["can_create_project"], false);

    // 3. Invalid team_role rejected on both create-user and create-invite
    let (st, _, bad_u) = req_json(
        &app,
        "POST",
        "/api/v1/auth/admin/users",
        Some(&owner_cookie),
        origin,
        Some(&owner_csrf),
        Some(json!({
            "username": "bad_role_user",
            "password": "BadRolePassword!2026",
            "team_role": "superadmin"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(bad_u["code"], "INVALID_INPUT");

    let (st, _, bad_i) = req_json(
        &app,
        "POST",
        "/api/v1/auth/admin/invites",
        Some(&owner_cookie),
        origin,
        Some(&owner_csrf),
        Some(json!({
            "target_username": "bad_role_invitee",
            "team_role": "superadmin"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(bad_i["code"], "INVALID_INPUT");

    // 4. Regular member (even with can_create_project=true) cannot create users, invites, or re-enable accounts
    let (st, mhdrs, mlogin) = req_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        None,
        Some(json!({
            "identifier": "member_creator",
            "password": "MemberCreatorPass!2026"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let m_cookie = cookie_of(&mhdrs);
    let m_csrf = mlogin["csrf_token"].as_str().unwrap().to_owned();

    for (path, payload) in [
        (
            "/api/v1/auth/admin/users",
            json!({
                "username": "unauth_user",
                "password": "UnauthPassword!2026",
                "team_role": "member"
            }),
        ),
        (
            "/api/v1/auth/admin/invites",
            json!({
                "target_username": "unauth_inv",
                "team_role": "root_admin"
            }),
        ),
        (
            "/api/v1/admin/members/enable",
            json!({ "target_user_uid": member_creator_uid }),
        ),
    ] {
        let (st, _, _) = req_json(
            &app,
            "POST",
            path,
            Some(&m_cookie),
            origin,
            Some(&m_csrf),
            Some(payload),
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN, "expected 403 for {path}");
    }

    // 5. root_admin creates an invite with team_role = "root_admin" -> invitee accepts and gains admin access
    let (st, _, inv) = req_json(
        &app,
        "POST",
        "/api/v1/auth/admin/invites",
        Some(&owner_cookie),
        origin,
        Some(&owner_csrf),
        Some(json!({
            "target_username": "invited_admin",
            "team_role": "root_admin"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(inv["team_role"], "root_admin");
    let inv_token = inv["raw_token_once"].as_str().unwrap().to_owned();

    let (st, _, acc) = req_json(
        &app,
        "POST",
        "/api/v1/auth/invites/accept",
        None,
        None,
        None,
        Some(json!({
            "token": inv_token,
            "username": "invited_admin",
            "password": "InvitedAdminPass!2026"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(acc["team_role"], "root_admin");
    assert_eq!(acc["can_create_project"], true);

    let (st, iahdrs, _) = req_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        None,
        Some(json!({
            "identifier": "invited_admin",
            "password": "InvitedAdminPass!2026"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let ia_cookie = cookie_of(&iahdrs);
    let (st, _, _) = req_json(
        &app,
        "GET",
        "/api/v1/auth/admin/users",
        Some(&ia_cookie),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // 6. Disable regular member -> login fails; re-enable -> login succeeds again
    let (st, _, _) = req_json(
        &app,
        "POST",
        "/api/v1/admin/members/disable",
        Some(&owner_cookie),
        origin,
        Some(&owner_csrf),
        Some(json!({ "target_user_uid": member_creator_uid })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, _) = req_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        None,
        Some(json!({
            "identifier": "member_creator",
            "password": "MemberCreatorPass!2026"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    let (st, _, _) = req_json(
        &app,
        "POST",
        "/api/v1/admin/members/enable",
        Some(&owner_cookie),
        origin,
        Some(&owner_csrf),
        Some(json!({ "target_user_uid": member_creator_uid })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, _) = req_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        None,
        Some(json!({
            "identifier": "member_creator",
            "password": "MemberCreatorPass!2026"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // 7. Updating role with team_role="root_admin" and can_create_project=false keeps can_create_project=true
    let (st, _, updated_admin) = req_json(
        &app,
        "POST",
        "/api/v1/admin/members/role",
        Some(&owner_cookie),
        origin,
        Some(&owner_csrf),
        Some(json!({
            "target_user_uid": third_admin_uid,
            "team_role": "root_admin",
            "can_create_project": false
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(updated_admin["user"]["team_role"], "root_admin");
    assert_eq!(updated_admin["user"]["can_create_project"], true);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn t033_root_admin_permanently_deletes_member_with_atomic_handover() {
    let nanos = time::OffsetDateTime::now_utc().unix_timestamp_nanos();
    let dir = std::env::temp_dir().join(format!("nookrel-t033-del-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    let db = DbPool::open(&dir.join("nookrel.db"), 1, 64).unwrap();
    let svc = Arc::new(
        AppServices::new(
            db,
            dir.join("state"),
            Some("init-t033-del"),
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

    let (st, _, setup) = req_json(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        None,
        Some(json!({
            "init_token": "init-t033-del",
            "team_name": "Delete Team",
            "admin_username": "del_root",
            "admin_password": "DelRootPassword!2026"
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
        Some(json!({ "identifier": "del_root", "password": "DelRootPassword!2026" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let admin_cookie = cookie_of(&ahdrs);
    let admin_csrf = alogin["csrf_token"].as_str().unwrap().to_owned();

    // Member with project-creation right
    let (st, _, created) = req_json(
        &app,
        "POST",
        "/api/v1/auth/admin/users",
        Some(&admin_cookie),
        origin,
        Some(&admin_csrf),
        Some(json!({
            "username": "doomed_dev",
            "email": "doomed@example.com",
            "password": "DoomedDevPassword!2026",
            "can_create_project": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let member_uid = created["user_uid"].as_str().unwrap().to_owned();

    let (st, mhdrs, mlogin) = req_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        None,
        Some(json!({ "identifier": "doomed_dev", "password": "DoomedDevPassword!2026" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let member_cookie = cookie_of(&mhdrs);
    let member_csrf = mlogin["csrf_token"].as_str().unwrap().to_owned();

    // Member owns a project, an open task and an Agent
    let (st, _, proj) = req_json(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&member_cookie),
        origin,
        Some(&member_csrf),
        Some(json!({ "name": "Doomed Proj" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let puid = proj["project"]["project_uid"].as_str().unwrap().to_owned();

    let (st, _, task) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tasks"),
        Some(&member_cookie),
        origin,
        Some(&member_csrf),
        Some(json!({ "title": "Doomed Open Task", "assignee_uid": member_uid })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let task_uid = task["task_uid"].as_str().unwrap().to_owned();

    let (st, _, agent) = req_json(
        &app,
        "POST",
        "/api/v1/agents",
        Some(&admin_cookie),
        origin,
        Some(&admin_csrf),
        Some(json!({
            "display_name": "DoomedBot",
            "responsibility": "Ownership transfer check",
            "owner_user_uid": member_uid,
            "rest_enabled": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let agent_uid = agent["agent_uid"].as_str().unwrap().to_owned();

    // Non-admin cannot delete anyone
    let (st, _, _) = req_json(
        &app,
        "POST",
        "/api/v1/admin/members/delete",
        Some(&member_cookie),
        origin,
        Some(&member_csrf),
        Some(json!({ "target_user_uid": admin_uid })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Missing CSRF is rejected
    let (st, _, _) = req_json(
        &app,
        "POST",
        "/api/v1/admin/members/delete",
        Some(&admin_cookie),
        origin,
        None,
        Some(json!({ "target_user_uid": member_uid })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Admin cannot delete self
    let (st, _, self_err) = req_json(
        &app,
        "POST",
        "/api/v1/admin/members/delete",
        Some(&admin_cookie),
        origin,
        Some(&admin_csrf),
        Some(json!({ "target_user_uid": admin_uid })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(self_err["code"], "CANNOT_DELETE_SELF");

    // Unknown user -> 404
    let (st, _, _) = req_json(
        &app,
        "POST",
        "/api/v1/admin/members/delete",
        Some(&admin_cookie),
        origin,
        Some(&admin_csrf),
        Some(json!({ "target_user_uid": "usr_does_not_exist" })),
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Delete the member
    let (st, _, del) = req_json(
        &app,
        "POST",
        "/api/v1/admin/members/delete",
        Some(&admin_cookie),
        origin,
        Some(&admin_csrf),
        Some(json!({ "target_user_uid": member_uid })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "delete failed: {del}");
    assert_eq!(del["deleted_user_uid"], member_uid);

    // Old session is dead, login no longer possible
    let (st, _, _) = req_json(
        &app,
        "GET",
        "/api/v1/projects",
        Some(&member_cookie),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    let (st, _, _) = req_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        None,
        Some(json!({ "identifier": "doomed_dev", "password": "DoomedDevPassword!2026" })),
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    // Gone from the member list
    let (st, _, list) = req_json(
        &app,
        "GET",
        "/api/v1/auth/admin/users",
        Some(&admin_cookie),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        list["users"]
            .as_array()
            .unwrap()
            .iter()
            .all(|u| u["user_uid"] != member_uid.as_str())
    );

    // Work handed over to the acting admin; authorship preserved; project still manageable
    let (st, _, task_after) = req_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tasks/{task_uid}"),
        Some(&admin_cookie),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(task_after["assignee_uid"], admin_uid);
    assert_eq!(task_after["created_by_uid"], member_uid);

    let (st, _, agents) = req_json(
        &app,
        "GET",
        "/api/v1/agents",
        Some(&admin_cookie),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let moved = agents["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["agent_uid"] == agent_uid.as_str())
        .expect("agent must survive member deletion");
    assert_eq!(moved["owner_user_uid"], admin_uid);

    // Username and email are free again; the old uid stays deleted
    let (st, _, _) = req_json(
        &app,
        "POST",
        "/api/v1/auth/admin/users",
        Some(&admin_cookie),
        origin,
        Some(&admin_csrf),
        Some(json!({
            "username": "doomed_dev",
            "email": "doomed@example.com",
            "password": "DoomedDevPassword!2026"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let (st, _, _) = req_json(
        &app,
        "POST",
        "/api/v1/admin/members/delete",
        Some(&admin_cookie),
        origin,
        Some(&admin_csrf),
        Some(json!({ "target_user_uid": member_uid })),
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    let _ = std::fs::remove_dir_all(&dir);
}

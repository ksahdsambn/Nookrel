//! T034 integration tests: blank project creation (duplicate names with independent UIDs,
//! private default, creator becomes project_admin), project role management, invite pre-granted
//! project scopes (accept vs revoke), non-member isolation, and registered Agent project grants.

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode, header};
use nookrel_adapters::agent_identity::AgentIdentityService;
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
            45681,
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
async fn t034_projects_duplicate_names_private_isolation_invite_grants_and_agent_auth() {
    let nanos = time::OffsetDateTime::now_utc().unix_timestamp_nanos();
    let dir = std::env::temp_dir().join(format!("nookrel-t034-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    let db = DbPool::open(&dir.join("nookrel.db"), 1, 64).unwrap();
    let svc = Arc::new(
        AppServices::new(
            db.clone(),
            dir.join("state"),
            Some("init-t034"),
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

    // Setup admin & login
    let (st, _, _) = req_json(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        None,
        Some(json!({
            "init_token": "init-t034",
            "team_name": "Proj Team",
            "admin_username": "proj_admin",
            "admin_password": "ProjAdminPassword!2026"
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
            "identifier": "proj_admin",
            "password": "ProjAdminPassword!2026"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let admin_cookie = cookie_of(&ahdrs);
    let admin_csrf = alogin["csrf_token"].as_str().unwrap().to_owned();

    // 1. Create TWO projects with the exact same name -> independent project_uid, visibility=private, my_role=project_admin
    let (st, _, p1) = req_json(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&admin_cookie),
        origin,
        Some(&admin_csrf),
        Some(json!({
            "name": "Server Ops",
            "description": "Primary cluster",
            "icon": "server",
            "color": "#0f766e",
            "timezone": "Asia/Shanghai"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let p1_uid = p1["project"]["project_uid"].as_str().unwrap().to_owned();
    assert_eq!(p1["project"]["visibility"], "private");
    assert_eq!(p1["project"]["my_role"], "project_admin");

    let (st, _, p2) = req_json(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&admin_cookie),
        origin,
        Some(&admin_csrf),
        Some(json!({ "name": "Server Ops" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let p2_uid = p2["project"]["project_uid"].as_str().unwrap().to_owned();
    assert_ne!(p1_uid, p2_uid);

    // 2. Create an outsider member (no create_project permission, no project memberships)
    let (st, _, _) = req_json(
        &app,
        "POST",
        "/api/v1/auth/admin/users",
        Some(&admin_cookie),
        origin,
        Some(&admin_csrf),
        Some(json!({
            "username": "outsider_bob",
            "password": "OutsiderBobPassword!2026"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, ohdrs, ologin) = req_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        None,
        Some(json!({
            "identifier": "outsider_bob",
            "password": "OutsiderBobPassword!2026"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let outsider_cookie = cookie_of(&ohdrs);
    let outsider_csrf = ologin["csrf_token"].as_str().unwrap().to_owned();

    // Outsider cannot create project without team can_create_project
    let (st, _, _) = req_json(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&outsider_cookie),
        origin,
        Some(&outsider_csrf),
        Some(json!({ "name": "Unauthorized Proj" })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Outsider sees 0 projects and gets 404 on direct project GET
    let (st, _, olist) = req_json(
        &app,
        "GET",
        "/api/v1/projects",
        Some(&outsider_cookie),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(olist["projects"].as_array().unwrap().len(), 0);

    let (st, _, _) = req_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{p1_uid}"),
        Some(&outsider_cookie),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // 3. Invite pre-granted ONLY to p1 (role=editor); second invite revoked before accept
    let (st, _, inv1) = req_json(
        &app,
        "POST",
        "/api/v1/auth/admin/invites",
        Some(&admin_cookie),
        origin,
        Some(&admin_csrf),
        Some(json!({
            "target_username": "invited_editor",
            "project_grants": [{ "project_uid": p1_uid, "role": "editor" }]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let tok1 = inv1["raw_token_once"].as_str().unwrap().to_owned();

    let (st, _, acc1) = req_json(
        &app,
        "POST",
        "/api/v1/auth/invites/accept",
        None,
        None,
        None,
        Some(json!({
            "token": tok1,
            "username": "invited_editor",
            "password": "InvitedEditorPass!2026"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(acc1["granted_projects"], 1);

    let (st, ehdrs, _) = req_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        None,
        Some(json!({
            "identifier": "invited_editor",
            "password": "InvitedEditorPass!2026"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let ed_cookie = cookie_of(&ehdrs);

    // Invited editor sees ONLY p1 (editor), NOT p2!
    let (st, _, elist) = req_json(
        &app,
        "GET",
        "/api/v1/projects",
        Some(&ed_cookie),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let eprojs = elist["projects"].as_array().unwrap();
    assert_eq!(eprojs.len(), 1);
    assert_eq!(eprojs[0]["project_uid"], p1_uid);
    assert_eq!(eprojs[0]["my_role"], "editor");

    // Revoked invite cannot join
    let (st, _, inv2) = req_json(
        &app,
        "POST",
        "/api/v1/auth/admin/invites",
        Some(&admin_cookie),
        origin,
        Some(&admin_csrf),
        Some(json!({
            "target_username": "revoked_user",
            "project_grants": [{ "project_uid": p1_uid, "role": "viewer" }]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let inv2_uid = inv2["invite_uid"].as_str().unwrap().to_owned();
    let tok2 = inv2["raw_token_once"].as_str().unwrap().to_owned();

    let (st, _, _) = req_json(
        &app,
        "POST",
        "/api/v1/auth/admin/invites/revoke",
        Some(&admin_cookie),
        origin,
        Some(&admin_csrf),
        Some(json!({ "invite_uid": inv2_uid })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, _) = req_json(
        &app,
        "POST",
        "/api/v1/auth/invites/accept",
        None,
        None,
        None,
        Some(json!({
            "token": tok2,
            "username": "revoked_user",
            "password": "RevokedUserPass!2026"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // 4. Register test Agent via T023 AgentIdentityService and grant scoped access to p1
    let agent_svc = AgentIdentityService::new(db.clone(), svc.hasher.clone(), svc.sessions.clone());
    let admin_id = svc
        .sessions
        .find_user_id_by_username("proj_admin")
        .await
        .unwrap()
        .unwrap();
    let created_agent = agent_svc
        .create_agent(admin_id, "Ops Bot", "Monitor renewals", 1_700_000_000_000)
        .await
        .unwrap();

    let (st, _, _) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{p1_uid}/members"),
        Some(&admin_cookie),
        origin,
        Some(&admin_csrf),
        Some(json!({
            "subject_uid": created_agent.agent_uid,
            "subject_kind": "agent",
            "role": "agent",
            "granted_actions": "read"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, mlist) = req_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{p1_uid}/members"),
        Some(&admin_cookie),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let members = mlist["members"].as_array().unwrap();
    assert!(
        members
            .iter()
            .any(|m| m["subject_uid"] == created_agent.agent_uid && m["subject_kind"] == "agent")
    );

    // 5. Positive & negative Browser Agent HTTP regression (T160):
    // Seed one document in authorized p1 and one in unauthorized p2, then verify BOTH
    // a projects/members ("read") Browser Agent and an agents/wizard ("docs,tasks") Browser Agent
    // can list p1, search p1, read p1 doc versions, and hit all 4 navs with ZERO p2 leakage.
    let (st, _, d1_body) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{p1_uid}/docs"),
        Some(&admin_cookie),
        origin,
        Some(&admin_csrf),
        Some(json!({
            "title": "AlphaAuthorizedDoc034",
            "blocks": [{ "block_type": "paragraph", "attrs": {}, "content": { "text": "alpha-ok-canary-034" } }]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let p1_doc_uid = d1_body["document"]["doc_uid"].as_str().unwrap().to_owned();

    let (st, _, d2_body) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{p2_uid}/docs"),
        Some(&admin_cookie),
        origin,
        Some(&admin_csrf),
        Some(json!({
            "title": "BetaSecretDoc034",
            "blocks": [{ "block_type": "paragraph", "attrs": {}, "content": { "text": "beta-secret-canary-034" } }]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let p2_doc_uid = d2_body["document"]["doc_uid"].as_str().unwrap().to_owned();

    let (st, _, _) = req_json(
        &app,
        "POST",
        "/api/v1/search/rebuild",
        Some(&admin_cookie),
        origin,
        Some(&admin_csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // 5a. Enable web login for `created_agent` (granted via /projects/{p1}/members with "read")
    agent_svc
        .enable_web_account(
            created_agent.id,
            "ops_bot_web",
            "OpsBotPassword!2026",
            1_700_000_001_000,
        )
        .await
        .unwrap();
    let (st, bhdrs, _) = req_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        None,
        Some(json!({
            "identifier": "ops_bot_web",
            "password": "OpsBotPassword!2026"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let bot_cookie = cookie_of(&bhdrs);

    // 5b. Also create a wizard Browser Agent granted ONLY p1 with editor + ["docs","tasks"]
    let admin_uid = alogin["user"]["user_uid"].as_str().unwrap().to_owned();
    let (st, _, _) = req_json(
        &app,
        "POST",
        "/api/v1/agents/wizard",
        Some(&admin_cookie),
        origin,
        Some(&admin_csrf),
        Some(json!({
            "display_name": "Wizard Browser Bot",
            "responsibility": "Verify authorized p1 visibility",
            "owner_user_uid": admin_uid,
            "web_login_enabled": true,
            "web_username": "wizard_bot_034",
            "web_password": "WizardBotPassword!2026",
            "project_grants": [
                { "project_uid": p1_uid, "role": "editor", "granted_actions": ["docs", "tasks"] }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, whdrs, _) = req_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        None,
        Some(json!({
            "identifier": "wizard_bot_034",
            "password": "WizardBotPassword!2026"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let wizard_cookie = cookie_of(&whdrs);

    for agent_cookie in [&bot_cookie, &wizard_cookie] {
        // Authorized p1 listed; unauthorized p2 excluded
        let (st, _, plist) = req_json(
            &app,
            "GET",
            "/api/v1/projects",
            Some(agent_cookie),
            None,
            None,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let projects = plist["projects"].as_array().unwrap();
        assert_eq!(projects.len(), 1);
        assert_eq!(projects[0]["project_uid"], p1_uid);

        // Direct GET authorized p1 = 200; unauthorized p2 = 404
        let (st, _, _) = req_json(
            &app,
            "GET",
            &format!("/api/v1/projects/{p1_uid}"),
            Some(agent_cookie),
            None,
            None,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let (st, _, _) = req_json(
            &app,
            "GET",
            &format!("/api/v1/projects/{p2_uid}"),
            Some(agent_cookie),
            None,
            None,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::NOT_FOUND);

        // Doc versions: authorized p1 = 200; unauthorized p2 = 404
        let (st, _, _) = req_json(
            &app,
            "GET",
            &format!("/api/v1/docs/{p1_doc_uid}/versions"),
            Some(agent_cookie),
            None,
            None,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let (st, _, _) = req_json(
            &app,
            "GET",
            &format!("/api/v1/docs/{p2_doc_uid}/versions"),
            Some(agent_cookie),
            None,
            None,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::NOT_FOUND);

        // Search finds authorized p1 doc and returns 0 hits for unauthorized p2 doc
        let (st, _, s_ok) = req_json(
            &app,
            "GET",
            "/api/v1/search?q=AlphaAuthorizedDoc034",
            Some(agent_cookie),
            None,
            None,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let ok_hits = s_ok["hits"].as_array().unwrap();
        assert!(
            !ok_hits.is_empty(),
            "Browser Agent search MUST find authorized p1 doc"
        );
        assert!(ok_hits.iter().all(|h| h["project_uid"] == p1_uid));

        let (st, _, s_deny) = req_json(
            &app,
            "GET",
            "/api/v1/search?q=BetaSecretDoc034",
            Some(agent_cookie),
            None,
            None,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(s_deny["hits"].as_array().unwrap().len(), 0);

        // All 4 navigation endpoints return 200 with zero leakage of p2_uid
        for nav_path in [
            "/api/v1/progress",
            "/api/v1/activity",
            "/api/v1/mine",
            "/api/v1/notifications",
        ] {
            let (st, _, nav_body) =
                req_json(&app, "GET", nav_path, Some(agent_cookie), None, None, None).await;
            assert_eq!(
                st,
                StatusCode::OK,
                "nav {nav_path} failed for Browser Agent"
            );
            assert!(
                !nav_body.to_string().contains(&p2_uid),
                "nav {nav_path} leaked unauthorized project {p2_uid}"
            );
        }
    }

    let _ = std::fs::remove_dir_all(&dir);
}

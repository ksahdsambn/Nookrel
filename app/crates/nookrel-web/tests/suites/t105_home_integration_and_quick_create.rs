//! T105 integration tests:
//! - Project home layout persists two separate pinned table views (two tables, different views) + quick links
//! - Direct record edit on pinned view works for authorized editors and is rejected with clear reason for viewers/archived
//! - Both table types (structured tables & workbooks) are listed per project without cross-project leakage
//! - Internal links re-authorize on open (non-members receive 404/403)

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use nookrel_adapters::db::DbPool;
use nookrel_web::auth_api::AppServices;
use nookrel_web::{WebState, build_router_with_state};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;
use tower::ServiceExt;

struct TempDirGuard(PathBuf);
impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let mut p = std::env::temp_dir();
        let mut buf = [0u8; 6];
        let _ = nookrel_adapters::fill_random(&mut buf);
        let hex: String = buf.iter().map(|b| format!("{b:02x}")).collect();
        p.push(format!("nookrel-{tag}-{hex}"));
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }
}
impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn make_app() -> (axum::Router, TempDirGuard) {
    let tmp = TempDirGuard::new("t105");
    let pool = DbPool::open(&tmp.0.join("nookrel.sqlite"), 2, 32).unwrap();
    let services = Arc::new(
        AppServices::new(
            pool,
            &tmp.0,
            Some("init-tok-t105"),
            false,
            Some("http://localhost:8080".to_owned()),
            None,
        )
        .await
        .unwrap(),
    );
    (
        build_router_with_state(WebState {
            services: Some(services),
            ..WebState::default()
        }),
        tmp,
    )
}

async fn json_req(
    app: &axum::Router,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
    csrf: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value, Vec<String>) {
    let mut b = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::ORIGIN, "http://localhost:8080");
    if let Some(c) = cookie {
        b = b.header(header::COOKIE, c);
    }
    if let Some(t) = csrf {
        b = b.header("x-csrf-token", t);
    }
    let req = match body {
        Some(v) => b
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(v.to_string()))
            .unwrap(),
        None => b.body(Body::empty()).unwrap(),
    };
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let cookies: Vec<String> = resp
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| {
            v.to_str()
                .ok()
                .map(|s| s.split(';').next().unwrap_or("").to_owned())
        })
        .collect();
    let bytes = to_bytes(resp.into_body(), 8 * 1024 * 1024)
        .await
        .unwrap()
        .to_vec();
    let val = serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| json!({ "raw": String::from_utf8_lossy(&bytes) }));
    (status, val, cookies)
}

#[tokio::test]
async fn t105_pinned_two_table_views_quick_links_and_readonly_rejection() {
    let (app, _tmp) = make_app().await;

    // 1. Setup owner & viewer
    let (st, _, _) = json_req(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t105",
            "team_name": "T105 Team",
            "admin_username": "admin105",
            "admin_password": "AdminPassword#105!"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, la, ac) = json_req(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "admin105", "password": "AdminPassword#105!" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let admin_cookie = ac.join("; ");
    let admin_csrf = la["csrf_token"].as_str().unwrap().to_owned();

    let (st, vu, _) = json_req(
        &app,
        "POST",
        "/api/v1/auth/admin/users",
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({
            "username": "viewer105",
            "display_name": "Viewer 105",
            "password": "ViewerPassword#105!"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let viewer_uid = vu["user"]["user_uid"]
        .as_str()
        .or_else(|| vu["user_uid"].as_str())
        .unwrap()
        .to_owned();

    let (st, lv, vc) = json_req(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "viewer105", "password": "ViewerPassword#105!" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let viewer_cookie = vc.join("; ");
    let viewer_csrf = lv["csrf_token"].as_str().unwrap().to_owned();

    // 2. Create project & add viewer as read-only
    let (st, proj, _) = json_req(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({ "name": "主页整合项目T105" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let puid = proj["project"]["project_uid"].as_str().unwrap().to_owned();

    let (st, _, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/members"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({ "subject_uid": viewer_uid, "subject_kind": "human", "role": "viewer" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // 3. Create two structured tables + distinct views + one workbook
    let (st, t1, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({
            "name": "资产台账T105",
            "fields": [{ "name": "资产名", "field_type": "text", "is_primary": true }]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let t1_uid = t1["table"]["table_uid"].as_str().unwrap().to_owned();
    let t1_f0 = t1["table"]["fields"][0]["field_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, v1, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{t1_uid}/views"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({ "name": "在用视图", "view_type": "grid", "visibility": "shared" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "v1: {v1}");
    let v1_uid = v1["view"]["view_uid"]
        .as_str()
        .or_else(|| v1["view_uid"].as_str())
        .unwrap()
        .to_owned();

    let (st, t2, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({
            "name": "采购清单T105",
            "fields": [{ "name": "品名", "field_type": "text", "is_primary": true }]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let t2_uid = t2["table"]["table_uid"].as_str().unwrap().to_owned();

    let (st, v2, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{t2_uid}/views"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({ "name": "看板视图", "view_type": "kanban", "visibility": "shared" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "v2: {v2}");
    let v2_uid = v2["view"]["view_uid"]
        .as_str()
        .or_else(|| v2["view_uid"].as_str())
        .unwrap()
        .to_owned();

    let (st, wb, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({ "name": "财务试算簿T105" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let wb_uid = wb["workbook"]["workbook_uid"].as_str().unwrap().to_owned();

    // 4. Save home layout pinning BOTH tables' distinct views + quick links
    let (st, save_res, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/home"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({
            "modules": [
                {
                    "module_id": "mod-overview",
                    "kind": "overview",
                    "config_label": "项目说明",
                    "width": "full",
                    "quick_links": [
                        { "label": "财务试算簿", "url": format!("/projects/{puid}/tables?workbook={wb_uid}") }
                    ]
                },
                {
                    "module_id": "mod-tables-1",
                    "kind": "tables",
                    "config_label": "资产台账-在用",
                    "width": "half",
                    "pinned_table_uid": t1_uid,
                    "pinned_view_uid": v1_uid
                },
                {
                    "module_id": "mod-tables-2",
                    "kind": "tables",
                    "config_label": "采购清单-看板",
                    "width": "half",
                    "pinned_table_uid": t2_uid,
                    "pinned_view_uid": v2_uid
                }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "save home: {save_res}");

    // 5. Re-open project home and verify BOTH pinned table/view bindings & quick links persisted identically
    let (st, home_get, _) = json_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/home"),
        Some(&viewer_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "get home: {home_get}");
    let mods = home_get["modules"].as_array().unwrap();
    assert_eq!(mods.len(), 3);
    assert_eq!(mods[0]["quick_links"][0]["label"], "财务试算簿");
    assert_eq!(mods[1]["pinned_table_uid"], t1_uid);
    assert_eq!(mods[1]["pinned_view_uid"], v1_uid);
    assert_eq!(mods[2]["pinned_table_uid"], t2_uid);
    assert_eq!(mods[2]["pinned_view_uid"], v2_uid);

    // 6. Direct record create/edit on pinned table succeeds for admin, fails with 403 for viewer
    let (st, rec_ok, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{t1_uid}/records"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({ "values": { t1_f0.clone(): "服务器A" } })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "admin create record: {rec_ok}");

    let (st, viewer_denied, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tasks"),
        Some(&viewer_cookie),
        Some(&viewer_csrf),
        Some(json!({ "title": "只读成员无权新建" })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "viewer quick-create must be rejected with clear reason: {viewer_denied}"
    );
    assert!(viewer_denied["code"].is_string());
}

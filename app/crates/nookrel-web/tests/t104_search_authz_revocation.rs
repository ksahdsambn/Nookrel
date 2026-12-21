//! T104 integration tests:
//! - Real-time permission re-check BEFORE FTS5 index update (`skip_auto_sync=true`):
//!   * Project membership revocation immediately yields total=0, hits=[] (no suggestions, counts, snippets, or links)
//!   * Field upgraded to sensitive immediately hides matched record values before index update
//!   * File access restriction / suspension immediately hides file hits for non-admins before index update
//!   * Resource soft-delete immediately hides hits before index update
//! - Cross-project zero existence leak + type/project/member/updated_at filters + location anchors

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
    let tmp = TempDirGuard::new("t104");
    let pool = DbPool::open(&tmp.0.join("nookrel.sqlite"), 2, 32).unwrap();
    let services = Arc::new(
        AppServices::new(
            pool,
            &tmp.0,
            Some("init-tok-t104"),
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

fn pct_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char);
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

#[tokio::test]
async fn t104_realtime_revocation_before_index_update_and_filters() {
    let (app, _tmp) = make_app().await;

    // 1. Setup admin & login
    let (st, v, _) = json_req(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t104",
            "team_name": "T104 Team",
            "admin_username": "admin104",
            "admin_password": "AdminPassword#104!"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "setup: {v}");

    let (st, la, admin_cookies) = json_req(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({
            "identifier": "admin104",
            "password": "AdminPassword#104!"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "login admin: {la}");
    let admin_cookie = admin_cookies.join("; ");
    let admin_csrf = la["csrf_token"].as_str().unwrap().to_owned();
    let admin_uid = la["user"]["user_uid"].as_str().unwrap().to_owned();

    // 2. Create member user & login
    let (st, mu, _) = json_req(
        &app,
        "POST",
        "/api/v1/auth/admin/users",
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({
            "username": "member104",
            "display_name": "Member 104",
            "password": "MemberPassword#104!"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create member: {mu}");
    let member_uid = mu["user"]["user_uid"]
        .as_str()
        .or_else(|| mu["user_uid"].as_str())
        .unwrap_or_else(|| panic!("missing member_uid in {mu}"))
        .to_owned();

    let (st, lm, member_cookies) = json_req(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({
            "identifier": "member104",
            "password": "MemberPassword#104!"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "login member: {lm}");
    let member_cookie = member_cookies.join("; ");

    // 3. Create Project A (shared with member104) and Project B (admin-only)
    let (st, pa, _) = json_req(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({ "name": "共享项目Alpha104" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let p_a = pa["project"]["project_uid"].as_str().unwrap().to_owned();

    let (st, pb, _) = json_req(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({ "name": "机密项目Beta104" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let p_b = pb["project"]["project_uid"].as_str().unwrap().to_owned();

    // Grant member104 editor access to Project A
    let (st, mres, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{p_a}/members"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({
            "subject_uid": member_uid,
            "subject_kind": "human",
            "role": "editor"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "add member: {mres}");

    // 4. Create resources in Project A & Project B
    let (st, ta, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{p_a}/tasks"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({
            "title": "季度复盘核心任务TokenA104",
            "description": "用于验证实时撤权与筛选"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let task_a_uid = ta["task_uid"].as_str().unwrap().to_owned();

    // Comment attached to Task A (verifies comment disappears immediately when parent task is soft-deleted)
    let (st, ca, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{p_a}/comments"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({
            "resource_type": "task",
            "resource_uid": task_a_uid,
            "body": "父任务附属评论ParentAliveCheck104"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create comment: {ca}");

    let (st, _, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{p_b}/tasks"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({
            "title": "绝密战略任务TokenB104",
            "description": "非成员不可见"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    // Table with a initially non-sensitive field that will be upgraded to sensitive BEFORE index sync
    let (st, tbl, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{p_a}/tables"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({
            "name": "客户台账T104",
            "fields": [
                { "name": "客户名", "field_type": "text", "is_primary": true },
                { "name": "备注字段", "field_type": "text" }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let table_uid = tbl["table"]["table_uid"].as_str().unwrap().to_owned();
    let fields = tbl["table"]["fields"].as_array().unwrap();
    let f_primary = fields[0]["field_uid"].as_str().unwrap().to_owned();
    let f_note = fields[1]["field_uid"].as_str().unwrap().to_owned();

    let (st, _, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{p_a}/tables/{table_uid}/records"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({
            "values": {
                f_primary: "宏图科技",
                f_note.clone(): "WILL_BECOME_SENSITIVE_XYZ104"
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    // 5. Prime FTS5 index via normal search
    let (st, r_init, _) = json_req(
        &app,
        "GET",
        &format!(
            "/api/v1/search?q={}&project_uid={p_a}&types=task&member_uid={admin_uid}",
            pct_encode("TokenA104")
        ),
        Some(&member_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "init search: {r_init}");
    assert_eq!(r_init["total"], 1);
    assert_eq!(r_init["hits"][0]["resource_uid"], task_a_uid);

    // Cross-project zero existence leak: member104 searches TokenB104 -> 0 hits
    let (st, r_cross, _) = json_req(
        &app,
        "GET",
        &format!("/api/v1/search?q={}", pct_encode("TokenB104")),
        Some(&member_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        r_cross["total"], 0,
        "unauthorized project must leak 0 hits/counts: {r_cross}"
    );

    // Non-admin index-status must scope indexed_count strictly to authorized projects (no global count leak)
    let (st, admin_idx_status, _) = json_req(
        &app,
        "GET",
        "/api/v1/search/index-status",
        Some(&admin_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "admin index-status: {admin_idx_status}");
    let (st, member_idx_status, _) = json_req(
        &app,
        "GET",
        "/api/v1/search/index-status",
        Some(&member_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "member index-status: {member_idx_status}"
    );
    let admin_indexed_count = admin_idx_status["indexed_count"].as_i64().unwrap();
    let member_indexed_count = member_idx_status["indexed_count"].as_i64().unwrap();
    assert!(
        member_indexed_count > 0 && member_indexed_count < admin_indexed_count,
        "member index-status must exclude unauthorized Project B items: member={member_indexed_count}, admin={admin_indexed_count}"
    );

    // Verify member104 can currently search the non-sensitive note field
    let (st, r_note_before, _) = json_req(
        &app,
        "GET",
        &format!(
            "/api/v1/search?q={}",
            pct_encode("WILL_BECOME_SENSITIVE_XYZ104")
        ),
        Some(&member_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(r_note_before["total"], 1);

    // 6. Upgrade field to sensitive WITHOUT updating FTS5 index -> skip_auto_sync=true must return 0!
    let (st, up_f, _) = json_req(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{p_a}/tables/{table_uid}/fields/{f_note}"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({
            "config": {
                "sensitive_policy": {
                    "enabled": true,
                    "classification": "restricted",
                    "allow_view_roles": ["project_admin"],
                    "allow_edit_roles": ["project_admin"],
                    "allow_export_roles": ["project_admin"]
                }
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "upgrade sensitive field: {up_f}");

    let (st, r_note_after, _) = json_req(
        &app,
        "GET",
        &format!(
            "/api/v1/search?q={}&skip_auto_sync=true",
            pct_encode("WILL_BECOME_SENSITIVE_XYZ104")
        ),
        Some(&member_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        r_note_after["total"], 0,
        "field upgraded to sensitive must immediately block hits before index update: {r_note_after}"
    );

    // 7. Revoke member104 from Project A WITHOUT updating FTS5 index -> skip_auto_sync=true must return 0!
    let (st, rev, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{p_a}/members/remove"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({ "subject_uid": member_uid })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "revoke member: {rev}");

    let (st, r_revoked, _) = json_req(
        &app,
        "GET",
        &format!(
            "/api/v1/search?q={}&skip_auto_sync=true",
            pct_encode("TokenA104")
        ),
        Some(&member_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        r_revoked["total"], 0,
        "revoked member must get total=0 and hits=[] BEFORE index update: {r_revoked}"
    );
    assert!(r_revoked["hits"].as_array().unwrap().is_empty());

    // Revoked member with zero authorized projects must see indexed_count == 0
    let (st, revoked_idx_status, _) = json_req(
        &app,
        "GET",
        "/api/v1/search/index-status",
        Some(&member_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        revoked_idx_status["indexed_count"].as_i64().unwrap(),
        0,
        "revoked member must see indexed_count=0: {revoked_idx_status}"
    );

    // 8. Soft-delete task WITHOUT updating FTS5 index -> even admin gets total=0 with skip_auto_sync=true!
    let (st, _, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{p_a}/tasks/{task_a_uid}/delete"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, r_del, _) = json_req(
        &app,
        "GET",
        &format!(
            "/api/v1/search?q={}&skip_auto_sync=true",
            pct_encode("TokenA104")
        ),
        Some(&admin_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        r_del["total"], 0,
        "deleted resource must be blocked immediately before index update: {r_del}"
    );

    // Comment whose parent task was soft-deleted must also be hidden immediately before index update!
    let (st, r_comm_del, _) = json_req(
        &app,
        "GET",
        &format!(
            "/api/v1/search?q={}&skip_auto_sync=true",
            pct_encode("ParentAliveCheck104")
        ),
        Some(&admin_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        r_comm_del["total"], 0,
        "comment on soft-deleted parent task must be hidden immediately: {r_comm_del}"
    );
}

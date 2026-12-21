//! T106 integration tests:
//! - All 6 built-in project templates (asset_management, software_dev, web_ops, finance_records, knowledge_base, personal_todo)
//! - Saving current project home layout as a reusable home template & applying it to a new project
//! - Selective project copy: pre-copy options summary, default structure-only copy, brand-new UIDs,
//!   rebuilt home pinned view / quick-link / table-relation references, member selection,
//!   sensitive field & audit/credential/session/automation isolation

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
    let tmp = TempDirGuard::new("t106");
    let pool = DbPool::open(&tmp.0.join("nookrel.sqlite"), 2, 32).unwrap();
    let services = Arc::new(
        AppServices::new(
            pool,
            &tmp.0,
            Some("init-tok-t106"),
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
async fn t106_six_templates_home_template_and_selective_project_copy() {
    let (app, _tmp) = make_app().await;

    // 1. Setup owner & second member
    let (st, _, _) = json_req(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t106",
            "team_name": "T106 Team",
            "admin_username": "admin106",
            "admin_password": "AdminPassword#106!"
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
        Some(json!({ "identifier": "admin106", "password": "AdminPassword#106!" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let cookie = ac.join("; ");
    let csrf = la["csrf_token"].as_str().unwrap().to_owned();

    let (st, u2, _) = json_req(
        &app,
        "POST",
        "/api/v1/auth/admin/users",
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "username": "member106",
            "display_name": "Member 106",
            "password": "MemberPassword#106!"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let member2_uid = u2["user"]["user_uid"]
        .as_str()
        .or_else(|| u2["user_uid"].as_str())
        .unwrap()
        .to_owned();

    // Login member106 (default can_create_project = false) and create a viewer user
    let (st, lm2, m2c) = json_req(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "member106", "password": "MemberPassword#106!" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let member2_cookie = m2c.join("; ");
    let member2_csrf = lm2["csrf_token"].as_str().unwrap().to_owned();

    let (st, u3, _) = json_req(
        &app,
        "POST",
        "/api/v1/auth/admin/users",
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "username": "viewer106",
            "display_name": "Viewer 106",
            "password": "ViewerPassword#106!"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let viewer_uid = u3["user"]["user_uid"]
        .as_str()
        .or_else(|| u3["user_uid"].as_str())
        .unwrap()
        .to_owned();

    let (st, lv3, v3c) = json_req(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "viewer106", "password": "ViewerPassword#106!" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let viewer_cookie = v3c.join("; ");
    let viewer_csrf = lv3["csrf_token"].as_str().unwrap().to_owned();

    // Guard check: member without can_create_project MUST be rejected (403) on create-from-template
    let (st, denied_tpl, _) = json_req(
        &app,
        "POST",
        "/api/v1/projects/from-template",
        Some(&member2_cookie),
        Some(&member2_csrf),
        Some(json!({
            "template_key": "software_dev",
            "name": "Unauthorized Template Project"
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "member lacking can_create_project must be denied from-template: {denied_tpl}"
    );

    // 2. Verify all 6 built-in project templates & create a project from EACH template
    let (st, tpls, _) = json_req(
        &app,
        "GET",
        "/api/v1/project-templates",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let tpl_arr = tpls["templates"].as_array().unwrap();
    assert_eq!(
        tpl_arr.len(),
        6,
        "must provide exactly 6 built-in templates"
    );

    let expected_keys = [
        "asset_management",
        "software_dev",
        "web_ops",
        "finance_records",
        "knowledge_base",
        "personal_todo",
    ];
    for key in expected_keys {
        let (st, created, _) = json_req(
            &app,
            "POST",
            "/api/v1/projects/from-template",
            Some(&cookie),
            Some(&csrf),
            Some(json!({
                "template_key": key,
                "name": format!("模板项目_{key}")
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "template {key} failed: {created}");
        assert!(created["project_uid"].as_str().unwrap().starts_with("prj-"));
        let created_tables = created["created_tables"].as_array().unwrap();
        assert!(!created_tables.is_empty());
        assert!(created_tables[0].as_str().unwrap().starts_with("tbl_"));
        let created_docs = created["created_docs"].as_array().unwrap();
        assert!(!created_docs.is_empty());
        assert!(created_docs[0].as_str().unwrap().starts_with("doc-"));
        let created_tlists = created["created_task_lists"].as_array().unwrap();
        assert!(!created_tlists.is_empty());
        assert!(created_tlists[0].as_str().unwrap().starts_with("tlist_"));
        if key == "finance_records" {
            let wbs = created["created_workbooks"].as_array().unwrap();
            assert!(!wbs.is_empty());
            assert!(wbs[0].as_str().unwrap().starts_with("wb_"));
        }
    }

    // Verify locale="en" starter labels and structured SelectOption objects
    let (st, en_created, _) = json_req(
        &app,
        "POST",
        "/api/v1/projects/from-template",
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "template_key": "software_dev",
            "name": "English Starter Project",
            "locale": "en"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "en template failed: {en_created}");
    let en_puid = en_created["project_uid"].as_str().unwrap();
    let en_tuid = en_created["created_tables"][0].as_str().unwrap();
    let (st, en_tbl, _) = json_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{en_puid}/tables/{en_tuid}"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "get en table: {en_tbl}");
    assert_eq!(en_tbl["table"]["name"], "Requirements & Bugs");
    let en_fields = en_tbl["table"]["fields"].as_array().unwrap();
    assert_eq!(en_fields[0]["name"], "Name");
    assert_eq!(en_fields[1]["name"], "Status");
    let opts_arr = en_fields[1]["config"]["options"]
        .as_array()
        .or_else(|| en_fields[1]["config_json"]["options"].as_array())
        .unwrap_or_else(|| panic!("expected SelectOption array in {en_fields:?}"));
    assert_eq!(opts_arr.len(), 3);
    assert!(opts_arr[0]["id"].as_str().unwrap().starts_with("opt_"));
    assert_eq!(opts_arr[0]["label"], "To Do");

    // 3. Build a rich source project with sensitive column, records, pinned view, quick link & 2nd member
    let (st, src_p, _) = json_req(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "name": "含敏感内容源项目106" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let src_puid = src_p["project"]["project_uid"].as_str().unwrap().to_owned();

    let (st, _, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{src_puid}/members"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "subject_uid": member2_uid, "subject_kind": "human", "role": "editor" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{src_puid}/members"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "subject_uid": viewer_uid, "subject_kind": "human", "role": "viewer" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Guard check: javascript: XSS quick_link must be rejected (400)
    let (st, xss_res, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{src_puid}/home"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "modules": [
                {
                    "module_id": "mod-overview",
                    "kind": "overview",
                    "config_label": "XSS",
                    "width": "full",
                    "quick_links": [
                        { "label": "Evil", "url": "javascript:alert(1)" }
                    ]
                }
            ]
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::BAD_REQUEST,
        "javascript: quick_link must be rejected: {xss_res}"
    );

    let (st, t1, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{src_puid}/tables"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "name": "机密客户表",
            "fields": [
                { "name": "客户名", "field_type": "text", "is_primary": true },
                {
                    "name": "机密密钥",
                    "field_type": "text",
                    "config": {
                        "sensitive_policy": {
                            "enabled": true,
                            "classification": "restricted",
                            "allow_view_roles": ["project_admin"],
                            "allow_edit_roles": ["project_admin"],
                            "allow_export_roles": ["project_admin"]
                        }
                    }
                }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let src_t1 = t1["table"]["table_uid"].as_str().unwrap().to_owned();
    let f_name = t1["table"]["fields"][0]["field_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let f_sec = t1["table"]["fields"][1]["field_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, _, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{src_puid}/tables/{src_t1}/records"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "values": {
                f_name: "星河客户",
                f_sec: "TOP_SECRET_CRED_106"
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, v1, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{src_puid}/tables/{src_t1}/views"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "name": "核心视图106", "view_type": "grid", "scope": "shared" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let src_v1 = v1["view"]["view_uid"]
        .as_str()
        .or_else(|| v1["view_uid"].as_str())
        .unwrap()
        .to_owned();

    // Save custom home layout pinning src_t1 / src_v1 and quick link
    let (st, _, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{src_puid}/home"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "modules": [
                {
                    "module_id": "mod-overview",
                    "kind": "overview",
                    "config_label": "说明",
                    "width": "full",
                    "quick_links": [
                        { "label": "客户表快捷入口", "url": format!("/projects/{src_puid}/tables/{src_t1}") }
                    ]
                },
                {
                    "module_id": "mod-tables",
                    "kind": "tables",
                    "config_label": "固定客户视图",
                    "width": "full",
                    "pinned_table_uid": src_t1,
                    "pinned_view_uid": src_v1
                }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // 4. Save source project home as reusable Home Template
    // Guard check: viewer & editor MUST be denied (403) from saving home template
    let (st, viewer_save_denied, _) = json_req(
        &app,
        "POST",
        "/api/v1/home-templates",
        Some(&viewer_cookie),
        Some(&viewer_csrf),
        Some(json!({
            "source_project_uid": src_puid,
            "name": "Viewer Unauthorized Template"
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "viewer must not save home template: {viewer_save_denied}"
    );

    let (st, editor_save_denied, _) = json_req(
        &app,
        "POST",
        "/api/v1/home-templates",
        Some(&member2_cookie),
        Some(&member2_csrf),
        Some(json!({
            "source_project_uid": src_puid,
            "name": "Editor Unauthorized Template"
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "editor must not save home template: {editor_save_denied}"
    );

    // Guard check: member lacking can_create_project MUST be denied (403) on copy_project
    let (st, copy_denied, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{src_puid}/copy"),
        Some(&member2_cookie),
        Some(&member2_csrf),
        Some(json!({ "new_name": "Unauthorized Copy" })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "member lacking can_create_project must be denied copy_project: {copy_denied}"
    );

    let (st, htpl, _) = json_req(
        &app,
        "POST",
        "/api/v1/home-templates",
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "source_project_uid": src_puid,
            "name": "标准双栏主页模板",
            "description": "复用布局"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "save home template: {htpl}");
    let htpl_uid = htpl["template"]["template_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, hlist, _) = json_req(
        &app,
        "GET",
        "/api/v1/home-templates",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        hlist["templates"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["template_uid"] == htpl_uid)
    );

    // 5. Inspect copy-options before copying
    let (st, opts, _) = json_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{src_puid}/copy-options"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "copy-options: {opts}");
    assert_eq!(opts["defaults"]["include_home"], true);
    assert_eq!(opts["defaults"]["include_fields_and_views"], true);
    assert_eq!(opts["defaults"]["include_records"], false);
    assert_eq!(opts["defaults"]["include_members"], false);
    assert_eq!(opts["counts"]["records"], 1);
    assert_eq!(opts["counts"]["members"], 3);

    // 6. Default copy (structure-only): brand-new UIDs, rebuilt references, 0 records, 1 member, isolated audit
    let (st, copied, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{src_puid}/copy"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "new_name": "结构副本项目106"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "copy default: {copied}");
    let dst_puid = copied["project_uid"].as_str().unwrap().to_owned();
    assert_ne!(dst_puid, src_puid);
    let dst_t1 = copied["table_uid_map"][&src_t1]
        .as_str()
        .unwrap()
        .to_owned();
    let dst_v1 = copied["view_uid_map"][&src_v1].as_str().unwrap().to_owned();
    assert_ne!(dst_t1, src_t1);
    assert_ne!(dst_v1, src_v1);
    assert_eq!(
        copied["copied_records_count"], 0,
        "default copy must be structure-only"
    );
    assert_eq!(
        copied["copied_members_count"], 1,
        "default copy must not copy extra members"
    );
    assert!(copied["rebuilt_references_count"].as_u64().unwrap() >= 3);

    // Verify rebuilt home layout points to dst_puid / dst_t1 / dst_v1 (NOT src UIDs!)
    let (st, dst_home, _) = json_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{dst_puid}/home"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let dst_mods = dst_home["modules"].as_array().unwrap();
    let qurl = dst_mods[0]["quick_links"][0]["url"].as_str().unwrap();
    assert!(
        qurl.contains(&dst_puid) && qurl.contains(&dst_t1),
        "rebuilt quick link: {qurl}"
    );
    assert!(!qurl.contains(&src_puid) && !qurl.contains(&src_t1));
    assert_eq!(dst_mods[1]["pinned_table_uid"], dst_t1);
    assert_eq!(dst_mods[1]["pinned_view_uid"], dst_v1);

    // Verify destination project activity/audit history is completely isolated (0 source entries)
    let (st, dst_act, _) = json_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{dst_puid}/activity"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let act_arr = dst_act["activities"]
        .as_array()
        .or_else(|| dst_act["items"].as_array())
        .or_else(|| dst_act["entries"].as_array())
        .unwrap_or_else(|| panic!("unexpected activity payload: {dst_act}"));
    assert_eq!(act_arr.len(), 0);

    // 7. Copy WITH include_records=true & include_members=true: non-sensitive copied, sensitive STRIPPED!
    let (st, copied2, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{src_puid}/copy"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "new_name": "含非敏感记录副本106",
            "selection": {
                "include_home": true,
                "include_fields_and_views": true,
                "include_task_templates": true,
                "include_docs": false,
                "include_records": true,
                "include_files": false,
                "include_members": true,
                "selected_member_uids": [member2_uid]
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "copy2: {copied2}");
    assert_eq!(copied2["copied_records_count"], 1);
    assert_eq!(copied2["copied_members_count"], 2);
    let dst2_puid = copied2["project_uid"].as_str().unwrap();
    let dst2_t1 = copied2["table_uid_map"][&src_t1].as_str().unwrap();
    let (st, dst2_recs, _) = json_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{dst2_puid}/tables/{dst2_t1}/records"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let dumped = dst2_recs.to_string();
    assert!(
        dumped.contains("星河客户"),
        "non-sensitive value must be copied"
    );
    assert!(
        !dumped.contains("TOP_SECRET_CRED_106"),
        "sensitive field value must NEVER be copied across project clones: {dumped}"
    );

    // 8. Verify include_docs=true & include_files=true copy real doc_blocks and file metadata (fresh fil_/fv_ UIDs)
    let (st, src_doc, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{src_puid}/docs"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "title": "项目交接文档106",
            "blocks": [
                {
                    "block_uid": "blk-heading-106",
                    "block_type": "heading",
                    "attrs": { "level": 2 },
                    "content": [{ "type": "text", "text": "架构总览" }]
                },
                {
                    "block_uid": "blk-body-106",
                    "block_type": "paragraph",
                    "attrs": {},
                    "content": [{ "type": "text", "text": format!("参见项目 {src_puid} 中的客户表 {src_t1}") }]
                }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create doc: {src_doc}");
    let src_doc_uid = src_doc["document"]["doc_uid"]
        .as_str()
        .or_else(|| src_doc["doc"]["doc_uid"].as_str())
        .unwrap()
        .to_owned();

    // Upload a file to src_puid
    let file_bytes = b"Nookrel T106 copied attachment content";
    let (st, up_init, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{src_puid}/uploads"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "file_name": "交接附件_T106.txt",
            "declared_mime": "text/plain",
            "total_size_bytes": file_bytes.len(),
            "chunk_size_bytes": 1024,
            "conflict_strategy": "new_version"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "upload init: {up_init}");
    let suid = up_init["session_uid"].as_str().unwrap().to_owned();
    let chunk_req = Request::builder()
        .method("PUT")
        .uri(format!(
            "/api/v1/projects/{src_puid}/uploads/{suid}/chunks/0"
        ))
        .header(header::ORIGIN, "http://localhost:8080")
        .header(header::COOKIE, &cookie)
        .header("x-csrf-token", &csrf)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .body(Body::from(file_bytes.to_vec()))
        .unwrap();
    let chunk_resp = app.clone().oneshot(chunk_req).await.unwrap();
    assert_eq!(chunk_resp.status(), StatusCode::OK);
    let (st, up_done, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{src_puid}/uploads/{suid}/complete"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "upload complete: {up_done}");
    let src_file_uid = up_done["file_uid"]
        .as_str()
        .or_else(|| up_done["file"]["file_uid"].as_str())
        .unwrap()
        .to_owned();

    let (st, copied3, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{src_puid}/copy"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "new_name": "含文档与文件副本106",
            "selection": {
                "include_home": true,
                "include_fields_and_views": true,
                "include_task_templates": true,
                "include_docs": true,
                "include_records": false,
                "include_files": true,
                "include_members": false
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "copy3 docs+files: {copied3}");
    let dst3_puid = copied3["project_uid"].as_str().unwrap();
    let dst3_t1 = copied3["table_uid_map"][&src_t1].as_str().unwrap();
    let dst3_doc_uid = copied3["doc_uid_map"][&src_doc_uid].as_str().unwrap();
    assert_ne!(dst3_doc_uid, src_doc_uid);
    assert!(dst3_doc_uid.starts_with("doc-"));
    assert_eq!(copied3["copied_files_count"], 1);
    let dst3_file_uid = copied3["file_uid_map"][&src_file_uid].as_str().unwrap();
    assert_ne!(dst3_file_uid, src_file_uid);
    assert!(dst3_file_uid.starts_with("fil_"));

    // Verify copied doc preserved real blocks (heading + paragraph) and remapped internal UIDs
    let (st, dst3_doc, _) = json_req(
        &app,
        "GET",
        &format!("/api/v1/docs/{dst3_doc_uid}"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "get copied doc: {dst3_doc}");
    let dst3_blocks = dst3_doc["blocks"]
        .as_array()
        .or_else(|| dst3_doc["document"]["blocks"].as_array())
        .unwrap_or_else(|| panic!("missing blocks in copied doc: {dst3_doc}"));
    assert_eq!(
        dst3_blocks.len(),
        2,
        "must preserve all doc blocks: {dst3_doc}"
    );
    assert_eq!(dst3_blocks[0]["block_type"], "heading");
    assert_ne!(dst3_blocks[0]["block_uid"], "blk-heading-106");
    assert!(
        dst3_blocks[0]["block_uid"]
            .as_str()
            .unwrap()
            .starts_with("blk-")
    );
    let body_text = dst3_blocks[1]["plain_text"].as_str().unwrap();
    assert!(
        body_text.contains(dst3_puid) && body_text.contains(dst3_t1),
        "copied doc block text must remap internal project & table UIDs: {body_text}"
    );
    assert!(!body_text.contains(&src_puid) && !body_text.contains(&src_t1));

    // Verify copied file metadata exists in destination project with fresh fil_ UID
    let (st, dst3_files, _) = json_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{dst3_puid}/files"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "list copied files: {dst3_files}");
    let files_arr = dst3_files["files"]
        .as_array()
        .or_else(|| dst3_files["items"].as_array())
        .unwrap_or_else(|| panic!("unexpected files response: {dst3_files}"));
    assert!(
        files_arr
            .iter()
            .any(|f| f["file_uid"] == dst3_file_uid && f["name"] == "交接附件_T106.txt"),
        "copied file missing in destination project: {dst3_files}"
    );

    // 9. Verify list_home_templates redacts source_project_uid for projects caller cannot view
    let (st, htpl_priv, _) = json_req(
        &app,
        "POST",
        "/api/v1/home-templates",
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "source_project_uid": dst3_puid,
            "name": "仅管理员项目主页模板"
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "save private home tpl: {htpl_priv}"
    );
    let priv_htpl_uid = htpl_priv["template"]["template_uid"].as_str().unwrap();

    let (st, viewer_hlist, _) = json_req(
        &app,
        "GET",
        "/api/v1/home-templates",
        Some(&viewer_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let priv_entry = viewer_hlist["templates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["template_uid"] == priv_htpl_uid)
        .expect("private template entry should be listed");
    assert!(
        priv_entry["source_project_uid"].is_null(),
        "unauthorized source_project_uid must be redacted to null: {priv_entry}"
    );
}

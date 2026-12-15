//! T103 integration tests:
//! - SQLite FTS5 incremental index across all 7 resource types:
//!   project, task, comment, doc (paragraph blocks), table & record (excluding sensitive fields),
//!   workbook (visible sheets only), file (name + extractable text)
//! - CJK bigram + single-char fallback + English word/prefix + title boost + exact phrase verification
//! - Incremental update, delete, full index rebuild (bumping index_version), and keyword search without embedding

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
    let tmp = TempDirGuard::new("t103");
    let pool = DbPool::open(&tmp.0.join("nookrel.sqlite"), 2, 32).unwrap();
    let services = Arc::new(
        AppServices::new(
            pool,
            &tmp.0,
            Some("init-tok-t103"),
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

async fn setup_owner(app: &axum::Router) -> (String, String) {
    let (st, v, _) = json_req(
        app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t103",
            "team_name": "T103 Team",
            "admin_username": "owner103",
            "admin_password": "StrongPassword#103!"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "setup: {v}");
    let (st, la, cookies) = json_req(
        app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({
            "identifier": "owner103",
            "password": "StrongPassword#103!"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "login: {la}");
    let cookie = cookies.join("; ");
    let csrf = la["csrf_token"].as_str().unwrap().to_owned();
    (cookie, csrf)
}

async fn upload_text_file(
    app: &axum::Router,
    cookie: &str,
    csrf: &str,
    project_uid: &str,
    name: &str,
    content: &[u8],
) -> String {
    let (st, init, _) = json_req(
        app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/uploads"),
        Some(cookie),
        Some(csrf),
        Some(json!({
            "file_name": name,
            "declared_mime": "text/plain",
            "total_size_bytes": content.len(),
            "chunk_size_bytes": content.len().max(1024),
            "conflict_strategy": "new_version"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "init upload: {init}");
    let suid = init["session_uid"].as_str().unwrap().to_owned();

    let req = Request::builder()
        .method("PUT")
        .uri(format!(
            "/api/v1/projects/{project_uid}/uploads/{suid}/chunks/0"
        ))
        .header(header::ORIGIN, "http://localhost:8080")
        .header(header::COOKIE, cookie)
        .header("x-csrf-token", csrf)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .body(Body::from(content.to_vec()))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let (st, done, _) = json_req(
        app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/uploads/{suid}/complete"),
        Some(cookie),
        Some(csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "complete upload: {done}");
    done["file_uid"]
        .as_str()
        .or_else(|| done["file"]["file_uid"].as_str())
        .unwrap_or_else(|| panic!("missing file_uid in {done}"))
        .to_owned()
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
async fn t103_fts5_seven_resources_cjk_phrase_update_delete_rebuild() {
    let (app, _tmp) = make_app().await;
    let (cookie, csrf) = setup_owner(&app).await;

    // 1. Resource #1: Project (mixed CJK + English)
    let (st, proj, _) = json_req(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "name": "Nookrel财务报销项目Alpha" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "project: {proj}");
    let puid = proj["project"]["project_uid"].as_str().unwrap().to_owned();

    // 2. Resource #2: Tasks (title boost vs body-only + single-char CJK '锁' + exact phrase anti-case)
    let (st, task_title_hit, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tasks"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "title": "预算审批流程锁",
            "description": "普通描述文本"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "task1: {task_title_hit}");
    let task1_uid = task_title_hit["task_uid"]
        .as_str()
        .or_else(|| task_title_hit["task"]["task_uid"].as_str())
        .unwrap_or_else(|| panic!("missing task_uid in {task_title_hit}"))
        .to_owned();

    let (st, task_body_hit, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tasks"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "title": "普通杂项任务",
            "description": "这里在正文提到预算审批以及项目管理 规范系统但不是连续短语"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "task2: {task_body_hit}");
    let task2_uid = task_body_hit["task_uid"]
        .as_str()
        .or_else(|| task_body_hit["task"]["task_uid"].as_str())
        .unwrap_or_else(|| panic!("missing task_uid in {task_body_hit}"))
        .to_owned();

    // 3. Resource #3: Comment
    let (st, comm, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/comments"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "resource_type": "task",
            "resource_uid": task1_uid,
            "body": "评论复核确认：ReimburseFlow 季度差旅核销无误"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "comment: {comm}");
    let comment_uid = comm["comment_uid"]
        .as_str()
        .or_else(|| comm["comment"]["comment_uid"].as_str())
        .unwrap_or_else(|| panic!("missing comment_uid in {comm}"))
        .to_owned();

    // 4. Resource #4: Document with blocks (paragraph anchor)
    let (st, doc, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/docs"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "title": "研发项目管理规范手册",
            "blocks": [
                { "block_uid": "blk-intro", "block_type": "paragraph", "plain_text": "第一章总则" },
                { "block_uid": "blk-phrase", "block_type": "paragraph", "plain_text": "严格遵守项目管理规范与版本留痕要求" }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "doc: {doc}");
    let doc_uid = doc["document"]["doc_uid"]
        .as_str()
        .or_else(|| doc["doc"]["doc_uid"].as_str())
        .unwrap_or_else(|| panic!("missing doc_uid in {doc}"))
        .to_owned();

    // 5. Resource #5: Structured Table + Record (with sensitive field excluded!)
    let (st, tbl, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "name": "供应商对账明细表",
            "description": "VendorSettlementLedger",
            "fields": [
                { "name": "名称", "field_type": "text", "is_primary": true },
                {
                    "name": "机密卡号",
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
    assert_eq!(st, StatusCode::CREATED, "table: {tbl}");
    let table_uid = tbl["table"]["table_uid"].as_str().unwrap().to_owned();
    let fields = tbl["table"]["fields"].as_array().unwrap();
    let primary_fuid = fields[0]["field_uid"].as_str().unwrap().to_owned();
    let secret_fuid = fields[1]["field_uid"].as_str().unwrap().to_owned();

    let (st, rec, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{table_uid}/records"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "values": {
                primary_fuid: "星河精密仪器采购单",
                secret_fuid: "SUPER_SECRET_BANK_998877"
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "record: {rec}");
    let record_uid = rec["record"]["record_uid"].as_str().unwrap().to_owned();

    // 6. Resource #6: Workbook (visible sheet indexed)
    let (st, wb, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "name": "季度利润核算簿" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "wb: {wb}");
    let wb_uid = wb["workbook"]["workbook_uid"].as_str().unwrap().to_owned();
    let sheet1_uid = wb["workbook"]["active_sheet_uid"]
        .as_str()
        .or_else(|| wb["workbook"]["sheets"][0]["sheet_uid"].as_str())
        .or_else(|| wb["sheets"][0]["sheet_uid"].as_str())
        .unwrap_or_else(|| panic!("missing sheet_uid in {wb}"))
        .to_owned();

    let (st, lease_v, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/lease"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "lease: {lease_v}");

    let (st, cells_v, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/cells"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "expected_version": wb["workbook"]["current_version"],
            "patches": [
                { "sheet_uid": sheet1_uid, "row": 0, "col": 0, "input": "华东大区毛利汇总指标" }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "cells: {cells_v}");

    // 7. Resource #7: File (filename + extractable text)
    let file_uid = upload_text_file(
        &app,
        &cookie,
        &csrf,
        &puid,
        "年度审计说明_AuditMemo.txt",
        "本附件包含专项合规核查要点与归档编号 ZQ-2026-ALPHA。".as_bytes(),
    )
    .await;

    // --- Verify all 7 resource types are searchable ---
    // #1 Project (mixed CJK + English)
    let (st, r_proj, _) = json_req(
        &app,
        "GET",
        &format!("/api/v1/search?q={}", pct_encode("财务报销 Alpha")),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(r_proj["embedding_enabled"], false);
    assert_eq!(r_proj["mode"], "keyword");
    assert!(
        r_proj["hits"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["resource_type"] == "project" && h["resource_uid"] == puid),
        "project hit missing: {r_proj}"
    );

    // #2 Task title boost + single-char CJK fallback '锁'
    let (st, r_title_boost, _) = json_req(
        &app,
        "GET",
        &format!("/api/v1/search?q={}&types=task", pct_encode("预算审批")),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let task_hits = r_title_boost["hits"].as_array().unwrap();
    assert_eq!(task_hits.len(), 2, "both tasks match: {r_title_boost}");
    assert_eq!(
        task_hits[0]["resource_uid"], task1_uid,
        "title match must outrank body-only match"
    );

    let (st, r_single, _) = json_req(
        &app,
        "GET",
        &format!("/api/v1/search?q={}", pct_encode("锁")),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        r_single["hits"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["resource_uid"] == task1_uid),
        "single-char CJK query '锁' must match: {r_single}"
    );

    // #3 Comment + English prefix matching ('reimburse*')
    let (st, r_comm, _) = json_req(
        &app,
        "GET",
        &format!("/api/v1/search?q={}", pct_encode("reimburse*")),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        r_comm["hits"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["resource_type"] == "comment" && h["resource_uid"] == comment_uid),
        "comment prefix match missing: {r_comm}"
    );

    // #4 Document + exact phrase verification (matches doc block, rejects disconnected words in task2)
    let (st, r_phrase, _) = json_req(
        &app,
        "GET",
        &format!("/api/v1/search?q={}", pct_encode("\"项目管理规范\"")),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let phrase_hits = r_phrase["hits"].as_array().unwrap();
    assert!(
        phrase_hits
            .iter()
            .any(|h| h["resource_type"] == "doc" && h["resource_uid"] == doc_uid),
        "doc exact phrase hit missing: {r_phrase}"
    );
    assert!(
        !phrase_hits.iter().any(|h| h["resource_uid"] == task2_uid),
        "exact phrase verification must reject disconnected words in task2: {r_phrase}"
    );

    // #5 Table & Record + sensitive field NEVER indexed
    let (st, r_tbl, _) = json_req(
        &app,
        "GET",
        &format!("/api/v1/search?q={}", pct_encode("VendorSettlement")),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        r_tbl["hits"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["resource_type"] == "table" && h["resource_uid"] == table_uid),
        "table hit missing: {r_tbl}"
    );

    let (st, r_rec, _) = json_req(
        &app,
        "GET",
        &format!("/api/v1/search?q={}", pct_encode("星河精密")),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        r_rec["hits"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["resource_type"] == "record" && h["resource_uid"] == record_uid),
        "record hit missing: {r_rec}"
    );

    let (st, r_secret, _) = json_req(
        &app,
        "GET",
        &format!(
            "/api/v1/search?q={}",
            pct_encode("SUPER_SECRET_BANK_998877")
        ),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        r_secret["total"], 0,
        "sensitive field value must NEVER be indexed or returned: {r_secret}"
    );

    // #6 Workbook visible sheet content
    let (st, r_wb, _) = json_req(
        &app,
        "GET",
        &format!("/api/v1/search?q={}", pct_encode("华东大区毛利")),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        r_wb["hits"].as_array().unwrap().iter().any(|h| {
            h["resource_type"] == "workbook"
                && h["resource_uid"] == wb_uid
                && h["location_anchor"]
                    .as_str()
                    .unwrap_or("")
                    .starts_with("sheet:")
        }),
        "workbook hit with sheet anchor missing: {r_wb}"
    );

    // #7 File name & extractable text
    let (st, r_file, _) = json_req(
        &app,
        "GET",
        &format!("/api/v1/search?q={}", pct_encode("合规核查要点")),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        r_file["hits"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["resource_type"] == "file" && h["resource_uid"] == file_uid),
        "file extracted text hit missing: {r_file}"
    );

    // --- Incremental update & delete ---
    let (st, _, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tasks/{task1_uid}"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "title": "预算审批流程已更新V2" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, r_updated, _) = json_req(
        &app,
        "GET",
        &format!("/api/v1/search?q={}", pct_encode("已更新V2")),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let upd_hit = r_updated["hits"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["resource_uid"] == task1_uid)
        .expect("updated task must be searchable");
    assert!(upd_hit["content_version"].as_i64().unwrap() >= 2);

    // Delete task2 and confirm it disappears immediately
    let (st, _, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tasks/{task2_uid}/delete"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, r_del, _) = json_req(
        &app,
        "GET",
        &format!("/api/v1/search?q={}", pct_encode("普通杂项任务")),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(r_del["total"], 0, "deleted task must not appear: {r_del}");

    // --- Full index rebuild ---
    let (st, st_before, _) = json_req(
        &app,
        "GET",
        "/api/v1/search/index-status",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let ver_before = st_before["index_version"].as_i64().unwrap();

    let (st, rebuilt, _) = json_req(
        &app,
        "POST",
        "/api/v1/search/rebuild",
        Some(&cookie),
        Some(&csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "rebuild: {rebuilt}");
    let ver_after = rebuilt["index_version"].as_i64().unwrap();
    assert_eq!(ver_after, ver_before + 1);
    assert!(rebuilt["indexed_count"].as_i64().unwrap() >= 7);

    let (st, r_after_rebuild, _) = json_req(
        &app,
        "GET",
        &format!("/api/v1/search?q={}", pct_encode("合规核查要点")),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(r_after_rebuild["index_version"], ver_after);
    assert_eq!(r_after_rebuild["total"], 1);
}

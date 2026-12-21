//! T063 integration tests: authorized references (`member`, `agent`, `task`, `document`,
//! `attachment`), `/reference-candidates`, zero-leak stale reference redaction, monotonic
//! `auto_number` across batch create & delete, and read-only system audit fields
//! (`created_at`, `created_by`, `updated_at`, `updated_by`).

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use nookrel_adapters::db::DbPool;
use nookrel_web::auth_api::AppServices;
use nookrel_web::{WebState, build_router_with_state};
use serde_json::{Value, json};
use std::collections::HashSet;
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

async fn make_app() -> (axum::Router, Arc<AppServices>, TempDirGuard) {
    let tmp = TempDirGuard::new("t063");
    let db_path = tmp.0.join("nookrel.sqlite");
    let pool = DbPool::open(&db_path, 1, 32).unwrap();
    let services = Arc::new(
        AppServices::new(pool, &tmp.0, Some("init-tok-t063"), false, None, None)
            .await
            .unwrap(),
    );
    let state = WebState {
        services: Some(services.clone()),
        ..WebState::default()
    };
    (build_router_with_state(state), services, tmp)
}

async fn send_json_raw(
    app: &axum::Router,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
    csrf: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Option<String>, String, Value) {
    let mut b = Request::builder().method(method).uri(uri);
    if let Some(c) = cookie {
        b = b.header(header::COOKIE, c);
    }
    if let Some(t) = csrf {
        b = b
            .header("x-csrf-token", t)
            .header(header::ORIGIN, "http://localhost")
            .header(header::HOST, "localhost");
    }
    let req = if let Some(v) = body {
        b = b.header(header::CONTENT_TYPE, "application/json");
        b.body(Body::from(v.to_string())).unwrap()
    } else {
        b.body(Body::empty()).unwrap()
    };
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let set_cookie = resp
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .next()
        .and_then(|s| s.split(';').next())
        .map(str::to_owned);
    let bytes = axum::body::to_bytes(resp.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    let raw = String::from_utf8_lossy(&bytes).into_owned();
    let val = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, set_cookie, raw, val)
}

async fn send_json(
    app: &axum::Router,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
    csrf: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Option<String>, Value) {
    let (st, ck, _, val) = send_json_raw(app, method, uri, cookie, csrf, body).await;
    (st, ck, val)
}

async fn upload_small_file(
    app: &axum::Router,
    project_uid: &str,
    cookie: &str,
    csrf: &str,
    file_name: &str,
    content: &[u8],
) -> String {
    let b3 = nookrel_domain::blake3_hex(content);
    let (st, _, sess) = send_json(
        app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/uploads"),
        Some(cookie),
        Some(csrf),
        Some(json!({
            "file_name": file_name,
            "declared_mime": "text/plain",
            "total_size_bytes": content.len() as i64,
            "chunk_size_bytes": content.len().max(1) as i64,
            "expected_blake3": b3
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create upload failed: {sess}");
    let suid = sess["session_uid"].as_str().unwrap().to_owned();

    let put_req = Request::builder()
        .method(Method::PUT)
        .uri(format!(
            "/api/v1/projects/{project_uid}/uploads/{suid}/chunks/0"
        ))
        .header(header::HOST, "localhost")
        .header(header::ORIGIN, "http://localhost")
        .header(header::COOKIE, cookie)
        .header("x-csrf-token", csrf)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .body(Body::from(content.to_vec()))
        .unwrap();
    let put_resp = app.clone().oneshot(put_req).await.unwrap();
    assert_eq!(put_resp.status(), StatusCode::OK);

    let (st, _, done) = send_json(
        app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/uploads/{suid}/complete"),
        Some(cookie),
        Some(csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "complete upload failed: {done}");
    done["file_uid"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn t063_authorized_refs_stale_redaction_system_fields_and_auto_number() {
    let (app, _services, _tmp) = make_app().await;

    // 1. Bootstrap team owner and create editor1, editor2, outsider
    let (st, _, _) = send_json(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t063",
            "team_name": "Nookrel T063 Team",
            "admin_username": "owner63",
            "admin_password": "Password123!@#"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, own_c_opt, own_l) = send_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "owner63", "password": "Password123!@#" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let own_c = own_c_opt.unwrap();
    let own_csrf = own_l["csrf_token"].as_str().unwrap().to_owned();

    let (st, _, u1) = send_json(
        &app,
        "POST",
        "/api/v1/auth/admin/users",
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "username": "editor1_63", "password": "Password123!@#" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let editor1_uid = u1["user_uid"].as_str().unwrap().to_owned();

    let (st, _, u2) = send_json(
        &app,
        "POST",
        "/api/v1/auth/admin/users",
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "username": "editor2_63", "password": "Password123!@#" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let editor2_uid = u2["user_uid"].as_str().unwrap().to_owned();

    let (st, _, u3) = send_json(
        &app,
        "POST",
        "/api/v1/auth/admin/users",
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "username": "outsider_63", "password": "Password123!@#" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let outsider_uid = u3["user_uid"].as_str().unwrap().to_owned();

    // Create two projects P1 and P2
    let (st, _, p1_resp) = send_json(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "name": "T063 Project Alpha" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let p1 = p1_resp["project"]["project_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, _, p2_resp) = send_json(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "name": "T063 Project Beta" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let p2 = p2_resp["project"]["project_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    // Add editor1 & editor2 to P1; add outsider ONLY to P2
    for uid in [&editor1_uid, &editor2_uid] {
        let (st, _, _) = send_json(
            &app,
            "POST",
            &format!("/api/v1/projects/{p1}/members"),
            Some(&own_c),
            Some(&own_csrf),
            Some(json!({ "subject_kind": "human", "subject_uid": uid, "role": "editor" })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
    }
    let (st, _, _) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{p2}/members"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "subject_kind": "human", "subject_uid": outsider_uid, "role": "editor" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Register two Agents: agent_in granted to P1, agent_out NOT granted to P1
    let (st, _, ag_in) = send_json(
        &app,
        "POST",
        "/api/v1/agents",
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "display_name": "AgentInT063",
            "responsibility": "Project Alpha automation",
            "owner_user_uid": editor1_uid,
            "rest_enabled": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create agent_in failed: {ag_in}");
    let agent_in_uid = ag_in["agent_uid"].as_str().unwrap().to_owned();

    let (st, _, ag_out) = send_json(
        &app,
        "POST",
        "/api/v1/agents",
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "display_name": "AgentOutT063",
            "responsibility": "External automation",
            "owner_user_uid": outsider_uid,
            "rest_enabled": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create agent_out failed: {ag_out}");
    let agent_out_uid = ag_out["agent_uid"].as_str().unwrap().to_owned();

    let (st, _, _) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{p1}/members"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "subject_kind": "agent", "subject_uid": agent_in_uid, "role": "editor" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Log in editor1 and editor2
    let (st, e1_c_opt, e1_l) = send_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "editor1_63", "password": "Password123!@#" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let e1_c = e1_c_opt.unwrap();
    let e1_csrf = e1_l["csrf_token"].as_str().unwrap().to_owned();

    let (st, e2_c_opt, e2_l) = send_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "editor2_63", "password": "Password123!@#" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let e2_c = e2_c_opt.unwrap();
    let e2_csrf = e2_l["csrf_token"].as_str().unwrap().to_owned();

    // 2. Create tasks, documents, and attachments in P1 and P2
    let secret_task_title = "CLASSIFIED-LAUNCH-CODE-9918";
    let secret_doc_title = "CONFIDENTIAL-ROADMAP-4421";
    let secret_file_name = "secret-budget-7731.txt";

    let (st, _, t1) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{p1}/tasks"),
        Some(&e1_c),
        Some(&e1_csrf),
        Some(json!({ "title": secret_task_title })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create t1 failed: {t1}");
    let t1_uid = t1["task_uid"].as_str().unwrap().to_owned();

    let (st, _, t2) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{p2}/tasks"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "title": "Cross-Project Task P2" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create t2 failed: {t2}");
    let t2_uid = t2["task_uid"].as_str().unwrap().to_owned();

    let (st, _, d1) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{p1}/docs"),
        Some(&e1_c),
        Some(&e1_csrf),
        Some(json!({ "title": secret_doc_title, "blocks": [] })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create d1 failed: {d1}");
    let d1_uid = d1["document"]["doc_uid"].as_str().unwrap().to_owned();

    let (st, _, d2) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{p2}/docs"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "title": "Cross-Project Doc P2", "blocks": [] })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create d2 failed: {d2}");
    let d2_uid = d2["document"]["doc_uid"].as_str().unwrap().to_owned();

    let file1_uid =
        upload_small_file(&app, &p1, &e1_c, &e1_csrf, secret_file_name, b"p1-secret").await;
    let file2_uid =
        upload_small_file(&app, &p2, &own_c, &own_csrf, "other-p2.txt", b"p2-file").await;

    // 3. Create table in P1 containing all reference & system fields
    let (st, _, tbl) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{p1}/tables"),
        Some(&e1_c),
        Some(&e1_csrf),
        Some(json!({
            "name": "引用与系统字段测试表",
            "fields": [
                { "name": "标题", "field_type": "text", "is_primary": true },
                { "name": "负责人", "field_type": "member" },
                { "name": "执行Agent", "field_type": "agent" },
                { "name": "关联任务", "field_type": "task" },
                { "name": "关联文档", "field_type": "document" },
                { "name": "关联附件", "field_type": "attachment" },
                {
                    "name": "编号",
                    "field_type": "auto_number",
                    "config": { "prefix": "AST-", "pad_width": 4 }
                },
                { "name": "创建时间", "field_type": "created_at" },
                { "name": "创建人", "field_type": "created_by" },
                { "name": "修改时间", "field_type": "updated_at" },
                { "name": "修改人", "field_type": "updated_by" }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create table failed: {tbl}");
    let tuid = tbl["table"]["table_uid"].as_str().unwrap().to_owned();
    let fields = tbl["table"]["fields"].as_array().unwrap();
    let f_title = fields[0]["field_uid"].as_str().unwrap().to_owned();
    let f_member = fields[1]["field_uid"].as_str().unwrap().to_owned();
    let f_agent = fields[2]["field_uid"].as_str().unwrap().to_owned();
    let f_task = fields[3]["field_uid"].as_str().unwrap().to_owned();
    let f_doc = fields[4]["field_uid"].as_str().unwrap().to_owned();
    let f_file = fields[5]["field_uid"].as_str().unwrap().to_owned();
    let f_auto = fields[6]["field_uid"].as_str().unwrap().to_owned();
    let f_created_at = fields[7]["field_uid"].as_str().unwrap().to_owned();
    let f_created_by = fields[8]["field_uid"].as_str().unwrap().to_owned();
    let f_updated_at = fields[9]["field_uid"].as_str().unwrap().to_owned();
    let f_updated_by = fields[10]["field_uid"].as_str().unwrap().to_owned();

    // 4. Verify GET /reference-candidates for all 5 kinds + invalid kind rejection
    let (st, _, cand_task) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{p1}/tables/{tuid}/reference-candidates?kind=task"),
        Some(&e1_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "task candidates failed: {cand_task}");
    let task_cands = cand_task["candidates"].as_array().unwrap();
    assert_eq!(task_cands.len(), 1);
    assert_eq!(task_cands[0]["uid"], t1_uid);
    assert_eq!(task_cands[0]["label"], secret_task_title);
    assert_eq!(task_cands[0]["kind"], "task");

    let (st, _, cand_doc) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{p1}/tables/{tuid}/reference-candidates?kind=document"),
        Some(&e1_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let doc_cands = cand_doc["candidates"].as_array().unwrap();
    assert_eq!(doc_cands.len(), 1);
    assert_eq!(doc_cands[0]["uid"], d1_uid);
    assert_eq!(doc_cands[0]["label"], secret_doc_title);

    let (st, _, cand_att) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{p1}/tables/{tuid}/reference-candidates?kind=attachment"),
        Some(&e1_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let att_cands = cand_att["candidates"].as_array().unwrap();
    assert_eq!(att_cands.len(), 1);
    assert_eq!(att_cands[0]["uid"], file1_uid);
    assert_eq!(att_cands[0]["label"], secret_file_name);

    let (st, _, cand_mem) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{p1}/tables/{tuid}/reference-candidates?kind=member"),
        Some(&e1_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let mem_uids: HashSet<&str> = cand_mem["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["uid"].as_str())
        .collect();
    assert!(mem_uids.contains(editor1_uid.as_str()));
    assert!(mem_uids.contains(editor2_uid.as_str()));
    assert!(!mem_uids.contains(outsider_uid.as_str()));

    let (st, _, cand_ag) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{p1}/tables/{tuid}/reference-candidates?kind=agent"),
        Some(&e1_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let ag_cands = cand_ag["candidates"].as_array().unwrap();
    assert_eq!(ag_cands.len(), 1);
    assert_eq!(ag_cands[0]["uid"], agent_in_uid);
    assert_eq!(ag_cands[0]["label"], "AgentInT063");

    let (st, _, bad_kind) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{p1}/tables/{tuid}/reference-candidates?kind=unknown"),
        Some(&e1_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(bad_kind["code"], "VALIDATION_ERROR");

    // 5. Reject cross-project task/doc/attachment, non-project member, and unauthorized agent (400)
    let forbidden_ref_cases = vec![
        ("cross-project task", json!({ f_task.clone(): t2_uid })),
        ("cross-project doc", json!({ f_doc.clone(): d2_uid })),
        (
            "cross-project attachment",
            json!({ f_file.clone(): file2_uid }),
        ),
        (
            "non-project member",
            json!({ f_member.clone(): outsider_uid }),
        ),
        (
            "unauthorized agent",
            json!({ f_agent.clone(): agent_out_uid }),
        ),
    ];
    for (label, vals) in forbidden_ref_cases {
        let (st, _, err_body) = send_json(
            &app,
            "POST",
            &format!("/api/v1/projects/{p1}/tables/{tuid}/records"),
            Some(&e1_c),
            Some(&e1_csrf),
            Some(json!({ "values": vals })),
        )
        .await;
        assert_eq!(
            st,
            StatusCode::BAD_REQUEST,
            "expected 400 for {label}, got {err_body}"
        );
        assert_eq!(err_body["code"], "VALIDATION_ERROR");
    }

    // 6. Reject manual write attempts on all 5 system read-only fields (400 VALIDATION_ERROR)
    let system_write_cases = vec![
        ("auto_number", json!({ f_auto.clone(): "AST-9999" })),
        (
            "created_at",
            json!({ f_created_at.clone(): "2020-01-01T00:00:00Z" }),
        ),
        ("created_by", json!({ f_created_by.clone(): editor1_uid })),
        (
            "updated_at",
            json!({ f_updated_at.clone(): "2020-01-01T00:00:00Z" }),
        ),
        ("updated_by", json!({ f_updated_by.clone(): editor1_uid })),
    ];
    for (label, vals) in system_write_cases {
        let (st, _, err_body) = send_json(
            &app,
            "POST",
            &format!("/api/v1/projects/{p1}/tables/{tuid}/records"),
            Some(&e1_c),
            Some(&e1_csrf),
            Some(json!({ "values": vals })),
        )
        .await;
        assert_eq!(
            st,
            StatusCode::BAD_REQUEST,
            "expected 400 for manual write to {label}, got {err_body}"
        );
        assert_eq!(err_body["code"], "VALIDATION_ERROR");
    }

    // 7. Create valid record with all 5 authorized references by editor1
    let (st, _, rec_resp) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{p1}/tables/{tuid}/records"),
        Some(&e1_c),
        Some(&e1_csrf),
        Some(json!({
            "values": {
                f_title.clone(): "核心资产记录",
                f_member.clone(): editor1_uid,
                f_agent.clone(): agent_in_uid,
                f_task.clone(): t1_uid,
                f_doc.clone(): d1_uid,
                f_file.clone(): file1_uid
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create record failed: {rec_resp}");
    let rec = &rec_resp["record"];
    let rec_uid = rec["record_uid"].as_str().unwrap().to_owned();
    assert_eq!(rec["values"][&f_auto], "AST-0001");
    assert_eq!(rec["values"][&f_created_by], editor1_uid);
    assert_eq!(rec["values"][&f_updated_by], editor1_uid);
    assert!(rec["values"][&f_created_at].as_str().unwrap().contains('T'));
    assert!(rec["values"][&f_updated_at].as_str().unwrap().contains('T'));
    assert_eq!(
        rec["values"][&f_member],
        json!({ "ref_uid": editor1_uid, "kind": "member", "label": "editor1_63", "stale": false })
    );
    assert_eq!(
        rec["values"][&f_agent],
        json!({ "ref_uid": agent_in_uid, "kind": "agent", "label": "AgentInT063", "stale": false })
    );
    assert_eq!(
        rec["values"][&f_task],
        json!({ "ref_uid": t1_uid, "kind": "task", "label": secret_task_title, "stale": false })
    );
    assert_eq!(
        rec["values"][&f_doc],
        json!({ "ref_uid": d1_uid, "kind": "document", "label": secret_doc_title, "stale": false })
    );
    assert_eq!(
        rec["values"][&f_file],
        json!({ "ref_uid": file1_uid, "kind": "attachment", "label": secret_file_name, "stale": false })
    );

    // Manual PATCH attempt on auto_number / updated_by must also return 400 VALIDATION_ERROR
    for vals in [
        json!({ f_auto.clone(): "AST-0002" }),
        json!({ f_updated_by.clone(): editor2_uid }),
    ] {
        let (st, _, err_body) = send_json(
            &app,
            "PATCH",
            &format!("/api/v1/projects/{p1}/tables/{tuid}/records/{rec_uid}"),
            Some(&e2_c),
            Some(&e2_csrf),
            Some(json!({ "values": vals })),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "expected 400: {err_body}");
        assert_eq!(err_body["code"], "VALIDATION_ERROR");
    }

    // 8. editor2 modifies the record -> created_by stays editor1, updated_by becomes editor2
    let (st, _, upd_resp) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{p1}/tables/{tuid}/records/{rec_uid}"),
        Some(&e2_c),
        Some(&e2_csrf),
        Some(json!({
            "values": { f_title.clone(): "核心资产记录-已修订" }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "update record failed: {upd_resp}");
    assert_eq!(upd_resp["record"]["values"][&f_auto], "AST-0001");
    assert_eq!(upd_resp["record"]["values"][&f_created_by], editor1_uid);
    assert_eq!(upd_resp["record"]["values"][&f_updated_by], editor2_uid);
    assert_eq!(
        upd_resp["record"]["values"][&f_task]["label"],
        secret_task_title
    );

    // Verify column projection hydrates projected system/ref fields and excludes unprojected fields
    let (st, _, proj_page) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{p1}/tables/{tuid}/records?fields={f_task},{f_updated_by}"),
        Some(&e1_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let proj_vals = proj_page["records"][0]["values"].as_object().unwrap();
    assert_eq!(proj_vals.len(), 2);
    assert_eq!(proj_vals[&f_updated_by], editor2_uid);
    assert_eq!(proj_vals[&f_task]["label"], secret_task_title);
    assert!(!proj_vals.contains_key(&f_title));
    assert!(!proj_vals.contains_key(&f_created_at));

    // 9. Soft-delete referenced task, document, and file -> verify zero-leak stale redaction!
    let (st, _, _) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{p1}/tasks/{t1_uid}/delete"),
        Some(&e1_c),
        Some(&e1_csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, _) = send_json(
        &app,
        "POST",
        &format!("/api/v1/docs/{d1_uid}/delete"),
        Some(&e1_c),
        Some(&e1_csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, _) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{p1}/files/{file1_uid}/delete"),
        Some(&e1_c),
        Some(&e1_csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, raw_body, list_body) = send_json_raw(
        &app,
        "GET",
        &format!("/api/v1/projects/{p1}/tables/{tuid}/records"),
        Some(&e1_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "list records failed: {list_body}");
    let rec_after = &list_body["records"][0]["values"];
    assert_eq!(
        rec_after[&f_task],
        json!({ "ref_uid": t1_uid, "stale": true })
    );
    assert_eq!(
        rec_after[&f_doc],
        json!({ "ref_uid": d1_uid, "stale": true })
    );
    assert_eq!(
        rec_after[&f_file],
        json!({ "ref_uid": file1_uid, "stale": true })
    );
    // Zero-leak guarantee across the entire raw HTTP response body!
    assert!(
        !raw_body.contains(secret_task_title),
        "raw response leaked deleted task title: {raw_body}"
    );
    assert!(
        !raw_body.contains(secret_doc_title),
        "raw response leaked deleted doc title: {raw_body}"
    );
    assert!(
        !raw_body.contains(secret_file_name),
        "raw response leaked deleted file name: {raw_body}"
    );

    // Deleted task must no longer appear in /reference-candidates?kind=task
    let (st, _, cand_task_after) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{p1}/tables/{tuid}/reference-candidates?kind=task"),
        Some(&e1_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(cand_task_after["candidates"].as_array().unwrap().is_empty());

    // 10. Batch-create 20 records -> 20 unique monotonic auto_number values;
    //     delete #5 and create #21 -> assigns #21 (never reuses #5)!
    let (st, _, auto_tbl) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{p1}/tables"),
        Some(&e1_c),
        Some(&e1_csrf),
        Some(json!({
            "name": "自动编号批量表",
            "fields": [
                { "name": "名称", "field_type": "text", "is_primary": true },
                { "name": "序号", "field_type": "auto_number" },
                { "name": "创建时间", "field_type": "created_at" }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let auto_tuid = auto_tbl["table"]["table_uid"].as_str().unwrap().to_owned();
    let af_name = auto_tbl["table"]["fields"][0]["field_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let af_seq = auto_tbl["table"]["fields"][1]["field_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let af_cat = auto_tbl["table"]["fields"][2]["field_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let batch_items: Vec<Value> = (1..=20)
        .map(|i| {
            json!({
                "op": "create",
                "values": { af_name.clone(): format!("item-{i:02}") }
            })
        })
        .collect();
    let (st, _, batch_resp) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{p1}/tables/{auto_tuid}/records/batch"),
        Some(&e1_c),
        Some(&e1_csrf),
        Some(json!({
            "expected_schema_version": 1,
            "items": batch_items
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "batch create 20 failed: {batch_resp}");
    let created_arr = batch_resp["batch"]["created"].as_array().unwrap();
    assert_eq!(created_arr.len(), 20);

    let mut seen_nums = HashSet::new();
    let mut rec5_uid = String::new();
    for (idx, item) in created_arr.iter().enumerate() {
        let expected_num = (idx + 1) as i64;
        let actual_num = item["values"][&af_seq].as_i64().unwrap();
        assert_eq!(actual_num, expected_num);
        assert!(seen_nums.insert(actual_num));
        assert!(item["values"][&af_cat].as_str().unwrap().contains('T'));
        if expected_num == 5 {
            rec5_uid = item["record_uid"].as_str().unwrap().to_owned();
        }
    }
    assert_eq!(seen_nums.len(), 20);

    // Delete record #5
    let (st, _, _) = send_json(
        &app,
        "DELETE",
        &format!("/api/v1/projects/{p1}/tables/{auto_tuid}/records/{rec5_uid}"),
        Some(&e1_c),
        Some(&e1_csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Create record #21 -> must assign 21, never reuse 5
    let (st, _, rec21_resp) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{p1}/tables/{auto_tuid}/records"),
        Some(&e1_c),
        Some(&e1_csrf),
        Some(json!({ "values": { af_name.clone(): "item-21" } })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create #21 failed: {rec21_resp}");
    assert_eq!(rec21_resp["record"]["values"][&af_seq], 21);

    let (st, _, final_list) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{p1}/tables/{auto_tuid}/records?limit=50"),
        Some(&e1_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let final_nums: Vec<i64> = final_list["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["values"][&af_seq].as_i64().unwrap())
        .collect();
    assert_eq!(final_nums.len(), 20);
    assert!(!final_nums.contains(&5));
    assert_eq!(*final_nums.last().unwrap(), 21);
}

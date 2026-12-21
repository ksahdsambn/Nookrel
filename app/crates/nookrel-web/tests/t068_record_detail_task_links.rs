//! T068 integration tests: Record Detail drawer payload, comments, file attachments,
//! unified record version history (`create` + `update`), bidirectional Task <-> Record
//! linkage (same-project only, cross-project rejected with 404), sensitive column
//! redaction across `visible_fields`, `record.values`, `history`, and task record-links,
//! and membership revocation zero-leak 404 enforcement.

use axum::body::Body;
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

async fn make_app() -> (axum::Router, Arc<AppServices>, TempDirGuard) {
    let tmp = TempDirGuard::new("t068");
    let db_path = tmp.0.join("nookrel.sqlite");
    let pool = DbPool::open(&db_path, 1, 32).unwrap();
    let services = Arc::new(
        AppServices::new(pool, &tmp.0, Some("init-tok-t068"), false, None, None)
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

async fn put_raw(
    app: &axum::Router,
    uri: &str,
    cookie: &str,
    csrf: &str,
    bytes: Vec<u8>,
) -> (StatusCode, Value) {
    let req = Request::builder()
        .method("PUT")
        .uri(uri)
        .header(header::COOKIE, cookie)
        .header("x-csrf-token", csrf)
        .header(header::ORIGIN, "http://localhost")
        .header(header::HOST, "localhost")
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .body(Body::from(bytes))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let body = axum::body::to_bytes(resp.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    let val = serde_json::from_slice(&body).unwrap_or(Value::Null);
    (status, val)
}

async fn login_user(app: &axum::Router, username: &str) -> (String, String) {
    let (st, ck, body) = send_json(
        app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": username, "password": "Password123!@#" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "login {username} failed: {body}");
    (ck.unwrap(), body["csrf_token"].as_str().unwrap().to_owned())
}

#[tokio::test]
async fn t068_record_detail_task_links_history_sensitive_and_revocation() {
    let (app, _services, _tmp) = make_app().await;

    // 1. Setup team owner + editor, viewer, outsider
    let (st, _, _) = send_json(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t068",
            "team_name": "Nookrel T068 Team",
            "admin_username": "owner68",
            "admin_password": "Password123!@#"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let (own_c, own_csrf) = login_user(&app, "owner68").await;

    let mut uids = Vec::new();
    for uname in ["editor68", "viewer68", "outsider68"] {
        let (st, _, u) = send_json(
            &app,
            "POST",
            "/api/v1/auth/admin/users",
            Some(&own_c),
            Some(&own_csrf),
            Some(json!({ "username": uname, "password": "Password123!@#" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "create {uname} failed: {u}");
        uids.push(u["user_uid"].as_str().unwrap().to_owned());
    }
    let (editor_uid, viewer_uid, outsider_uid) =
        (uids[0].clone(), uids[1].clone(), uids[2].clone());

    // Create Project A and Project B
    let (st, _, proj_a) = send_json(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "name": "T068 Project Alpha" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let puid_a = proj_a["project"]["project_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, _, proj_b) = send_json(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "name": "T068 Project Beta" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let puid_b = proj_b["project"]["project_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    for (puid, uid, role) in [
        (&puid_a, &editor_uid, "editor"),
        (&puid_a, &viewer_uid, "viewer"),
        (&puid_b, &outsider_uid, "editor"),
    ] {
        let (st, _, resp) = send_json(
            &app,
            "POST",
            &format!("/api/v1/projects/{puid}/members"),
            Some(&own_c),
            Some(&own_csrf),
            Some(json!({ "subject_kind": "human", "subject_uid": uid, "role": role })),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "add member {role} failed: {resp}");
    }

    let (ed_c, ed_csrf) = login_user(&app, "editor68").await;
    let (vw_c, vw_csrf) = login_user(&app, "viewer68").await;
    let (out_c, _out_csrf) = login_user(&app, "outsider68").await;

    // 2. Create Table T in Project A with a sensitive column
    let sensitive_policy = json!({
        "sensitive_policy": {
            "enabled": true,
            "classification": "confidential",
            "allow_view_roles": ["project_admin", "team_owner"],
            "allow_edit_roles": ["team_owner"],
            "allow_export_roles": ["team_owner"],
            "allow_outbound": false,
            "allow_model": false,
            "allow_agent": false
        }
    });

    let (st, _, tbl) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid_a}/tables"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "name": "T068 Launch Tracker",
            "fields": [
                { "name": "Title", "field_type": "text", "is_primary": true, "is_required": true },
                { "name": "Notes", "field_type": "text" },
                { "name": "Secret Budget", "field_type": "text" }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create table failed: {tbl}");
    let tuid = tbl["table"]["table_uid"].as_str().unwrap().to_owned();
    let fields = tbl["table"]["fields"].as_array().unwrap();
    let f_title = fields[0]["field_uid"].as_str().unwrap().to_owned();
    let f_notes = fields[1]["field_uid"].as_str().unwrap().to_owned();
    let f_secret = fields[2]["field_uid"].as_str().unwrap().to_owned();

    let (st, _, pol_res) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid_a}/tables/{tuid}/fields/{f_secret}"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "config": sensitive_policy })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "configure sensitive policy failed: {pol_res}"
    );

    // Second table with sensitive PRIMARY field to verify task record-links redaction
    let (st, _, tbl2) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid_a}/tables"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "name": "T068 Confidential Vault",
            "fields": [
                { "name": "Vault Key", "field_type": "text", "is_primary": true, "is_required": true }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create vault table failed: {tbl2}");
    let tuid2 = tbl2["table"]["table_uid"].as_str().unwrap().to_owned();
    let f_vault_prim = tbl2["table"]["fields"][0]["field_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let (st, _, _) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid_a}/tables/{tuid2}/fields/{f_vault_prim}"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "config": sensitive_policy })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // 3. Create Record R (in Table T) and Record R2 (in Table T2)
    let secret_v1 = "TOP-SECRET-T068-V1";
    let secret_v2 = "TOP-SECRET-T068-V2";
    let vault_secret = "SENSITIVE-PRIMARY-SECRET-999";

    let (st, _, rec_resp) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid_a}/tables/{tuid}/records"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "values": {
                f_title.clone(): "Launch Record Alpha",
                f_notes.clone(): "Initial notes",
                f_secret.clone(): secret_v1
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create record failed: {rec_resp}");
    let ruid = rec_resp["record"]["record_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, _, rec2_resp) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid_a}/tables/{tuid2}/records"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "values": {
                f_vault_prim.clone(): vault_secret
            }
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create vault record failed: {rec2_resp}"
    );
    let ruid2 = rec2_resp["record"]["record_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    // 4. Create Task A in Project A and Task B in Project B
    let (st, _, task_a) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid_a}/tasks"),
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({ "title": "Task Alpha Same Project" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create task A failed: {task_a}");
    let tuid_a = task_a["task_uid"].as_str().unwrap().to_owned();

    let (st, _, task_b) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid_b}/tasks"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "title": "Cross Project Task Beta" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create task B failed: {task_b}");
    let tuid_b = task_b["task_uid"].as_str().unwrap().to_owned();

    // 5. Same-project bidirectional linkage + cross-project rejection (404)
    let (st, _, link_ok) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid_a}/tables/{tuid}/records/{ruid}/task-links"),
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({ "task_uid": tuid_a })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "link task A failed: {link_ok}");
    assert_eq!(link_ok["link"]["task_uid"], tuid_a);
    assert_eq!(link_ok["link"]["title"], "Task Alpha Same Project");

    // Also link confidential vault record R2 to Task A
    let (st, _, link2_ok) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid_a}/tables/{tuid2}/records/{ruid2}/task-links"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "task_uid": tuid_a })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "link vault record failed: {link2_ok}"
    );

    // Cross-project task linkage MUST be rejected with 404 and zero cross-project leak
    let (st, _, raw_cross, _cross_body) = send_json_raw(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid_a}/tables/{tuid}/records/{ruid}/task-links"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "task_uid": tuid_b })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::NOT_FOUND,
        "cross-project task link must return 404, got {st}: {raw_cross}"
    );
    assert!(
        !raw_cross.contains("Cross Project Task Beta"),
        "cross-project 404 must not leak target task title"
    );

    // Reverse lookup from Task A: owner sees both titles; viewer sees R title but R2 sensitive primary is redacted!
    let (st, _, raw_own_links, own_links) = send_json_raw(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid_a}/tasks/{tuid_a}/record-links"),
        Some(&own_c),
        None,
        None,
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "owner task record-links failed: {raw_own_links}"
    );
    let own_arr = own_links["links"].as_array().unwrap();
    assert_eq!(own_arr.len(), 2);
    assert!(raw_own_links.contains("Launch Record Alpha"));
    assert!(raw_own_links.contains(vault_secret));

    let (st, _, raw_vw_links, vw_links) = send_json_raw(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid_a}/tasks/{tuid_a}/record-links"),
        Some(&vw_c),
        None,
        None,
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "viewer task record-links failed: {raw_vw_links}"
    );
    assert!(
        !raw_vw_links.contains(vault_secret),
        "viewer task record-links MUST NOT leak sensitive primary field value"
    );
    let vw_r2 = vw_links["links"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["record_uid"] == ruid2)
        .unwrap();
    assert_eq!(vw_r2["primary_value"], ruid2);

    // 6. Upload a real project file and attach it to Record R, post comment, and edit via PATCH
    let file_bytes = b"T068 spec attachment payload".to_vec();
    let file_b3 = nookrel_domain::blake3_hex(&file_bytes);
    let (st, _, up_sess) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid_a}/uploads"),
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({
            "file_name": "spec.txt",
            "declared_mime": "text/plain",
            "total_size_bytes": file_bytes.len() as i64,
            "chunk_size_bytes": 1024,
            "expected_blake3": file_b3
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create upload failed: {up_sess}");
    let suid = up_sess["session_uid"].as_str().unwrap().to_owned();

    let (st, chunk_res) = put_raw(
        &app,
        &format!("/api/v1/projects/{puid_a}/uploads/{suid}/chunks/0"),
        &ed_c,
        &ed_csrf,
        file_bytes,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "put chunk failed: {chunk_res}");

    let (st, _, pub_res) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid_a}/uploads/{suid}/complete"),
        Some(&ed_c),
        Some(&ed_csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "complete upload failed: {pub_res}");
    let file_uid = pub_res["file_uid"].as_str().unwrap().to_owned();

    let (st, _, att_res) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid_a}/tables/{tuid}/records/{ruid}/attachments"),
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({ "file_uid": file_uid })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "attach file failed: {att_res}");
    assert_eq!(att_res["attachment"]["file_uid"], file_uid);
    assert_eq!(att_res["attachment"]["name"], "spec.txt");

    let (st, _, cmt_res) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid_a}/tables/{tuid}/records/{ruid}/comments"),
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({ "body": "Ready for review from detail drawer" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "post comment failed: {cmt_res}");
    assert_eq!(
        cmt_res["comment"]["body"],
        "Ready for review from detail drawer"
    );

    // Edit record via PATCH (updates both public Notes and sensitive Secret Budget)
    let (st, _, patch_res) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid_a}/tables/{tuid}/records/{ruid}"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "values": {
                f_notes.clone(): "Updated from detail drawer",
                f_secret.clone(): secret_v2
            },
            "expected_version": 1
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "patch record failed: {patch_res}");
    assert_eq!(patch_res["record"]["version"], json!(2));

    // Verify owner detail view: top-level RecordDetailPayload fields, comments, attachments, linked_tasks, history
    let (st, _, raw_own_det, own_det) = send_json_raw(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid_a}/tables/{tuid}/records/{ruid}"),
        Some(&own_c),
        None,
        None,
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "owner get_record_detail failed: {raw_own_det}"
    );
    assert_eq!(own_det["record"]["record_uid"], ruid);
    assert_eq!(own_det["record"]["version"], json!(2));
    assert_eq!(
        own_det["record"]["values"][&f_notes],
        "Updated from detail drawer"
    );
    assert_eq!(own_det["record"]["values"][&f_secret], secret_v2);
    assert_eq!(
        own_det["deep_link"],
        format!("/projects/{puid_a}/tables/{tuid}/records/{ruid}")
    );
    assert_eq!(own_det["visible_fields"].as_array().unwrap().len(), 3);
    assert_eq!(own_det["hidden_sensitive_count"], json!(0));
    assert_eq!(own_det["comments"].as_array().unwrap().len(), 1);
    assert_eq!(own_det["attachments"].as_array().unwrap().len(), 1);
    assert_eq!(own_det["linked_tasks"].as_array().unwrap().len(), 1);
    assert_eq!(own_det["linked_tasks"][0]["task_uid"], tuid_a);

    let own_hist = own_det["history"].as_array().unwrap();
    assert_eq!(own_hist.len(), 2, "history must record create + update");
    assert_eq!(own_hist[0]["version"], json!(2));
    assert_eq!(own_hist[0]["action"], "update");
    assert_eq!(own_hist[1]["version"], json!(1));
    assert_eq!(own_hist[1]["action"], "create");

    // 7. Sensitive column redaction for viewer across visible_fields, record.values, and history
    let (st, _, raw_vw_det, vw_det) = send_json_raw(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid_a}/tables/{tuid}/records/{ruid}"),
        Some(&vw_c),
        None,
        None,
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "viewer get_record_detail failed: {raw_vw_det}"
    );
    assert!(
        !raw_vw_det.contains(secret_v1),
        "viewer detail MUST NOT contain v1 plaintext secret"
    );
    assert!(
        !raw_vw_det.contains(secret_v2),
        "viewer detail MUST NOT contain v2 plaintext secret"
    );
    assert_eq!(vw_det["hidden_sensitive_count"], json!(1));
    assert!(
        !vw_det["visible_fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["field_uid"] == f_secret),
        "sensitive field must be stripped from visible_fields"
    );
    assert!(
        vw_det["record"]["values"].get(&f_secret).is_none(),
        "sensitive field must be stripped from record.values"
    );
    for h in vw_det["history"].as_array().unwrap() {
        assert!(
            !h["changed_fields"]
                .as_array()
                .unwrap()
                .iter()
                .any(|x| x == &f_secret),
            "sensitive field_uid must be stripped from history.changed_fields"
        );
        assert!(h["before_values"].get(&f_secret).is_none());
        assert!(h["after_values"].get(&f_secret).is_none());
    }

    // Viewer cannot mutate comments, attachments, or task links
    let (st, _, _) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid_a}/tables/{tuid}/records/{ruid}/comments"),
        Some(&vw_c),
        Some(&vw_csrf),
        Some(json!({ "body": "Viewer comment attempt" })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // 8. Unlink Task A from Record R and verify both sides update
    let (st, _, unlink_res) = send_json(
        &app,
        "DELETE",
        &format!("/api/v1/projects/{puid_a}/tables/{tuid}/records/{ruid}/task-links/{tuid_a}"),
        Some(&ed_c),
        Some(&ed_csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "unlink task failed: {unlink_res}");
    assert_eq!(unlink_res["unlinked"], json!(true));

    let (st, _, det_after_unlink) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid_a}/tables/{tuid}/records/{ruid}"),
        Some(&ed_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        det_after_unlink["linked_tasks"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    let (st, _, task_links_after) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid_a}/tasks/{tuid_a}/record-links"),
        Some(&ed_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        !task_links_after["links"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["record_uid"] == ruid),
        "unlinked record must no longer appear on task"
    );

    // 9. Membership revocation: remove viewer from Project A -> 404 with ZERO title/existence leak!
    let (st, _, rem_res) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid_a}/members/remove"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "subject_uid": viewer_uid })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "remove viewer failed: {rem_res}");

    for (label, ck) in [("revoked_viewer", &vw_c), ("outsider", &out_c)] {
        let (st, _, raw_404, _body_404) = send_json_raw(
            &app,
            "GET",
            &format!("/api/v1/projects/{puid_a}/tables/{tuid}/records/{ruid}"),
            Some(ck),
            None,
            None,
        )
        .await;
        assert_eq!(
            st,
            StatusCode::NOT_FOUND,
            "{label} must get 404 on record detail, got {st}: {raw_404}"
        );
        for forbidden_leak in [
            "Launch Record Alpha",
            "Updated from detail drawer",
            "Ready for review from detail drawer",
            "T068 Launch Tracker",
            secret_v1,
            secret_v2,
            "spec.txt",
        ] {
            assert!(
                !raw_404.contains(forbidden_leak),
                "{label} 404 response leaked {forbidden_leak:?}: {raw_404}"
            );
        }

        let (st_tl, _, raw_tl_404, _) = send_json_raw(
            &app,
            "GET",
            &format!("/api/v1/projects/{puid_a}/tasks/{tuid_a}/record-links"),
            Some(ck),
            None,
            None,
        )
        .await;
        assert_eq!(
            st_tl,
            StatusCode::NOT_FOUND,
            "{label} must get 404 on task record-links, got {st_tl}: {raw_tl_404}"
        );
    }
}

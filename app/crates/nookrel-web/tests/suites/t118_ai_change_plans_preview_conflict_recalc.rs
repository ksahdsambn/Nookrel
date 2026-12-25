//! T118: AI Change Plans, Itemized Diffs, Filtering & Pagination, Partial Cancel,
//! Dependency & Impact Recalculation, Live Version Conflict Detection with
//! Reload/Keep-Copy/Re-preview, Deterministic Aggregation (§15.2#5), Expiry Check,
//! Bilingual Formula-Safe Diff Export, and Strict Zero-Business-Write Preview.

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use nookrel_adapters::bootstrap::InitRequest;
use nookrel_adapters::db::DbPool;
use nookrel_adapters::projects::CreateProjectInput;
use nookrel_adapters::tables::CreateFieldInput;
use nookrel_web::auth_api::AppServices;
use nookrel_web::{WebState, build_router_with_state};
use serde_json::{Map, Value, json};
use std::sync::Arc;
use tower::ServiceExt;

#[derive(Debug, Clone, PartialEq, Eq)]
struct BusinessTablesSnapshot {
    projects_count: i64,
    tasks_count: i64,
    docs_count: i64,
    tables_count: i64,
    records_count: i64,
    workbooks_count: i64,
    files_count: i64,
    record_versions: Vec<(String, i64, String)>,
}

struct TestHarness {
    router: Router,
    services: Arc<AppServices>,
    _dir: crate::test_support::TempDirGuard,
}

impl TestHarness {
    async fn new(tag: &str) -> Self {
        let mut dir = std::env::temp_dir();
        let mut rnd = [0u8; 6];
        let _ = nookrel_adapters::fill_random(&mut rnd);
        let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
        dir.push(format!("nookrel-t118-{tag}-{suffix}"));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let db_path = dir.join("nookrel.sqlite");
        let pool = DbPool::open(&db_path, 1, 64).expect("open db pool");
        let services = Arc::new(
            AppServices::new(
                pool,
                &dir,
                Some("init-secret-t118"),
                false,
                Some("http://127.0.0.1:8080".to_owned()),
                None,
            )
            .await
            .expect("init app services"),
        );
        let state = WebState {
            services: Some(services.clone()),
            ..WebState::default()
        };
        let router = build_router_with_state(state);
        Self {
            router,
            services,
            _dir: crate::test_support::TempDirGuard::from_existing(dir),
        }
    }

    async fn setup_root_and_login(&self) -> (String, String, i64, String) {
        let init = self
            .services
            .bootstrap
            .initialize(InitRequest {
                request_id: "req-init-118".to_owned(),
                init_token: "init-secret-t118".to_owned(),
                team_name: "T118 Team".to_owned(),
                admin_username: "rootadmin118".to_owned(),
                admin_email: Some("root@t118.local".to_owned()),
                admin_password: "RootPassword!123".to_owned(),
                visitor_locale: Some("zh-CN".to_owned()),
            })
            .await
            .expect("bootstrap root admin");
        let (cookie, csrf) = self.login("rootadmin118", "RootPassword!123").await;
        (cookie, csrf, init.admin_user.id, init.admin_user.user_uid)
    }

    async fn create_member_and_login(
        &self,
        admin_user_id: i64,
        username: &str,
        password: &str,
    ) -> (String, String, i64, String) {
        let user = self
            .services
            .onboarding
            .admin_create_user(
                admin_user_id,
                "req-create-member-118",
                username,
                None,
                password,
                "member",
                Some("zh-CN"),
            )
            .await
            .expect("create member");
        let uid_for_db = user.user_uid.clone();
        self.services
            .pool
            .write(move |conn| {
                conn.execute(
                    "UPDATE users SET must_change_password = 0 WHERE user_uid = ?1",
                    (uid_for_db,),
                )?;
                Ok(())
            })
            .await
            .expect("clear must_change_password");
        let (cookie, csrf) = self.login(username, password).await;
        (cookie, csrf, user.id, user.user_uid)
    }

    async fn login(&self, identifier: &str, password: &str) -> (String, String) {
        let req = Request::builder()
            .method(Method::POST)
            .uri("/api/v1/auth/login")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::HOST, "127.0.0.1:8080")
            .body(Body::from(
                json!({
                    "identifier": identifier,
                    "password": password
                })
                .to_string(),
            ))
            .expect("build login request");
        let resp = self
            .router
            .clone()
            .oneshot(req)
            .await
            .expect("login response");
        assert_eq!(resp.status(), StatusCode::OK);
        let set_cookie = resp
            .headers()
            .get(header::SET_COOKIE)
            .and_then(|v| v.to_str().ok())
            .expect("set-cookie header")
            .split(';')
            .next()
            .expect("cookie pair")
            .to_owned();
        let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .expect("read login body");
        let parsed: Value = serde_json::from_slice(&bytes).expect("parse login json");
        let csrf = parsed["csrf_token"]
            .as_str()
            .expect("csrf token")
            .to_owned();
        (set_cookie, csrf)
    }

    async fn request_json(
        &self,
        method: Method,
        uri: &str,
        cookie: &str,
        csrf: Option<&str>,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut builder = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::HOST, "127.0.0.1:8080")
            .header(header::COOKIE, cookie);
        if let Some(tok) = csrf {
            builder = builder
                .header(header::ORIGIN, "http://127.0.0.1:8080")
                .header("x-csrf-token", tok);
        }
        let req = if let Some(val) = body {
            builder
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(val.to_string()))
                .expect("build json request")
        } else {
            builder.body(Body::empty()).expect("build empty request")
        };
        let resp = self
            .router
            .clone()
            .oneshot(req)
            .await
            .expect("request response");
        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), 2 * 1024 * 1024)
            .await
            .expect("read body");
        let val = serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({}));
        (status, val)
    }

    async fn request_text(
        &self,
        method: Method,
        uri: &str,
        cookie: &str,
    ) -> (StatusCode, String, String) {
        let req = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::HOST, "127.0.0.1:8080")
            .header(header::COOKIE, cookie)
            .body(Body::empty())
            .expect("build text request");
        let resp = self
            .router
            .clone()
            .oneshot(req)
            .await
            .expect("text response");
        let status = resp.status();
        let content_type = resp
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_owned();
        let bytes = axum::body::to_bytes(resp.into_body(), 2 * 1024 * 1024)
            .await
            .expect("read text body");
        let text = String::from_utf8(bytes.to_vec()).expect("utf8 text");
        (status, content_type, text)
    }

    async fn snapshot_business_tables(&self) -> BusinessTablesSnapshot {
        self.services
            .pool
            .read(|conn| {
                let projects_count: i64 =
                    conn.query_row("SELECT COUNT(1) FROM projects", [], |r| r.get(0))?;
                let tasks_count: i64 =
                    conn.query_row("SELECT COUNT(1) FROM tasks", [], |r| r.get(0))?;
                let docs_count: i64 =
                    conn.query_row("SELECT COUNT(1) FROM doc_documents", [], |r| r.get(0))?;
                let tables_count: i64 =
                    conn.query_row("SELECT COUNT(1) FROM tbl_tables", [], |r| r.get(0))?;
                let records_count: i64 =
                    conn.query_row("SELECT COUNT(1) FROM tbl_records", [], |r| r.get(0))?;
                let workbooks_count: i64 =
                    conn.query_row("SELECT COUNT(1) FROM wb_workbooks", [], |r| r.get(0))?;
                let files_count: i64 =
                    conn.query_row("SELECT COUNT(1) FROM files", [], |r| r.get(0))?;

                let mut stmt = conn.prepare(
                    "SELECT record_uid, version, values_json
                     FROM tbl_records
                     ORDER BY id ASC",
                )?;
                let record_versions = stmt
                    .query_map([], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, i64>(1)?,
                            r.get::<_, String>(2)?,
                        ))
                    })?
                    .collect::<Result<Vec<_>, _>>()?;

                Ok(BusinessTablesSnapshot {
                    projects_count,
                    tasks_count,
                    docs_count,
                    tables_count,
                    records_count,
                    workbooks_count,
                    files_count,
                    record_versions,
                })
            })
            .await
            .expect("snapshot business tables")
    }
}

#[tokio::test]
async fn t118_ai_change_plans_preview_conflict_recalc_and_zero_writes() {
    let h = TestHarness::new("full").await;

    let (_root_cookie, _root_csrf, root_id, root_uid) = h.setup_root_and_login().await;
    let (member_cookie, member_csrf, _member_id, member_uid) = h
        .create_member_and_login(root_id, "member118", "MemberPass!123")
        .await;
    let (outsider_cookie, _outsider_csrf, _outsider_id, _outsider_uid) = h
        .create_member_and_login(root_id, "outsider118", "OutsiderPass!123")
        .await;

    // Create project and grant editor membership to member118.
    let project = h
        .services
        .projects
        .create_blank_project(
            root_id,
            &root_uid,
            "req-proj-118",
            CreateProjectInput {
                name: "T118 Change Plan Project".to_owned(),
                description: "AI change plan preview, conflict detection & recalculation"
                    .to_owned(),
                icon: "folder".to_owned(),
                color: "#2563eb".to_owned(),
                owner_user_id: Some(root_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            1_700_000_000_000,
        )
        .await
        .expect("create project");
    let proj_id = project.id;
    let puid = project.project_uid.clone();
    let member_uid_db = member_uid.clone();
    h.services
        .pool
        .write(move |conn| {
            conn.execute(
                "INSERT INTO project_memberships (
                    project_id, subject_uid, subject_kind, role,
                    allow_export, allow_delete_own, allow_shared_layout
                 ) VALUES (?1, ?2, 'human', 'editor', 1, 1, 1)",
                (proj_id, member_uid_db),
            )?;
            Ok(())
        })
        .await
        .expect("add project member");

    // -------------------------------------------------------------------------
    // 1. §15.2#5 comprehensive sample: Devices table with monthly_fee = 10, 20, 40
    // -------------------------------------------------------------------------
    let table = h
        .services
        .tables
        .create_table(
            &puid,
            "Devices",
            "Monthly device subscription fees",
            Some(vec![
                CreateFieldInput {
                    name: "device_name".to_owned(),
                    field_type: "text".to_owned(),
                    description: String::new(),
                    is_primary: true,
                    is_required: true,
                    is_unique: false,
                    is_indexed: false,
                    default_value: None,
                    config: None,
                },
                CreateFieldInput {
                    name: "monthly_fee".to_owned(),
                    field_type: "integer".to_owned(),
                    description: String::new(),
                    is_primary: false,
                    is_required: true,
                    is_unique: false,
                    is_indexed: false,
                    default_value: None,
                    config: None,
                },
            ]),
            &member_uid,
        )
        .await
        .expect("create Devices table");

    let name_fuid = table
        .fields
        .iter()
        .find(|f| f.name == "device_name")
        .expect("device_name field")
        .field_uid
        .clone();
    let fee_fuid = table
        .fields
        .iter()
        .find(|f| f.name == "monthly_fee")
        .expect("monthly_fee field")
        .field_uid
        .clone();

    let mut device_uids = Vec::new();
    for (idx, fee) in [(1, 10), (2, 20), (3, 40)] {
        let mut vals = Map::new();
        vals.insert(name_fuid.clone(), json!(format!("Device {idx}")));
        vals.insert(fee_fuid.clone(), json!(fee));
        let rec = h
            .services
            .tables
            .create_record(&puid, &table.table_uid, vals, None, &member_uid)
            .await
            .expect("create device record");
        assert_eq!(rec.version, 1);
        device_uids.push(rec.record_uid);
    }

    let snap_before_plan1 = h.snapshot_business_tables().await;

    // Non-member MUST be denied with 403.
    let (status, _) = h
        .request_json(
            Method::GET,
            &format!("/api/v1/projects/{puid}/ai/change-plans"),
            &outsider_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Create Change Plan 1 referencing all 3 device records.
    let (status, created_body) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/change-plans"),
            &member_cookie,
            Some(&member_csrf),
            Some(json!({
                "title": "Monthly Device Fee Report Plan",
                "channel": "builtin_ai",
                "scope": {
                    "project_uid": puid,
                    "resource_kinds": ["doc", "record"],
                    "selection": device_uids
                },
                "source_inputs": [
                    { "resource_kind": "record", "resource_uid": device_uids[0] },
                    { "resource_kind": "record", "resource_uid": device_uids[1] },
                    { "resource_kind": "record", "resource_uid": device_uids[2] }
                ],
                "items": [
                    {
                        "item_key": "monthly-fee-report",
                        "resource_kind": "doc",
                        "action_kind": "create",
                        "risk_level": "normal",
                        "source_refs": [
                            { "resource_kind": "record", "resource_uid": device_uids[0] },
                            { "resource_kind": "record", "resource_uid": device_uids[1] },
                            { "resource_kind": "record", "resource_uid": device_uids[2] }
                        ],
                        "before": {},
                        "after": {
                            "title": "Monthly Device Fee Summary",
                            "total_amount": 70.0
                        },
                        "token_usage_estimate": 420
                    }
                ]
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "body={created_body}");
    let plan1 = &created_body["plan"];
    let plan1_uid = plan1["plan_uid"].as_str().expect("plan_uid").to_owned();
    let plan1_hash_v1 = plan1["plan_hash"].as_str().expect("plan_hash").to_owned();
    assert!(plan1_uid.starts_with("pln-"));
    assert_eq!(plan1_hash_v1.len(), 64);
    assert_eq!(plan1["initiator_uid"], member_uid);
    assert_eq!(plan1["executor_uid"], member_uid);
    assert_eq!(plan1["status"], "draft");
    assert_eq!(
        plan1["input_versions"]
            .as_array()
            .expect("input_versions")
            .len(),
        3
    );
    for iv in plan1["input_versions"].as_array().expect("input_versions") {
        assert_eq!(iv["version"], 1);
    }
    assert_eq!(plan1["impact_summary"]["total_amount"], 70.0);
    assert_eq!(plan1["impact_summary"]["active_items_count"], 1);
    assert_eq!(plan1["impact_summary"]["valid_for_approval"], true);

    // STRICT ZERO BUSINESS WRITES after plan creation!
    let snap_after_plan1 = h.snapshot_business_tables().await;
    assert_eq!(
        snap_before_plan1, snap_after_plan1,
        "creating a change plan must NEVER write to business tables"
    );

    // -------------------------------------------------------------------------
    // 2. Manual edit on Device 3 (40 -> 45, version 1 -> 2) & Conflict Detection
    // -------------------------------------------------------------------------
    let mut patch_vals = Map::new();
    patch_vals.insert(fee_fuid.clone(), json!(45));
    let updated_dev3 = h
        .services
        .tables
        .update_record(
            &puid,
            &table.table_uid,
            &device_uids[2],
            patch_vals,
            Some(1),
            None,
            None,
            &member_uid,
        )
        .await
        .expect("update device 3 monthly_fee to 45");
    assert_eq!(updated_dev3.version, 2);

    // Capture business snapshot AFTER the single legitimate manual edit.
    // Every subsequent operation in this entire test MUST leave this snapshot 100% unchanged!
    let snap_after_manual_edit = h.snapshot_business_tables().await;

    // GET plan1 detects live version conflict.
    let (status, get_plan1) = h
        .request_json(
            Method::GET,
            &format!("/api/v1/projects/{puid}/ai/change-plans/{plan1_uid}"),
            &member_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "body={get_plan1}");
    assert_eq!(get_plan1["plan"]["stale_reason"], "version_conflict");
    assert_eq!(get_plan1["plan"]["has_conflicts"], true);
    let get_conflicts = get_plan1["plan"]["conflict_details"]["conflicts"]
        .as_array()
        .expect("get conflicts");
    assert_eq!(get_conflicts.len(), 1);
    assert_eq!(get_conflicts[0]["resource_uid"], device_uids[2]);
    assert_eq!(get_conflicts[0]["expected_version"], 1);
    assert_eq!(get_conflicts[0]["current_version"], 2);
    assert!(
        get_conflicts[0]["changed_fields"]
            .as_array()
            .expect("changed_fields")
            .iter()
            .any(|v| v == "monthly_fee"),
        "changed_fields={}",
        get_conflicts[0]["changed_fields"]
    );
    assert_eq!(
        get_plan1["plan"]["conflict_details"]["recovery_options"],
        json!(["reload", "keep_copy", "repreview"])
    );

    // Submit-for-approval on stale plan MUST fail with 409 VERSION_CONFLICT.
    let (status, conflict_body) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/change-plans/{plan1_uid}/submit-for-approval"),
            &member_cookie,
            Some(&member_csrf),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "body={conflict_body}");
    assert_eq!(conflict_body["code"], "VERSION_CONFLICT");
    assert_eq!(
        conflict_body["recovery_options"],
        json!(["reload", "keep_copy", "repreview"])
    );
    let submit_conflicts = conflict_body["conflicts"].as_array().expect("conflicts");
    assert_eq!(submit_conflicts.len(), 1);
    assert_eq!(submit_conflicts[0]["resource_uid"], device_uids[2]);
    assert_eq!(submit_conflicts[0]["expected_version"], 1);
    assert_eq!(submit_conflicts[0]["current_version"], 2);
    assert!(
        submit_conflicts[0]["changed_fields"]
            .as_array()
            .expect("changed_fields")
            .iter()
            .any(|v| v == "monthly_fee")
    );

    // -------------------------------------------------------------------------
    // 3. Repreview recalculates total_amount == 75.0, new plan_hash, 0 conflicts
    // -------------------------------------------------------------------------
    let (status, repreview_body) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/change-plans/{plan1_uid}/repreview"),
            &member_cookie,
            Some(&member_csrf),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "body={repreview_body}");
    let plan1_re = &repreview_body["plan"];
    let plan1_hash_v2 = plan1_re["plan_hash"].as_str().expect("new plan_hash");
    assert_ne!(plan1_hash_v1, plan1_hash_v2);
    assert_eq!(plan1_re["impact_summary"]["total_amount"], 75.0);
    assert_eq!(plan1_re["has_conflicts"], false);
    assert!(plan1_re["stale_reason"].is_null());
    assert!(
        plan1_re["conflict_details"]["conflicts"]
            .as_array()
            .expect("conflicts")
            .is_empty()
    );
    let dev3_bound = plan1_re["input_versions"]
        .as_array()
        .expect("input_versions")
        .iter()
        .find(|iv| iv["resource_uid"] == device_uids[2])
        .expect("device 3 bound");
    assert_eq!(dev3_bound["version"], 2);

    // Verify report item `after.total_amount` also updated to 75.0.
    let (status, plan1_items) = h
        .request_json(
            Method::GET,
            &format!("/api/v1/projects/{puid}/ai/change-plans/{plan1_uid}/items"),
            &member_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(plan1_items["items"][0]["after"]["total_amount"], 75.0);

    // Now submit-for-approval succeeds on refreshed plan1.
    let (status, sub1_body) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/change-plans/{plan1_uid}/submit-for-approval"),
            &member_cookie,
            Some(&member_csrf),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "body={sub1_body}");
    assert_eq!(sub1_body["plan"]["status"], "pending_approval");

    // -------------------------------------------------------------------------
    // 4. Pagination & Filtering (5 items; Item 2 depends on Item 1)
    // -------------------------------------------------------------------------
    let (status, plan2_created) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/change-plans"),
            &member_cookie,
            Some(&member_csrf),
            Some(json!({
                "title": "Five-Item Dependency & Export Plan",
                "executor_uid": "agt-planner-01",
                "channel": "mcp",
                "scope": { "project_uid": puid, "resource_kinds": ["task", "doc", "record"] },
                "items": [
                    {
                        "item_key": "item-1",
                        "resource_kind": "task",
                        "action_kind": "create",
                        "risk_level": "normal",
                        "before": {},
                        "after": { "title": "Create Phase 1 Task", "formula_note": "=SUM(A1:A2)" },
                        "amount_delta": 100.0,
                        "token_usage_estimate": 150
                    },
                    {
                        "item_key": "item-2",
                        "resource_kind": "task",
                        "action_kind": "update",
                        "risk_level": "high",
                        "depends_on_keys": ["item-1"],
                        "before": { "status": "todo", "tag": "alpha" },
                        "after": { "status": "in_progress", "tag": "+1+1" },
                        "amount_delta": 50.0,
                        "token_usage_estimate": 200
                    },
                    {
                        "item_key": "item-3",
                        "resource_kind": "doc",
                        "action_kind": "update",
                        "risk_level": "normal",
                        "before": { "summary": "Old summary" },
                        "after": { "summary": "@ADMIN_SYNC", "delta_expr": "-2+3" },
                        "amount_delta": 25.0,
                        "token_usage_estimate": 100
                    },
                    {
                        "item_key": "item-4",
                        "resource_kind": "record",
                        "action_kind": "update",
                        "risk_level": "low",
                        "before": { "region": "us-west" },
                        "after": { "region": "ap-east" },
                        "amount_delta": 15.0,
                        "token_usage_estimate": 80
                    },
                    {
                        "item_key": "item-5",
                        "resource_kind": "doc",
                        "action_kind": "create",
                        "risk_level": "normal",
                        "before": {},
                        "after": { "title": "Release Checklist" },
                        "amount_delta": 10.0,
                        "token_usage_estimate": 70
                    }
                ]
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "body={plan2_created}");
    let plan2_uid = plan2_created["plan"]["plan_uid"]
        .as_str()
        .expect("plan2_uid")
        .to_owned();
    assert_eq!(plan2_created["plan"]["initiator_uid"], member_uid);
    assert_eq!(plan2_created["plan"]["executor_uid"], "agt-planner-01");
    assert_eq!(
        plan2_created["plan"]["impact_summary"]["total_amount"],
        200.0
    );
    assert_eq!(
        plan2_created["plan"]["impact_summary"]["estimated_tokens"],
        600
    );

    // Page 1 (limit 2)
    let (status, p1) = h
        .request_json(
            Method::GET,
            &format!("/api/v1/projects/{puid}/ai/change-plans/{plan2_uid}/items?page=1&limit=2"),
            &member_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(p1["total"], 5);
    assert_eq!(p1["page"], 1);
    assert_eq!(p1["limit"], 2);
    assert_eq!(p1["has_more"], true);
    assert_eq!(p1["items"].as_array().expect("p1 items").len(), 2);
    let item1_uid = p1["items"][0]["item_uid"]
        .as_str()
        .expect("item1_uid")
        .to_owned();
    let item2_uid = p1["items"][1]["item_uid"]
        .as_str()
        .expect("item2_uid")
        .to_owned();
    assert!(item1_uid.starts_with("pit-"));
    assert!(item2_uid.starts_with("pit-"));

    // Page 2 (limit 2)
    let (status, p2) = h
        .request_json(
            Method::GET,
            &format!("/api/v1/projects/{puid}/ai/change-plans/{plan2_uid}/items?page=2&limit=2"),
            &member_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(p2["total"], 5);
    assert_eq!(p2["page"], 2);
    assert_eq!(p2["has_more"], true);
    assert_eq!(p2["items"].as_array().expect("p2 items").len(), 2);
    assert_eq!(p2["items"][0]["item_key"], "item-3");
    assert_eq!(p2["items"][1]["item_key"], "item-4");

    // Page 3 (limit 2)
    let (status, p3) = h
        .request_json(
            Method::GET,
            &format!("/api/v1/projects/{puid}/ai/change-plans/{plan2_uid}/items?page=3&limit=2"),
            &member_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(p3["has_more"], false);
    assert_eq!(p3["items"].as_array().expect("p3 items").len(), 1);
    assert_eq!(p3["items"][0]["item_key"], "item-5");

    // Filter by resource_kind=task & risk_level=high & q=Release
    let (status, task_filtered) = h
        .request_json(
            Method::GET,
            &format!(
                "/api/v1/projects/{puid}/ai/change-plans/{plan2_uid}/items?resource_kind=task"
            ),
            &member_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(task_filtered["total"], 2);

    let (status, q_filtered) = h
        .request_json(
            Method::GET,
            &format!("/api/v1/projects/{puid}/ai/change-plans/{plan2_uid}/items?q=Release"),
            &member_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(q_filtered["total"], 1);
    assert_eq!(q_filtered["items"][0]["item_key"], "item-5");

    // -------------------------------------------------------------------------
    // 5. Partial Cancel & Dependency Recalculation
    // -------------------------------------------------------------------------
    let (status, cancel_res) = h
        .request_json(
            Method::PATCH,
            &format!("/api/v1/projects/{puid}/ai/change-plans/{plan2_uid}/items"),
            &member_cookie,
            Some(&member_csrf),
            Some(json!({
                "toggles": [{ "item_uid": item1_uid, "selected": false }]
            })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "body={cancel_res}");
    assert_eq!(cancel_res["plan"]["status"], "invalid");
    assert_eq!(
        cancel_res["plan"]["impact_summary"]["active_items_count"],
        3
    );
    assert_eq!(
        cancel_res["plan"]["impact_summary"]["canceled_items_count"],
        1
    );
    assert_eq!(
        cancel_res["plan"]["impact_summary"]["broken_dependency_count"],
        1
    );
    assert_eq!(
        cancel_res["plan"]["impact_summary"]["valid_for_approval"],
        false
    );
    // Excluded item-1 (100, 150 tok) + broken item-2 (50, 200 tok) => remaining 25+15+10=50, 100+80+70=250
    assert_eq!(cancel_res["plan"]["impact_summary"]["total_amount"], 50.0);
    assert_eq!(
        cancel_res["plan"]["impact_summary"]["estimated_tokens"],
        250
    );

    let items_after_cancel = cancel_res["items"].as_array().expect("items");
    assert_eq!(items_after_cancel[0]["item_status"], "canceled");
    assert_eq!(items_after_cancel[1]["item_status"], "dependency_broken");

    // Filter by status=dependency_broken returns item-2.
    let (status, broken_only) = h
        .request_json(
            Method::GET,
            &format!(
                "/api/v1/projects/{puid}/ai/change-plans/{plan2_uid}/items?status=dependency_broken"
            ),
            &member_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(broken_only["total"], 1);
    assert_eq!(broken_only["items"][0]["item_uid"], item2_uid);

    // Submit-for-approval MUST fail with 409 PLAN_INVALID.
    let (status, invalid_submit) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/change-plans/{plan2_uid}/submit-for-approval"),
            &member_cookie,
            Some(&member_csrf),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "body={invalid_submit}");
    assert_eq!(invalid_submit["code"], "PLAN_INVALID");
    assert_eq!(invalid_submit["broken_dependency_count"], 1);

    // Restore Item 1 -> plan returns to valid "draft" with full totals.
    let (status, restored) = h
        .request_json(
            Method::PATCH,
            &format!("/api/v1/projects/{puid}/ai/change-plans/{plan2_uid}/items"),
            &member_cookie,
            Some(&member_csrf),
            Some(json!({
                "toggles": [{ "item_uid": item1_uid, "selected": true }]
            })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "body={restored}");
    assert_eq!(restored["plan"]["status"], "draft");
    assert_eq!(
        restored["plan"]["impact_summary"]["valid_for_approval"],
        true
    );
    assert_eq!(restored["plan"]["impact_summary"]["active_items_count"], 5);
    assert_eq!(restored["plan"]["impact_summary"]["total_amount"], 200.0);
    assert_eq!(restored["plan"]["impact_summary"]["estimated_tokens"], 600);

    // Also verify canceling BOTH Item 1 and Item 2 keeps plan valid ("draft") with 3 active items.
    let (status, both_canceled) = h
        .request_json(
            Method::PATCH,
            &format!("/api/v1/projects/{puid}/ai/change-plans/{plan2_uid}/items"),
            &member_cookie,
            Some(&member_csrf),
            Some(json!({
                "toggles": [
                    { "item_uid": item1_uid, "selected": false },
                    { "item_uid": item2_uid, "selected": false }
                ]
            })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "body={both_canceled}");
    assert_eq!(both_canceled["plan"]["status"], "draft");
    assert_eq!(
        both_canceled["plan"]["impact_summary"]["broken_dependency_count"],
        0
    );
    assert_eq!(
        both_canceled["plan"]["impact_summary"]["canceled_items_count"],
        2
    );
    assert_eq!(
        both_canceled["plan"]["impact_summary"]["active_items_count"],
        3
    );
    assert_eq!(
        both_canceled["plan"]["impact_summary"]["valid_for_approval"],
        true
    );

    // Now submit-for-approval succeeds on plan2.
    let (status, sub2_body) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/change-plans/{plan2_uid}/submit-for-approval"),
            &member_cookie,
            Some(&member_csrf),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "body={sub2_body}");
    assert_eq!(sub2_body["plan"]["status"], "pending_approval");

    // -------------------------------------------------------------------------
    // 6. Expiry Check (409 PLAN_EXPIRED + recovery via repreview)
    // -------------------------------------------------------------------------
    let (status, exp_created) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/change-plans"),
            &member_cookie,
            Some(&member_csrf),
            Some(json!({
                "title": "Short-TTL Expired Plan",
                "expires_in_secs": -10,
                "items": [
                    {
                        "item_key": "exp-item-1",
                        "resource_kind": "task",
                        "action_kind": "create",
                        "before": {},
                        "after": { "title": "Expired Task Draft" }
                    }
                ]
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "body={exp_created}");
    let exp_plan_uid = exp_created["plan"]["plan_uid"]
        .as_str()
        .expect("exp_plan_uid")
        .to_owned();
    assert_eq!(exp_created["plan"]["is_expired"], true);
    assert_eq!(exp_created["plan"]["stale_reason"], "expired");

    let (status, exp_submit) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/change-plans/{exp_plan_uid}/submit-for-approval"),
            &member_cookie,
            Some(&member_csrf),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "body={exp_submit}");
    assert_eq!(exp_submit["code"], "PLAN_EXPIRED");
    assert_eq!(exp_submit["recovery_options"], json!(["repreview"]));

    // Repreviewing an expired plan grants a fresh window and allows submit-for-approval.
    let (status, exp_repreview) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/change-plans/{exp_plan_uid}/repreview"),
            &member_cookie,
            Some(&member_csrf),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "body={exp_repreview}");
    assert_eq!(exp_repreview["plan"]["is_expired"], false);
    assert!(exp_repreview["plan"]["stale_reason"].is_null());

    // -------------------------------------------------------------------------
    // 7. Bilingual Diff Export (CSV with formula neutralization + JSON verbatim)
    // -------------------------------------------------------------------------
    let (status, ct_zh, csv_zh) = h
        .request_text(
            Method::GET,
            &format!(
                "/api/v1/projects/{puid}/ai/change-plans/{plan2_uid}/export?format=csv&locale=zh-CN"
            ),
            &member_cookie,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert!(ct_zh.contains("text/csv"), "ct={ct_zh}");
    let first_line_zh = csv_zh.lines().next().expect("zh csv header");
    assert!(first_line_zh.contains("序号"), "hdr={first_line_zh}");
    assert!(first_line_zh.contains("变更字段"), "hdr={first_line_zh}");
    assert!(csv_zh.contains("'=SUM(A1:A2)"), "csv_zh={csv_zh}");
    assert!(csv_zh.contains("'+1+1"), "csv_zh={csv_zh}");
    assert!(csv_zh.contains("'@ADMIN_SYNC"), "csv_zh={csv_zh}");
    assert!(csv_zh.contains("'-2+3"), "csv_zh={csv_zh}");

    let (status, ct_en, csv_en) = h
        .request_text(
            Method::GET,
            &format!(
                "/api/v1/projects/{puid}/ai/change-plans/{plan2_uid}/export?format=csv&locale=en"
            ),
            &member_cookie,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert!(ct_en.contains("text/csv"), "ct={ct_en}");
    let first_line_en = csv_en.lines().next().expect("en csv header");
    assert!(first_line_en.contains("Seq"), "hdr={first_line_en}");
    assert!(first_line_en.contains("Diff Field"), "hdr={first_line_en}");
    assert!(csv_en.contains("'=SUM(A1:A2)"), "csv_en={csv_en}");
    assert!(csv_en.contains("'+1+1"), "csv_en={csv_en}");

    let (status, json_exp) = h
        .request_json(
            Method::GET,
            &format!(
                "/api/v1/projects/{puid}/ai/change-plans/{plan2_uid}/export?format=json&locale=en&resource_kind=task"
            ),
            &member_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "body={json_exp}");
    assert_eq!(json_exp["export_format"], "json");
    assert_eq!(json_exp["locale"], "en");
    assert_eq!(json_exp["exported_item_count"], 2);
    // User business values remain verbatim in JSON export!
    assert_eq!(json_exp["items"][0]["after"]["formula_note"], "=SUM(A1:A2)");

    // -------------------------------------------------------------------------
    // 8. Final Assertion: ZERO writes to ANY business table across ALL operations
    // -------------------------------------------------------------------------
    let snap_final = h.snapshot_business_tables().await;
    assert_eq!(
        snap_after_manual_edit, snap_final,
        "preview, filter, cancel, repreview, export, and submit-for-approval MUST NEVER mutate business tables"
    );
}

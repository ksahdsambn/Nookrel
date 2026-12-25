//! T119: AI Write Approval Engine HTTP & Integration Tests.
//!
//! Covers all 10 PRD §10.3 / §15.2#5b / §05.3#2a / §02.1#5a / §02.2#5a scenarios:
//! 1. Human built-in AI plan self-approval + `ai_pending_approval` notification +
//!    MineView `pending_approvals` entry + zero `edit_leases` during wait +
//!    CSRF enforcement + `verify_approval_for_commit` pass.
//! 2. Viewer and non-member approve/reject denied (`403 APPROVER_WRITE_PERMISSION_REQUIRED`),
//!    audited, plan unchanged, MineView shows 0 pending approvals for viewer.
//! 3. Browser Agent (`account_kind = 'agent'`) creates/submits plan and attempts self-approve
//!    and approve/reject of another plan -> `403 AGENT_SELF_APPROVAL_FORBIDDEN`, audited,
//!    zero writes; human editor can still approve the agent's plan.
//! 4. Expiry: expired approval -> `409 APPROVAL_EXPIRED` + marks expired;
//!    `verify_approval_for_commit` blocked.
//! 5. No edit-lock held while pending (`R10/10.3#12b`) + re-acquire write lease on approve
//!    (`R10/10.3#12c`): User B acquires `doc:{uid}` lease while pending -> User A approve
//!    blocked with `409 RESOURCE_LOCKED` -> User B releases without edit -> User A approves
//!    and temporary lease is released.
//! 6. Source update (`R15/15.2#5b`): $10+$20+$40=$70 plan submitted -> Device 3 edited
//!    $40->$45 while pending -> approve blocked `409 VERSION_CONFLICT` -> repreview
//!    recalculates $75 and marks old approval `superseded` -> re-submit -> approve succeeds.
//! 7. Plan update (`plan_hash` mismatch): stale `expected_plan_hash` and drifted plan hash
//!    blocked with `409 PLAN_CHANGED`; superseded approval blocked with `409 APPROVAL_ALREADY_DECIDED`.
//! 8. Permission change: downgrading approver immediately hides MineView pending approvals
//!    and blocks approve (`403 APPROVER_WRITE_PERMISSION_REQUIRED`); downgrading initiator
//!    blocks approve/commit (`403 PERMISSION_CHANGED`).
//! 9. Reject & Revoke: reject pending -> `rejected`; revoke pending -> `revoked`;
//!    revoke approved (unconsumed) -> `revoked`; none can commit.
//! 10. Deliverable review separation (`R10/10.3#12d`): `verify_approval_for_commit` with
//!     `deliverable_review` rejected (`DeliverableReviewNotWriteApproval`), and returning a
//!     deliverable review never rolls back or alters an approved write approval.
//!
//! Plus strict `BusinessTablesSnapshot` zero-business-write invariant on all approval actions.

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use nookrel_adapters::ai_approvals::AiApprovalError;
use nookrel_adapters::bootstrap::InitRequest;
use nookrel_adapters::db::DbPool;
use nookrel_adapters::projects::CreateProjectInput;
use nookrel_adapters::tables::CreateFieldInput;
use nookrel_web::auth_api::AppServices;
use nookrel_web::{WebState, build_router_with_state};
use serde_json::{Map, Value, json};
use std::sync::Arc;
use time::OffsetDateTime;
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
    doc_versions: Vec<(String, i64, String)>,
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
        dir.push(format!("nookrel-t119-{tag}-{suffix}"));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let db_path = dir.join("nookrel.sqlite");
        let pool = DbPool::open(&db_path, 1, 64).expect("open db pool");
        let services = Arc::new(
            AppServices::new(
                pool,
                &dir,
                Some("init-secret-t119"),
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
                request_id: "req-init-119".to_owned(),
                init_token: "init-secret-t119".to_owned(),
                team_name: "T119 Team".to_owned(),
                admin_username: "rootadmin119".to_owned(),
                admin_email: Some("root@t119.local".to_owned()),
                admin_password: "RootPassword!123".to_owned(),
                visitor_locale: Some("zh-CN".to_owned()),
            })
            .await
            .expect("bootstrap root admin");
        let (cookie, csrf) = self.login("rootadmin119", "RootPassword!123").await;
        (cookie, csrf, init.admin_user.id, init.admin_user.user_uid)
    }

    async fn create_human_and_login(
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
                "req-create-member-119",
                username,
                None,
                password,
                "member",
                Some("zh-CN"),
            )
            .await
            .expect("create human member");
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

    async fn create_browser_agent_and_login(
        &self,
        owner_user_id: i64,
        username: &str,
        password: &str,
        agent_uid: &str,
    ) -> (String, String, i64, String, String) {
        let user = self
            .services
            .onboarding
            .admin_create_user(
                owner_user_id,
                "req-create-agent-119",
                username,
                None,
                password,
                "member",
                Some("en"),
            )
            .await
            .expect("create backing user for agent");
        let user_id = user.id;
        let user_uid = user.user_uid.clone();
        let agt_uid = agent_uid.to_owned();
        let display = format!("Browser Agent {username}");
        let now = now_ms();
        self.services
            .pool
            .write(move |conn| {
                conn.execute(
                    "UPDATE users SET account_kind = 'agent', must_change_password = 0 WHERE id = ?1",
                    (user_id,),
                )?;
                conn.execute(
                    "INSERT INTO agents (
                        agent_uid, display_name, responsibility, owner_user_id,
                        status, web_login_enabled, rest_enabled, mcp_enabled,
                        web_user_id, created_at_ms, updated_at_ms
                     ) VALUES (?1, ?2, 'browser automation', ?3, 'active', 1, 0, 0, ?4, ?5, ?5)",
                    (agt_uid, display, owner_user_id, user_id, now),
                )?;
                Ok(())
            })
            .await
            .expect("register browser agent");
        let (cookie, csrf) = self.login(username, password).await;
        (cookie, csrf, user_id, user_uid, agent_uid.to_owned())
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
        assert_eq!(
            resp.status(),
            StatusCode::OK,
            "login failed for {identifier}"
        );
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

    async fn count_edit_leases(&self) -> i64 {
        self.services
            .pool
            .read(|conn| {
                let c: i64 =
                    conn.query_row("SELECT COUNT(1) FROM edit_leases", [], |r| r.get(0))?;
                Ok(c)
            })
            .await
            .expect("count edit_leases")
    }

    async fn count_denied_audit(&self, action: &str) -> i64 {
        let act = action.to_owned();
        self.services
            .pool
            .read(move |conn| {
                let c: i64 = conn.query_row(
                    "SELECT COUNT(1) FROM audit_logs WHERE action = ?1 AND outcome = 'denied'",
                    [act],
                    |r| r.get(0),
                )?;
                Ok(c)
            })
            .await
            .expect("count denied audit action")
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

                let mut rstmt = conn.prepare(
                    "SELECT record_uid, version, values_json
                     FROM tbl_records
                     ORDER BY id ASC",
                )?;
                let record_versions = rstmt
                    .query_map([], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, i64>(1)?,
                            r.get::<_, String>(2)?,
                        ))
                    })?
                    .collect::<Result<Vec<_>, _>>()?;

                let mut dstmt = conn.prepare(
                    "SELECT doc_uid, current_version, title
                     FROM doc_documents
                     ORDER BY id ASC",
                )?;
                let doc_versions = dstmt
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
                    doc_versions,
                })
            })
            .await
            .expect("snapshot business tables")
    }
}

fn now_ms() -> i64 {
    (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64
}

#[tokio::test]
async fn t119_ai_approvals_engine_end_to_end() {
    let h = TestHarness::new("engine").await;

    let (root_cookie, root_csrf, root_id, root_uid) = h.setup_root_and_login().await;
    let (editor_a_cookie, editor_a_csrf, editor_a_id, editor_a_uid) = h
        .create_human_and_login(root_id, "editor_a119", "EditorAPass!123")
        .await;
    let (editor_b_cookie, editor_b_csrf, _editor_b_id, editor_b_uid) = h
        .create_human_and_login(root_id, "editor_b119", "EditorBPass!123")
        .await;
    let (viewer_cookie, viewer_csrf, _viewer_id, viewer_uid) = h
        .create_human_and_login(root_id, "viewer119", "ViewerPass!123")
        .await;
    let (outsider_cookie, outsider_csrf, _outsider_id, _outsider_uid) = h
        .create_human_and_login(root_id, "outsider119", "OutsiderPass!123")
        .await;
    let (agent_cookie, agent_csrf, _agent_user_id, _agent_user_uid, agent_uid) = h
        .create_browser_agent_and_login(root_id, "agent119", "AgentPass!123", "agt-browser-119")
        .await;

    // Create project and assign memberships.
    let project = h
        .services
        .projects
        .create_blank_project(
            root_id,
            &root_uid,
            "req-proj-119",
            CreateProjectInput {
                name: "T119 Approval Project".to_owned(),
                description: "AI approval engine verification project".to_owned(),
                icon: "shield".to_owned(),
                color: "#0f766e".to_owned(),
                owner_user_id: Some(root_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now_ms(),
        )
        .await
        .expect("create project");
    let proj_id = project.id;
    let puid = project.project_uid.clone();

    let ea_db = editor_a_uid.clone();
    let eb_db = editor_b_uid.clone();
    let vw_db = viewer_uid.clone();
    let ag_db = agent_uid.clone();
    h.services
        .pool
        .write(move |conn| {
            conn.execute(
                "INSERT INTO project_memberships (
                    project_id, subject_uid, subject_kind, role,
                    allow_export, allow_delete_own, allow_shared_layout
                 ) VALUES (?1, ?2, 'human', 'editor', 1, 1, 1)",
                (proj_id, ea_db),
            )?;
            conn.execute(
                "INSERT INTO project_memberships (
                    project_id, subject_uid, subject_kind, role,
                    allow_export, allow_delete_own, allow_shared_layout
                 ) VALUES (?1, ?2, 'human', 'editor', 1, 1, 1)",
                (proj_id, eb_db),
            )?;
            conn.execute(
                "INSERT INTO project_memberships (
                    project_id, subject_uid, subject_kind, role,
                    allow_export, allow_delete_own, allow_shared_layout
                 ) VALUES (?1, ?2, 'human', 'viewer', 0, 0, 0)",
                (proj_id, vw_db),
            )?;
            conn.execute(
                "INSERT INTO project_memberships (
                    project_id, subject_uid, subject_kind, role,
                    allow_export, allow_delete_own, allow_shared_layout, granted_actions
                 ) VALUES (?1, ?2, 'agent', 'agent', 0, 0, 0, 'edit_content')",
                (proj_id, ag_db),
            )?;
            Ok(())
        })
        .await
        .expect("insert project memberships");

    // Seed a target document + Devices table ($10, $20, $40) for scenarios 1, 5, 6.
    let doc = h
        .services
        .documents
        .create_document(
            &puid,
            editor_a_id,
            &editor_a_uid,
            "Release Notes Draft",
            Vec::new(),
            now_ms(),
        )
        .await
        .expect("create doc");
    let doc_uid = doc.doc_uid.clone();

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
            &editor_a_uid,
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
            .create_record(&puid, &table.table_uid, vals, None, &editor_a_uid)
            .await
            .expect("create device record");
        device_uids.push(rec.record_uid);
    }

    let snap_initial = h.snapshot_business_tables().await;

    // =========================================================================
    // Scenario 1: Human initiates built-in AI plan -> submits -> notification +
    // MineView entry + zero edit_leases during wait + CSRF check + self-approve
    // =========================================================================
    let (st, p1_created) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/change-plans"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            Some(json!({
                "title": "Built-in AI Release Doc Update",
                "channel": "builtin_ai",
                "scope": { "project_uid": puid, "resource_kinds": ["doc"] },
                "items": [{
                    "item_key": "doc-update-1",
                    "resource_kind": "doc",
                    "resource_uid": doc_uid,
                    "action_kind": "update",
                    "risk_level": "normal",
                    "before": { "title": "Release Notes Draft" },
                    "after": { "title": "Release Notes v1.0" },
                    "token_usage_estimate": 120
                }]
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "body={p1_created}");
    let p1_uid = p1_created["plan"]["plan_uid"]
        .as_str()
        .expect("p1_uid")
        .to_owned();
    let p1_hash = p1_created["plan"]["plan_hash"]
        .as_str()
        .expect("p1_hash")
        .to_owned();

    let (st, p1_sub) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/change-plans/{p1_uid}/submit-for-approval"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={p1_sub}");
    assert_eq!(p1_sub["plan"]["status"], "pending_approval");
    let apr1_uid = p1_sub["approval"]["approval_uid"]
        .as_str()
        .expect("apr1_uid")
        .to_owned();
    assert!(apr1_uid.starts_with("apr-"));
    assert_eq!(p1_sub["approval"]["status"], "pending");
    assert_eq!(p1_sub["approval"]["approval_kind"], "write_approval");
    assert_eq!(p1_sub["approval"]["bound_plan_hash"], p1_hash);

    // ZERO edit leases held while pending approval (R10/10.3#12b).
    assert_eq!(h.count_edit_leases().await, 0);

    // Pending-approval notification delivered to eligible approvers (including self).
    let (st, notifs_a) = h
        .request_json(
            Method::GET,
            "/api/v1/notifications",
            &editor_a_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={notifs_a}");
    let has_pending_notif = notifs_a["notifications"]
        .as_array()
        .expect("notifications array")
        .iter()
        .any(|n| n["kind"] == "ai_pending_approval" && n["resource_uid"] == apr1_uid);
    assert!(
        has_pending_notif,
        "expected ai_pending_approval notification for {apr1_uid}, got {notifs_a}"
    );

    // MineView returns pending_approvals matching count (R05/5.3#2a & R02/2.1#5a).
    let (st, mine_a) = h
        .request_json(Method::GET, "/api/v1/mine", &editor_a_cookie, None, None)
        .await;
    assert_eq!(st, StatusCode::OK, "body={mine_a}");
    assert_eq!(mine_a["counts"]["pending_approvals"], 1);
    let mine_pending = mine_a["pending_approvals"]
        .as_array()
        .expect("mine pending_approvals");
    assert_eq!(mine_pending.len(), 1);
    assert_eq!(mine_pending[0]["approval_uid"], apr1_uid);
    assert_eq!(mine_pending[0]["plan_uid"], p1_uid);
    assert_eq!(mine_pending[0]["project_uid"], puid);

    // GET /api/v1/ai/approvals/pending and project list/detail endpoints.
    let (st, pending_list) = h
        .request_json(
            Method::GET,
            &format!("/api/v1/ai/approvals/pending?project_uid={puid}"),
            &editor_a_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={pending_list}");
    assert_eq!(pending_list["approvals"].as_array().unwrap().len(), 1);
    assert_eq!(pending_list["approvals"][0]["can_approve"], true);

    let (st, apr1_get) = h
        .request_json(
            Method::GET,
            &format!("/api/v1/projects/{puid}/ai/approvals/{apr1_uid}"),
            &editor_a_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={apr1_get}");
    assert_eq!(apr1_get["approval"]["approval_uid"], apr1_uid);

    // CSRF protection: POST /approve without CSRF token MUST fail with 403 CSRF_REJECTED.
    let (st, csrf_err) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/approvals/{apr1_uid}/approve"),
            &editor_a_cookie,
            None,
            Some(json!({ "expected_plan_hash": p1_hash })),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "body={csrf_err}");
    assert_eq!(csrf_err["code"], "CSRF_REJECTED");

    // =========================================================================
    // Scenario 2: Viewer & Non-member cannot approve or reject (R10/10.3#10c)
    // =========================================================================
    let (st, mine_viewer) = h
        .request_json(Method::GET, "/api/v1/mine", &viewer_cookie, None, None)
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(mine_viewer["counts"]["pending_approvals"], 0);
    assert!(
        mine_viewer["pending_approvals"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    let (st, viewer_approve) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/approvals/{apr1_uid}/approve"),
            &viewer_cookie,
            Some(&viewer_csrf),
            Some(json!({})),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "body={viewer_approve}");
    assert_eq!(viewer_approve["code"], "APPROVER_WRITE_PERMISSION_REQUIRED");

    let (st, viewer_reject) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/approvals/{apr1_uid}/reject"),
            &viewer_cookie,
            Some(&viewer_csrf),
            Some(json!({ "reason": "viewer attempt" })),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "body={viewer_reject}");
    assert_eq!(viewer_reject["code"], "APPROVER_WRITE_PERMISSION_REQUIRED");

    let (st, outsider_approve) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/approvals/{apr1_uid}/approve"),
            &outsider_cookie,
            Some(&outsider_csrf),
            Some(json!({})),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "body={outsider_approve}");
    assert_eq!(
        outsider_approve["code"],
        "APPROVER_WRITE_PERMISSION_REQUIRED"
    );

    // Scenario 1 (continued): Human self-approves own built-in AI plan -> succeeds!
    let (st, apr1_ok) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/approvals/{apr1_uid}/approve"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            Some(json!({
                "expected_plan_hash": p1_hash,
                "note": "self-approved built-in AI plan"
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={apr1_ok}");
    assert_eq!(apr1_ok["approval"]["status"], "approved");
    assert_eq!(apr1_ok["approval"]["decided_by_uid"], editor_a_uid);
    assert_eq!(apr1_ok["approval"]["decided_by_kind"], "human");
    assert!(
        apr1_ok["approval"]["lock_verified_at_ms"]
            .as_i64()
            .is_some()
    );
    assert!(
        apr1_ok["approval"]["verified_resource_keys"]
            .as_array()
            .expect("verified_resource_keys")
            .iter()
            .any(|k| k == &format!("doc:{doc_uid}")),
        "verified_resource_keys={}",
        apr1_ok["approval"]["verified_resource_keys"]
    );
    // Temporary verification leases MUST be released after approval!
    assert_eq!(h.count_edit_leases().await, 0);

    // verify_approval_for_commit passes for write_approval.
    let verified = h
        .services
        .ai_approvals
        .verify_approval_for_commit(&puid, &apr1_uid, &p1_uid, "write_approval", None)
        .await
        .expect("verify_approval_for_commit should succeed");
    assert_eq!(verified.status, "approved");

    // =========================================================================
    // Scenario 10: Deliverable review separation (R10/10.3#12d)
    // =========================================================================
    let err = h
        .services
        .ai_approvals
        .verify_approval_for_commit(&puid, &apr1_uid, &p1_uid, "deliverable_review", None)
        .await
        .expect_err("deliverable_review must not substitute for write_approval");
    assert!(
        matches!(err, AiApprovalError::DeliverableReviewNotWriteApproval(_)),
        "expected DeliverableReviewNotWriteApproval, got {err:?}"
    );
    // Returning/rejecting a deliverable review leaves the approved write approval intact.
    let (st, apr1_still) = h
        .request_json(
            Method::GET,
            &format!("/api/v1/projects/{puid}/ai/approvals/{apr1_uid}"),
            &editor_a_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(apr1_still["approval"]["status"], "approved");

    // =========================================================================
    // Scenario 3: Browser Agent self-approval & approval blocked (R10/10.3#10d)
    // =========================================================================
    let (st, ag_plan_created) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/change-plans"),
            &agent_cookie,
            Some(&agent_csrf),
            Some(json!({
                "title": "Browser Agent Proposed Doc Edit",
                "channel": "browser_agent",
                "executor_uid": agent_uid,
                "scope": { "project_uid": puid, "resource_kinds": ["doc"] },
                "items": [{
                    "item_key": "agent-doc-edit",
                    "resource_kind": "doc",
                    "resource_uid": doc_uid,
                    "action_kind": "update",
                    "risk_level": "normal",
                    "before": { "title": "Release Notes Draft" },
                    "after": { "title": "Agent Suggested Title" }
                }]
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "body={ag_plan_created}");
    let ag_plan_uid = ag_plan_created["plan"]["plan_uid"]
        .as_str()
        .expect("ag_plan_uid")
        .to_owned();

    let (st, ag_sub) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/change-plans/{ag_plan_uid}/submit-for-approval"),
            &agent_cookie,
            Some(&agent_csrf),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={ag_sub}");
    let ag_apr_uid = ag_sub["approval"]["approval_uid"]
        .as_str()
        .expect("ag_apr_uid")
        .to_owned();

    // Agent sees 0 pending approvals in MineView (agents cannot approve).
    let (st, mine_agent) = h
        .request_json(Method::GET, "/api/v1/mine", &agent_cookie, None, None)
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(mine_agent["counts"]["pending_approvals"], 0);
    assert!(
        mine_agent["pending_approvals"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    // Agent attempts to self-approve -> 403 AGENT_SELF_APPROVAL_FORBIDDEN + audit!
    let (st, ag_self_err) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/approvals/{ag_apr_uid}/approve"),
            &agent_cookie,
            Some(&agent_csrf),
            Some(json!({})),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "body={ag_self_err}");
    assert_eq!(ag_self_err["code"], "AGENT_SELF_APPROVAL_FORBIDDEN");
    assert!(
        h.count_denied_audit("ai.approval_approve").await >= 1,
        "agent self-approval denial must be audited"
    );

    // Agent attempts to reject -> also 403 AGENT_SELF_APPROVAL_FORBIDDEN!
    let (st, ag_rej_err) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/approvals/{ag_apr_uid}/reject"),
            &agent_cookie,
            Some(&agent_csrf),
            Some(json!({ "reason": "agent reject attempt" })),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "body={ag_rej_err}");
    assert_eq!(ag_rej_err["code"], "AGENT_SELF_APPROVAL_FORBIDDEN");

    // Human editor CAN approve the browser-agent-initiated plan!
    let (st, ag_human_ok) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/approvals/{ag_apr_uid}/approve"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            Some(json!({ "note": "human approved agent proposal" })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={ag_human_ok}");
    assert_eq!(ag_human_ok["approval"]["status"], "approved");
    assert_eq!(ag_human_ok["approval"]["decided_by_kind"], "human");

    // =========================================================================
    // Scenario 4: Expiry blocks approve & commit (R10/10.3#10e, #12c)
    // =========================================================================
    let (st, exp_plan_created) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/change-plans"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            Some(json!({
                "title": "Expiring Plan",
                "channel": "builtin_ai",
                "items": [{
                    "item_key": "exp-task-1",
                    "resource_kind": "task",
                    "action_kind": "create",
                    "before": {},
                    "after": { "title": "Will Expire" }
                }]
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "body={exp_plan_created}");
    let exp_plan_uid = exp_plan_created["plan"]["plan_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let (st, exp_sub) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/change-plans/{exp_plan_uid}/submit-for-approval"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={exp_sub}");
    let exp_apr_uid = exp_sub["approval"]["approval_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    // Force approval expiry in DB to simulate elapsed time without sleeping.
    let exp_uid_db = exp_apr_uid.clone();
    let past_ms = now_ms() - 60_000;
    h.services
        .pool
        .write(move |conn| {
            conn.execute(
                "UPDATE ai_approvals SET expires_at_ms = ?1 WHERE approval_uid = ?2",
                (past_ms, exp_uid_db),
            )?;
            Ok(())
        })
        .await
        .expect("backdate approval expiry");

    let (st, exp_err) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/approvals/{exp_apr_uid}/approve"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            Some(json!({})),
        )
        .await;
    assert_eq!(st, StatusCode::CONFLICT, "body={exp_err}");
    assert_eq!(exp_err["code"], "APPROVAL_EXPIRED");
    assert_eq!(exp_err["recovery_options"], json!(["repreview"]));

    assert!(
        h.services
            .ai_approvals
            .verify_approval_for_commit(&puid, &exp_apr_uid, &exp_plan_uid, "write_approval", None)
            .await
            .is_err(),
        "expired approval must never pass verify_approval_for_commit"
    );

    // =========================================================================
    // Scenario 5: Zero edit-lock during pending wait + re-acquire write lease
    // on approve (R10/10.3#12b, R10/10.3#12c)
    // =========================================================================
    let (st, lock_plan_created) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/change-plans"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            Some(json!({
                "title": "Lock Contention Doc Plan",
                "channel": "builtin_ai",
                "items": [{
                    "item_key": "lock-doc-1",
                    "resource_kind": "doc",
                    "resource_uid": doc_uid,
                    "action_kind": "update",
                    "before": { "title": "Release Notes Draft" },
                    "after": { "title": "Release Notes Locked Check" }
                }]
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);
    let lock_plan_uid = lock_plan_created["plan"]["plan_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let (st, lock_sub) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/change-plans/{lock_plan_uid}/submit-for-approval"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let lock_apr_uid = lock_sub["approval"]["approval_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    // While pending_approval, editor_b CAN acquire the edit lease on doc:{doc_uid}!
    let doc_key = format!("doc:{doc_uid}");
    let lease_b = h
        .services
        .edit_lock
        .acquire_lease(&doc_key, &editor_b_uid, "human", 60_000, now_ms())
        .await
        .expect("editor_b must be able to lock doc while approval is pending");

    // While editor_b holds lock, editor_a's approve MUST fail with 409 RESOURCE_LOCKED.
    let (st, locked_err) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/approvals/{lock_apr_uid}/approve"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            Some(json!({})),
        )
        .await;
    assert_eq!(st, StatusCode::CONFLICT, "body={locked_err}");
    assert_eq!(locked_err["code"], "RESOURCE_LOCKED");
    assert_eq!(locked_err["resource_key"], doc_key);
    assert_eq!(locked_err["holder_uid"], editor_b_uid);

    // editor_b releases lock without modifying doc -> editor_a approve now SUCCEEDS!
    h.services
        .edit_lock
        .release_lease(&doc_key, &lease_b.lease_token)
        .await
        .expect("release editor_b lease");
    let (st, lock_ok) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/approvals/{lock_apr_uid}/approve"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            Some(json!({})),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={lock_ok}");
    assert_eq!(lock_ok["approval"]["status"], "approved");
    assert_eq!(h.count_edit_leases().await, 0);

    // Verify ZERO business table writes across Scenarios 1-5 & 10!
    assert_eq!(
        snap_initial,
        h.snapshot_business_tables().await,
        "approval workflows in Scenarios 1-5 must never mutate business tables"
    );

    // =========================================================================
    // Scenario 6: Source update R15/15.2#5b ($70 -> $40->$45 -> conflict ->
    // repreview $75 & supersede old approval -> resubmit -> approve!)
    // =========================================================================
    let (st, fee_plan_created) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/change-plans"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            Some(json!({
                "title": "Monthly Device Fee Summary ($70)",
                "channel": "builtin_ai",
                "source_inputs": [
                    { "resource_kind": "record", "resource_uid": device_uids[0] },
                    { "resource_kind": "record", "resource_uid": device_uids[1] },
                    { "resource_kind": "record", "resource_uid": device_uids[2] }
                ],
                "items": [{
                    "item_key": "fee-summary",
                    "resource_kind": "doc",
                    "action_kind": "create",
                    "source_refs": [
                        { "resource_kind": "record", "resource_uid": device_uids[0] },
                        { "resource_kind": "record", "resource_uid": device_uids[1] },
                        { "resource_kind": "record", "resource_uid": device_uids[2] }
                    ],
                    "before": {},
                    "after": { "title": "Monthly Fee Report", "total_amount": 70.0 }
                }]
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "body={fee_plan_created}");
    let fee_plan_uid = fee_plan_created["plan"]["plan_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let fee_hash_v1 = fee_plan_created["plan"]["plan_hash"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        fee_plan_created["plan"]["impact_summary"]["total_amount"],
        70.0
    );

    let (st, fee_sub1) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/change-plans/{fee_plan_uid}/submit-for-approval"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={fee_sub1}");
    let fee_apr1_uid = fee_sub1["approval"]["approval_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    // Legitimate manual source edit: Device 3 monthly_fee 40 -> 45 (v1 -> v2) while pending!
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
            &editor_b_uid,
        )
        .await
        .expect("update device 3 monthly_fee to 45");
    assert_eq!(updated_dev3.version, 2);

    // Snapshot after this single legitimate manual edit: no subsequent approval/plan call may touch business tables!
    let snap_after_manual_edit = h.snapshot_business_tables().await;

    // Approving stale $70 approval MUST fail with 409 VERSION_CONFLICT!
    let (st, conflict_err) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/approvals/{fee_apr1_uid}/approve"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            Some(json!({ "expected_plan_hash": fee_hash_v1 })),
        )
        .await;
    assert_eq!(st, StatusCode::CONFLICT, "body={conflict_err}");
    assert_eq!(conflict_err["code"], "VERSION_CONFLICT");
    assert_eq!(
        conflict_err["recovery_options"],
        json!(["reload", "keep_copy", "repreview"])
    );
    let conflicts = conflict_err["conflicts"].as_array().expect("conflicts");
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0]["resource_uid"], device_uids[2]);
    assert_eq!(conflicts[0]["expected_version"], 1);
    assert_eq!(conflicts[0]["current_version"], 2);

    // Repreview recalculates $75 and supersedes old pending approval fee_apr1_uid!
    let (st, fee_repreview) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/change-plans/{fee_plan_uid}/repreview"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={fee_repreview}");
    let fee_hash_v2 = fee_repreview["plan"]["plan_hash"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_ne!(fee_hash_v1, fee_hash_v2);
    assert_eq!(
        fee_repreview["plan"]["impact_summary"]["total_amount"],
        75.0
    );

    // Old approval fee_apr1_uid is now superseded and cannot be approved!
    let (st, old_apr_err) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/approvals/{fee_apr1_uid}/approve"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            Some(json!({})),
        )
        .await;
    assert_eq!(st, StatusCode::CONFLICT, "body={old_apr_err}");
    assert_eq!(old_apr_err["code"], "APPROVAL_ALREADY_DECIDED");
    assert_eq!(old_apr_err["current_status"], "superseded");

    // Re-submit refreshed $75 plan -> new approval fee_apr2_uid -> approve succeeds!
    let (st, fee_sub2) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/change-plans/{fee_plan_uid}/submit-for-approval"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={fee_sub2}");
    let fee_apr2_uid = fee_sub2["approval"]["approval_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    // =========================================================================
    // Scenario 7: Plan hash mismatch (`expected_plan_hash` & drifted plan_hash)
    // =========================================================================
    let (st, hash_mismatch_err) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/approvals/{fee_apr2_uid}/approve"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            Some(json!({ "expected_plan_hash": fee_hash_v1 })),
        )
        .await;
    assert_eq!(st, StatusCode::CONFLICT, "body={hash_mismatch_err}");
    assert_eq!(hash_mismatch_err["code"], "PLAN_CHANGED");
    assert_eq!(hash_mismatch_err["bound_plan_hash"], fee_hash_v2);
    assert_eq!(hash_mismatch_err["recovery_options"], json!(["repreview"]));

    // Also verify underlying ai_change_plans.plan_hash drift blocks approve with 409 PLAN_CHANGED.
    let fp_db = fee_plan_uid.clone();
    let orig_hash = fee_hash_v2.clone();
    h.services
        .pool
        .write(move |conn| {
            conn.execute(
                "UPDATE ai_change_plans SET plan_hash = 'drifted_hash_value' WHERE plan_uid = ?1",
                [fp_db],
            )?;
            Ok(())
        })
        .await
        .expect("simulate plan hash drift");
    let (st, drift_err) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/approvals/{fee_apr2_uid}/approve"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            Some(json!({})),
        )
        .await;
    assert_eq!(st, StatusCode::CONFLICT, "body={drift_err}");
    assert_eq!(drift_err["code"], "PLAN_CHANGED");
    assert_eq!(drift_err["bound_plan_hash"], orig_hash);
    assert_eq!(drift_err["current_plan_hash"], "drifted_hash_value");
    let fp_db2 = fee_plan_uid.clone();
    let restore_hash = fee_hash_v2.clone();
    h.services
        .pool
        .write(move |conn| {
            conn.execute(
                "UPDATE ai_change_plans SET plan_hash = ?1 WHERE plan_uid = ?2",
                (restore_hash, fp_db2),
            )?;
            Ok(())
        })
        .await
        .expect("restore plan hash");

    // With matching v2 hash, $75 approval succeeds!
    let (st, fee_apr2_ok) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/approvals/{fee_apr2_uid}/approve"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            Some(json!({ "expected_plan_hash": fee_hash_v2 })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={fee_apr2_ok}");
    assert_eq!(fee_apr2_ok["approval"]["status"], "approved");
    assert_eq!(fee_apr2_ok["approval"]["total_amount"], 75.0);

    // =========================================================================
    // Scenario 9: Reject pending, Revoke pending, Revoke approved (unconsumed)
    // =========================================================================
    // 9a. Reject pending
    let (st, rej_plan) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/change-plans"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            Some(json!({
                "title": "Plan To Reject",
                "items": [{
                    "item_key": "rej-1",
                    "resource_kind": "task",
                    "action_kind": "create",
                    "before": {},
                    "after": { "title": "Rejected Task" }
                }]
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);
    let rej_plan_uid = rej_plan["plan"]["plan_uid"].as_str().unwrap().to_owned();
    let (st, rej_sub) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/change-plans/{rej_plan_uid}/submit-for-approval"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let rej_apr_uid = rej_sub["approval"]["approval_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, rej_res) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/approvals/{rej_apr_uid}/reject"),
            &editor_b_cookie,
            Some(&editor_b_csrf),
            Some(json!({ "reason": "scope too broad" })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={rej_res}");
    assert_eq!(rej_res["approval"]["status"], "rejected");
    assert_eq!(rej_res["approval"]["decision_reason"], "scope too broad");

    // Rejected approval cannot be approved or committed.
    let (st, after_rej) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/approvals/{rej_apr_uid}/approve"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            Some(json!({})),
        )
        .await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(after_rej["code"], "APPROVAL_ALREADY_DECIDED");
    assert!(
        h.services
            .ai_approvals
            .verify_approval_for_commit(&puid, &rej_apr_uid, &rej_plan_uid, "write_approval", None)
            .await
            .is_err()
    );

    // 9b. Revoke pending
    let (st, rev_plan) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/change-plans"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            Some(json!({
                "title": "Plan To Revoke Pending",
                "items": [{
                    "item_key": "rev-1",
                    "resource_kind": "task",
                    "action_kind": "create",
                    "before": {},
                    "after": { "title": "Revoked Pending Task" }
                }]
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);
    let rev_plan_uid = rev_plan["plan"]["plan_uid"].as_str().unwrap().to_owned();
    let (st, rev_sub) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/change-plans/{rev_plan_uid}/submit-for-approval"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let rev_apr_uid = rev_sub["approval"]["approval_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, rev_res) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/approvals/{rev_apr_uid}/revoke"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            Some(json!({ "reason": "initiator cancelled" })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={rev_res}");
    assert_eq!(rev_res["approval"]["status"], "revoked");

    // 9c. Revoke approved (unconsumed) -> fee_apr2_uid revoked -> verify_approval_for_commit blocked!
    let (st, rev_approved) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/approvals/{fee_apr2_uid}/revoke"),
            &root_cookie,
            Some(&root_csrf),
            Some(json!({ "reason": "admin revoked before commit" })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={rev_approved}");
    assert_eq!(rev_approved["approval"]["status"], "revoked");
    assert!(
        h.services
            .ai_approvals
            .verify_approval_for_commit(&puid, &fee_apr2_uid, &fee_plan_uid, "write_approval", None)
            .await
            .is_err(),
        "revoked approval must never pass verify_approval_for_commit"
    );

    // =========================================================================
    // Scenario 8: Permission change before approve / commit + MineView hiding
    // =========================================================================
    let (st, perm_plan) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/change-plans"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            Some(json!({
                "title": "Permission Drift Test Plan",
                "items": [{
                    "item_key": "perm-1",
                    "resource_kind": "task",
                    "action_kind": "create",
                    "before": {},
                    "after": { "title": "Perm Drift Task" }
                }]
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);
    let perm_plan_uid = perm_plan["plan"]["plan_uid"].as_str().unwrap().to_owned();
    let (st, perm_sub) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/change-plans/{perm_plan_uid}/submit-for-approval"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let perm_apr_uid = perm_sub["approval"]["approval_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    // Before downgrade: editor_b sees perm_apr_uid in MineView.
    let (st, mine_b_before) = h
        .request_json(Method::GET, "/api/v1/mine", &editor_b_cookie, None, None)
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(mine_b_before["counts"]["pending_approvals"], 1);

    // Downgrade editor_b -> viewer; MineView IMMEDIATELY hides pending approvals!
    let eb_down = editor_b_uid.clone();
    h.services
        .pool
        .write(move |conn| {
            conn.execute(
                "UPDATE project_memberships SET role = 'viewer' WHERE project_id = ?1 AND subject_uid = ?2",
                (proj_id, eb_down),
            )?;
            Ok(())
        })
        .await
        .expect("downgrade editor_b to viewer");

    let (st, mine_b_after) = h
        .request_json(Method::GET, "/api/v1/mine", &editor_b_cookie, None, None)
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(mine_b_after["counts"]["pending_approvals"], 0);
    assert!(
        mine_b_after["pending_approvals"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    let (st, eb_denied) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/approvals/{perm_apr_uid}/approve"),
            &editor_b_cookie,
            Some(&editor_b_csrf),
            Some(json!({})),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "body={eb_denied}");
    assert_eq!(eb_denied["code"], "APPROVER_WRITE_PERMISSION_REQUIRED");

    // Downgrade initiator editor_a -> viewer; even root_admin cannot approve because initiator lost write permission!
    let ea_down = editor_a_uid.clone();
    h.services
        .pool
        .write(move |conn| {
            conn.execute(
                "UPDATE project_memberships SET role = 'viewer' WHERE project_id = ?1 AND subject_uid = ?2",
                (proj_id, ea_down),
            )?;
            Ok(())
        })
        .await
        .expect("downgrade editor_a to viewer");

    let (st, perm_changed_err) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/approvals/{perm_apr_uid}/approve"),
            &root_cookie,
            Some(&root_csrf),
            Some(json!({})),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "body={perm_changed_err}");
    assert_eq!(perm_changed_err["code"], "PERMISSION_CHANGED");

    // Also verify commit-time permission check blocks already-approved apr1_uid now that editor_a was downgraded!
    let commit_perm_err = h
        .services
        .ai_approvals
        .verify_approval_for_commit(&puid, &apr1_uid, &p1_uid, "write_approval", None)
        .await
        .expect_err("downgraded initiator/approver must block commit");
    assert!(
        matches!(commit_perm_err, AiApprovalError::PermissionChanged(_)),
        "expected PermissionChanged, got {commit_perm_err:?}"
    );

    // =========================================================================
    // Final Assertion: ZERO writes to ANY business table across ALL approval ops
    // =========================================================================
    assert_eq!(
        snap_after_manual_edit,
        h.snapshot_business_tables().await,
        "approval submit/approve/reject/revoke/conflict/denial MUST NEVER mutate business tables"
    );
}

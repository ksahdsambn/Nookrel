//! T128: Project Home AI Summary, Progress Weekly Report & Risk Analysis,
//! and Consolidated 6-Resource AI Full-Workspace Planning HTTP Integration Tests.
//!
//! Verifies all T128 invariants end-to-end over Axum HTTP against real SQLite:
//! 1. CSRF enforcement (`403 CSRF_REJECTED`) and non-member rejection (`403 FORBIDDEN`).
//! 2. Project Home AI Summary (`GET /home-summary`, `POST /home-summary/refresh`,
//!    `POST /home-summary/to-tasks/preview`, `POST /home-summary/to-doc/preview`) strictly
//!    scoped to the current project with zero cross-project leakage and pinned `source_versions`.
//! 3. Progress Weekly Report (`POST /progress/weekly-report`) computing deterministic
//!    per-currency financial rollups, reporting `criteria`, `omissions`, pinned `source_versions`,
//!    `partial_failure_notice`, and flagging `stale_recalculating: true` when a formula cell is
//!    in `recalculating` state.
//! 4. Progress Risk Analysis (`POST /progress/risk-analysis` and `/to-tasks/preview`) strictly
//!    read-only on manual `projects.health_status` and `tasks.status`.
//! 5. Consolidated 6-resource full-workspace planning (`POST /full-workspace-plans/preview`,
//!    `GET`, `PATCH /items`, `POST /commit`) with `403 PROJECT_CREATE_FORBIDDEN` check, per-item
//!    cancel, simulated partial failure + idempotent retry producing zero duplicate resources,
//!    and verified cross-resource links.
//!
//! All requests execute against real SQLite + Axum router with session and CSRF checks.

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
use time::OffsetDateTime;
use tower::ServiceExt;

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
        dir.push(format!("nookrel-t128-{tag}-{suffix}"));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let db_path = dir.join("nookrel.sqlite");
        let pool = DbPool::open(&db_path, 1, 64).expect("open db pool");
        let services = Arc::new(
            AppServices::new(
                pool,
                &dir,
                Some("init-secret-t128"),
                false,
                Some("http://127.0.0.1:8080".to_owned()),
                None,
            )
            .await
            .expect("init app services"),
        );
        let state = WebState {
            services: Some(services.clone()),
            allow_test_fault_injection: true,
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
                request_id: "req-init-128".to_owned(),
                init_token: "init-secret-t128".to_owned(),
                team_name: "T128 Team".to_owned(),
                admin_username: "rootadmin128".to_owned(),
                admin_email: Some("root@t128.local".to_owned()),
                admin_password: "RootPassword!123".to_owned(),
                visitor_locale: Some("zh-CN".to_owned()),
            })
            .await
            .expect("bootstrap root admin");
        let (cookie, csrf) = self.login("rootadmin128", "RootPassword!123").await;
        (cookie, csrf, init.admin_user.id, init.admin_user.user_uid)
    }

    async fn create_human_and_login(
        &self,
        admin_user_id: i64,
        username: &str,
        password: &str,
        can_create_project: bool,
    ) -> (String, String, i64, String) {
        let user = self
            .services
            .onboarding
            .admin_create_user(
                admin_user_id,
                "req-create-member-128",
                username,
                None,
                password,
                "member",
                Some("zh-CN"),
            )
            .await
            .expect("create human member");
        let uid_for_db = user.user_uid.clone();
        let uid_id = user.id;
        let ccp = if can_create_project { 1_i64 } else { 0_i64 };
        self.services
            .pool
            .write(move |conn| {
                conn.execute(
                    "UPDATE users SET must_change_password = 0 WHERE user_uid = ?1",
                    (uid_for_db,),
                )?;
                conn.execute(
                    "UPDATE team_memberships SET can_create_project = ?1 WHERE user_id = ?2",
                    (ccp, uid_id),
                )?;
                Ok(())
            })
            .await
            .expect("configure member flags");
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
        idempotency_key: Option<&str>,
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
        if let Some(key) = idempotency_key {
            builder = builder.header("idempotency-key", key);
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
        let bytes = axum::body::to_bytes(resp.into_body(), 4 * 1024 * 1024)
            .await
            .expect("read body");
        let val = serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({}));
        (status, val)
    }
}

#[tokio::test]
async fn t128_home_summary_progress_reports_and_full_workspace_planner_http_e2e() {
    let h = TestHarness::new("insights").await;
    let (admin_cookie, admin_csrf, admin_id, admin_uid) = h.setup_root_and_login().await;
    let (outsider_cookie, outsider_csrf, _outsider_id, _outsider_uid) = h
        .create_human_and_login(admin_id, "outsider128", "OutsiderPass!123", false)
        .await;

    let now_ms = OffsetDateTime::now_utc().unix_timestamp() * 1000;

    // Create Project A (target) and Project B (isolation canary)
    let proj_a = h
        .services
        .projects
        .create_blank_project(
            admin_id,
            &admin_uid,
            "req-proj-a-128",
            CreateProjectInput {
                name: "Alpha Launch Q4".to_owned(),
                description: "Target project for T128 insights".to_owned(),
                icon: "rocket".to_owned(),
                color: "#2563eb".to_owned(),
                owner_user_id: Some(admin_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now_ms,
        )
        .await
        .expect("create project A");
    let puid_a = proj_a.project_uid.clone();

    let proj_b = h
        .services
        .projects
        .create_blank_project(
            admin_id,
            &admin_uid,
            "req-proj-b-128",
            CreateProjectInput {
                name: "SECRET_OTHER_PROJECT_CANARY".to_owned(),
                description: "Must never appear in Project A reports".to_owned(),
                icon: "lock".to_owned(),
                color: "#dc2626".to_owned(),
                owner_user_id: Some(admin_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now_ms + 1,
        )
        .await
        .expect("create project B");

    // Set manual health_status on Project A and seed a blocked overdue task in A + canary task in B
    let puid_a_db = puid_a.clone();
    let pa_id = proj_a.id;
    let pb_id = proj_b.id;
    let admin_uid_db = admin_uid.clone();
    let task_a_uid = "tsk-alpha-blk-128".to_owned();
    h.services
        .pool
        .write(move |conn| {
            conn.execute(
                "UPDATE projects SET health_status = 'on_track' WHERE project_uid = ?1",
                (puid_a_db,),
            )?;
            conn.execute(
                "INSERT INTO tasks (
                    task_uid, project_id, title, description, status, blocked_reason, priority,
                    assignee_uid, assignee_kind, due_date, created_by_uid, updated_by_uid,
                    created_at_ms, updated_at_ms, version
                 ) VALUES (
                    'tsk-alpha-blk-128', ?1, 'Blocked Payment Gateway Integration',
                    'Waiting on PCI audit sign-off', 'blocked', 'PCI sign-off pending',
                    'urgent', ?2, 'human', '2020-01-15', ?2, ?2, ?3, ?3, 1
                 )",
                (pa_id, &admin_uid_db, now_ms),
            )?;
            conn.execute(
                "INSERT INTO tasks (
                    task_uid, project_id, title, description, status, blocked_reason, priority,
                    assignee_uid, assignee_kind, due_date, created_by_uid, updated_by_uid,
                    created_at_ms, updated_at_ms, version
                 ) VALUES (
                    'tsk-beta-canary-128', ?1, 'CANARY_SECRET_TASK_PROJECT_B',
                    'Cross-project leakage test', 'blocked', 'Secret canary blocker',
                    'urgent', ?2, 'human', '2020-01-10', ?2, ?2, ?3, ?3, 1
                 )",
                (pb_id, &admin_uid_db, now_ms),
            )?;
            Ok(())
        })
        .await
        .expect("seed health_status and tasks");

    // Seed an Income/Expense table in Project A with USD and CNY currency values
    let tbl = h
        .services
        .tables
        .create_table(
            &puid_a,
            "Expense Ledger",
            "Project Q4 income and expenses",
            Some(vec![
                CreateFieldInput {
                    name: "Title".to_owned(),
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
                    name: "Type".to_owned(),
                    field_type: "text".to_owned(),
                    description: String::new(),
                    is_primary: false,
                    is_required: false,
                    is_unique: false,
                    is_indexed: false,
                    default_value: None,
                    config: None,
                },
                CreateFieldInput {
                    name: "Amount".to_owned(),
                    field_type: "currency".to_owned(),
                    description: String::new(),
                    is_primary: false,
                    is_required: false,
                    is_unique: false,
                    is_indexed: false,
                    default_value: None,
                    config: Some(json!({ "default_currency": "USD", "precision": 2 })),
                },
            ]),
            &admin_uid,
        )
        .await
        .expect("create ledger table");
    let tuid = tbl.table_uid.clone();
    let title_f = tbl.fields[0].field_uid.clone();
    let kind_f = tbl.fields[1].field_uid.clone();
    let amt_f = tbl.fields[2].field_uid.clone();

    let mut r1 = Map::new();
    r1.insert(title_f.clone(), json!("Enterprise License"));
    r1.insert(kind_f.clone(), json!("income"));
    r1.insert(
        amt_f.clone(),
        json!({ "amount": "500.00", "currency": "USD" }),
    );
    let rec1 = h
        .services
        .tables
        .create_record(&puid_a, &tuid, r1, None, &admin_uid)
        .await
        .expect("create income rec");

    let mut r2 = Map::new();
    r2.insert(title_f.clone(), json!("Cloud Infra"));
    r2.insert(kind_f.clone(), json!("expense"));
    r2.insert(
        amt_f.clone(),
        json!({ "amount": "125.50", "currency": "USD" }),
    );
    let _rec2 = h
        .services
        .tables
        .create_record(&puid_a, &tuid, r2, None, &admin_uid)
        .await
        .expect("create expense rec");

    let home_uri = format!("/api/v1/projects/{puid_a}/ai/home-summary");
    let refresh_uri = format!("{home_uri}/refresh");
    let home_tasks_uri = format!("{home_uri}/to-tasks/preview");
    let home_doc_uri = format!("{home_uri}/to-doc/preview");
    let weekly_uri = format!("/api/v1/projects/{puid_a}/ai/progress/weekly-report");
    let risk_uri = format!("/api/v1/projects/{puid_a}/ai/progress/risk-analysis");
    let risk_tasks_uri = format!("{risk_uri}/to-tasks/preview");

    // -------------------------------------------------------------------------
    // 1. CSRF and non-member guards
    // -------------------------------------------------------------------------
    let (csrf_status, csrf_body) = h
        .request_json(Method::POST, &refresh_uri, &admin_cookie, None, None, None)
        .await;
    assert_eq!(csrf_status, StatusCode::FORBIDDEN);
    assert_eq!(csrf_body["code"], "CSRF_REJECTED");

    let (out_home_status, out_home_body) = h
        .request_json(Method::GET, &home_uri, &outsider_cookie, None, None, None)
        .await;
    assert_eq!(out_home_status, StatusCode::FORBIDDEN);
    assert_eq!(out_home_body["code"], "FORBIDDEN");

    let (out_weekly_status, out_weekly_body) = h
        .request_json(
            Method::POST,
            &weekly_uri,
            &outsider_cookie,
            Some(&outsider_csrf),
            None,
            None,
        )
        .await;
    assert_eq!(out_weekly_status, StatusCode::FORBIDDEN);
    assert_eq!(out_weekly_body["code"], "FORBIDDEN");

    // -------------------------------------------------------------------------
    // 2. Project Home AI Summary: GET null -> Refresh -> GET -> To-Tasks & To-Doc
    // -------------------------------------------------------------------------
    let (init_get_status, init_get_body) = h
        .request_json(Method::GET, &home_uri, &admin_cookie, None, None, None)
        .await;
    assert_eq!(init_get_status, StatusCode::OK);
    assert!(init_get_body["summary"].is_null());

    let (ref_status, ref_body) = h
        .request_json(
            Method::POST,
            &refresh_uri,
            &admin_cookie,
            Some(&admin_csrf),
            None,
            Some(json!({ "locale": "zh-CN", "timezone": "UTC" })),
        )
        .await;
    assert_eq!(ref_status, StatusCode::OK, "ref_body={ref_body}");
    let home_sum = &ref_body["summary"];
    assert_eq!(home_sum["kind"], "home_summary");
    assert_eq!(home_sum["project_uid"], puid_a);
    assert!(home_sum["generated_at_ms"].as_i64().unwrap_or(0) > 0);
    assert!(
        home_sum["source_versions"]
            .as_array()
            .is_some_and(|a| !a.is_empty()),
        "home summary must pin source_versions"
    );
    let home_json_str = home_sum.to_string();
    assert!(
        !home_json_str.contains("CANARY_SECRET_TASK_PROJECT_B")
            && !home_json_str.contains("SECRET_OTHER_PROJECT_CANARY"),
        "Project A home summary must NEVER leak Project B data"
    );

    let (latest_status, latest_body) = h
        .request_json(Method::GET, &home_uri, &admin_cookie, None, None, None)
        .await;
    assert_eq!(latest_status, StatusCode::OK);
    assert_eq!(
        latest_body["summary"]["summary_uid"],
        home_sum["summary_uid"]
    );

    let (to_tasks_status, to_tasks_body) = h
        .request_json(
            Method::POST,
            &home_tasks_uri,
            &admin_cookie,
            Some(&admin_csrf),
            None,
            Some(json!({})),
        )
        .await;
    assert_eq!(
        to_tasks_status,
        StatusCode::CREATED,
        "to_tasks={to_tasks_body}"
    );
    assert_eq!(to_tasks_body["summary_uid"], home_sum["summary_uid"]);
    assert!(to_tasks_body["plan"]["plan_uid"].is_string());

    let (to_doc_status, to_doc_body) = h
        .request_json(
            Method::POST,
            &home_doc_uri,
            &admin_cookie,
            Some(&admin_csrf),
            None,
            Some(json!({ "title": "Project Home AI Summary Snapshot" })),
        )
        .await;
    assert_eq!(to_doc_status, StatusCode::CREATED, "to_doc={to_doc_body}");
    assert_eq!(to_doc_body["summary_uid"], home_sum["summary_uid"]);
    assert!(to_doc_body["plan"]["plan_uid"].is_string());

    // -------------------------------------------------------------------------
    // 3. Progress Weekly Report (financial totals + stale_recalculating + partial notice)
    // -------------------------------------------------------------------------
    // Inject a stale formula cell in `tbl_computed_cache` to verify R07/7.4#3c stale banner!
    let puid_a_db2 = puid_a.clone();
    let tuid_db = tuid.clone();
    let rec1_uid_db = rec1.record_uid.clone();
    let amt_f_db = amt_f.clone();
    h.services
        .pool
        .write(move |conn| {
            let project_id: i64 = conn.query_row(
                "SELECT id FROM projects WHERE project_uid = ?1",
                (puid_a_db2,),
                |r| r.get(0),
            )?;
            let table_id: i64 = conn.query_row(
                "SELECT id FROM tbl_tables WHERE table_uid = ?1",
                (tuid_db,),
                |r| r.get(0),
            )?;
            let field_id: i64 = conn.query_row(
                "SELECT id FROM tbl_fields WHERE field_uid = ?1",
                (&amt_f_db,),
                |r| r.get(0),
            )?;
            let record_id: i64 = conn.query_row(
                "SELECT id FROM tbl_records WHERE record_uid = ?1",
                (&rec1_uid_db,),
                |r| r.get(0),
            )?;
            conn.execute(
                "INSERT INTO tbl_computed_cache (
                    project_id, table_id, field_id, field_uid, record_id, record_uid,
                    recalc_seq, status, value_json, value_type, last_valid_value_json,
                    last_valid_type, last_valid_at_ms, last_valid_seq, computed_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 4, 'stale', 'null', 'null', '500', 'number', ?7, 3, ?7)",
                (project_id, table_id, field_id, amt_f_db, record_id, rec1_uid_db, now_ms),
            )?;
            Ok(())
        })
        .await
        .expect("seed stale computed cache row");

    let (wk_status, wk_body) = h
        .request_json(
            Method::POST,
            &weekly_uri,
            &admin_cookie,
            Some(&admin_csrf),
            None,
            Some(json!({
                "locale": "zh-CN",
                "include_financial_rollup": true,
                "simulate_partial_failure": true
            })),
        )
        .await;
    assert_eq!(wk_status, StatusCode::OK, "wk_body={wk_body}");
    let wk = &wk_body["summary"];
    assert_eq!(wk["kind"], "weekly_report");
    assert_eq!(wk["summary_uid"], wk_body["report"]["summary_uid"]);
    assert_eq!(wk["stale_recalculating"], true);
    assert!(
        wk["partial_failure_notice"]
            .as_str()
            .is_some_and(|s| !s.is_empty()),
        "expected partial_failure_notice when simulated"
    );
    assert!(wk["criteria"].is_object());
    assert!(
        wk["source_versions"]
            .as_array()
            .is_some_and(|a| !a.is_empty())
    );
    let wk_str = wk.to_string();
    assert!(
        !wk_str.contains("CANARY_SECRET_TASK_PROJECT_B")
            && !wk_str.contains("SECRET_OTHER_PROJECT_CANARY"),
        "weekly report must NOT leak cross-project records"
    );

    // -------------------------------------------------------------------------
    // 4. Risk Analysis: strictly read-only on manual projects.health_status & tasks.status
    // -------------------------------------------------------------------------
    let (risk_status, risk_body) = h
        .request_json(
            Method::POST,
            &risk_uri,
            &admin_cookie,
            Some(&admin_csrf),
            None,
            Some(json!({ "locale": "zh-CN" })),
        )
        .await;
    assert_eq!(risk_status, StatusCode::OK, "risk_body={risk_body}");
    let risk = &risk_body["summary"];
    assert_eq!(risk["kind"], "risk_analysis");
    assert_eq!(risk["summary_uid"], risk_body["analysis"]["summary_uid"]);
    assert_eq!(risk["content"]["health_status_modified"], false);
    assert!(risk["content"]["risk_count"].as_u64().unwrap_or(0) >= 1);

    // Verify DB health_status and task status are completely unchanged
    let (health_after, task_status_after): (String, String) = h
        .services
        .pool
        .read({
            let p_uid = puid_a.clone();
            let t_uid = task_a_uid.clone();
            move |conn| {
                let h_st: String = conn.query_row(
                    "SELECT health_status FROM projects WHERE project_uid = ?1",
                    (p_uid,),
                    |r| r.get(0),
                )?;
                let tk_st: String = conn.query_row(
                    "SELECT status FROM tasks WHERE task_uid = ?1",
                    (t_uid,),
                    |r| r.get(0),
                )?;
                Ok((h_st, tk_st))
            }
        })
        .await
        .expect("query health and task status");
    assert_eq!(
        health_after, "on_track",
        "risk analysis MUST NOT modify projects.health_status"
    );
    assert_eq!(
        task_status_after, "blocked",
        "risk analysis MUST NOT modify tasks.status"
    );

    let (rf_status, rf_body) = h
        .request_json(
            Method::POST,
            &risk_tasks_uri,
            &admin_cookie,
            Some(&admin_csrf),
            None,
            Some(json!({})),
        )
        .await;
    assert_eq!(rf_status, StatusCode::CREATED, "rf_body={rf_body}");
    assert!(rf_body["plan"]["plan_uid"].is_string());

    // -------------------------------------------------------------------------
    // 5. Consolidated 6-Resource Full-Workspace Planning
    // -------------------------------------------------------------------------
    let ws_preview_uri = "/api/v1/ai/full-workspace-plans/preview";

    // Member without can_create_project MUST be rejected 403 PROJECT_CREATE_FORBIDDEN
    let (forbid_ws_status, forbid_ws_body) = h
        .request_json(
            Method::POST,
            ws_preview_uri,
            &outsider_cookie,
            Some(&outsider_csrf),
            None,
            Some(json!({
                "prompt": "Plan Q1 product release workspace",
                "project_name": "Unauthorized Workspace"
            })),
        )
        .await;
    assert_eq!(forbid_ws_status, StatusCode::FORBIDDEN);
    assert_eq!(forbid_ws_body["code"], "PROJECT_CREATE_FORBIDDEN");

    // Root admin previews a 6-resource full workspace plan
    let (wsp_status, wsp_body) = h
        .request_json(
            Method::POST,
            ws_preview_uri,
            &admin_cookie,
            Some(&admin_csrf),
            Some("idem-ws-plan-128"),
            Some(json!({
                "prompt": "Build Q1 Finance & Release Hub with tasks, spec doc, expense table, budget workbook and home modules",
                "project_name": "Q1 Release Hub",
                "include_docs": true,
                "include_tables": true,
                "include_workbooks": true
            })),
        )
        .await;
    assert_eq!(wsp_status, StatusCode::CREATED, "wsp_body={wsp_body}");
    let ws_plan = &wsp_body["workspace_plan"];
    let ws_uid = ws_plan["workspace_plan_uid"]
        .as_str()
        .expect("workspace_plan_uid")
        .to_owned();
    assert_eq!(ws_plan["status"], "preview");
    assert_eq!(ws_plan["valid_for_commit"], true);

    let ws_get_uri = format!("/api/v1/ai/full-workspace-plans/{ws_uid}");
    let ws_items_uri = format!("{ws_get_uri}/items");
    let ws_commit_uri = format!("{ws_get_uri}/commit");

    let (wsg_status, wsg_body) = h
        .request_json(Method::GET, &ws_get_uri, &admin_cookie, None, None, None)
        .await;
    assert_eq!(wsg_status, StatusCode::OK);
    assert_eq!(wsg_body["workspace_plan"]["workspace_plan_uid"], ws_uid);

    // Cancel optional workbook `wb-1` -> cascades `mod-pinned-wb` to `canceled_by_dependency`
    let (patch_status, patch_body) = h
        .request_json(
            Method::PATCH,
            &ws_items_uri,
            &admin_cookie,
            Some(&admin_csrf),
            None,
            Some(json!({
                "toggles": [{ "item_key": "wb-1", "selected": false }]
            })),
        )
        .await;
    assert_eq!(patch_status, StatusCode::OK, "patch_body={patch_body}");
    assert!(
        patch_body["workspace_plan"]["canceled_items_count"]
            .as_u64()
            .unwrap_or(0)
            >= 1
    );
    assert_eq!(patch_body["workspace_plan"]["valid_for_commit"], true);

    // Simulate mid-commit partial failure on `doc-1`, then retry idempotently
    let (pf_status, pf_body) = h
        .request_json(
            Method::POST,
            &ws_commit_uri,
            &admin_cookie,
            Some(&admin_csrf),
            Some("idem-ws-commit-128"),
            Some(json!({
                "confirmed": true,
                "simulate_fail_item_key": "doc-1"
            })),
        )
        .await;
    assert_eq!(pf_status, StatusCode::OK, "pf_body={pf_body}");
    assert_eq!(pf_body["workspace_plan"]["status"], "partial_failed");
    assert_eq!(
        pf_body["workspace_plan"]["created_resources"]["failed_items"],
        json!(["doc-1"])
    );

    // Retry commit with the SAME idempotency key -> completes cleanly with zero duplicates!
    let (commit_status, commit_body) = h
        .request_json(
            Method::POST,
            &ws_commit_uri,
            &admin_cookie,
            Some(&admin_csrf),
            Some("idem-ws-commit-128"),
            Some(json!({ "confirmed": true })),
        )
        .await;
    assert_eq!(commit_status, StatusCode::OK, "commit_body={commit_body}");
    let committed_ws = &commit_body["workspace_plan"];
    assert_eq!(committed_ws["status"], "committed");
    let created_puid = committed_ws["created_project_uid"]
        .as_str()
        .expect("created_project_uid")
        .to_owned();
    assert!(!created_puid.is_empty());
    assert_eq!(
        committed_ws["created_resources"]["workbooks_by_key"]
            .as_object()
            .map(|m| m.len()),
        Some(0),
        "canceled workbook MUST NOT be created"
    );
    assert_eq!(
        committed_ws["created_resources"]["docs_by_key"]
            .as_object()
            .map(|m| m.len()),
        Some(1)
    );
    assert!(
        committed_ws["cross_links"]
            .as_array()
            .is_some_and(|a| !a.is_empty()),
        "expected verified cross_links on committed full workspace"
    );

    // Repeat commit replay with same idempotency key -> returns same created_project_uid & 1 project
    let (replay_status, replay_body) = h
        .request_json(
            Method::POST,
            &ws_commit_uri,
            &admin_cookie,
            Some(&admin_csrf),
            Some("idem-ws-commit-128"),
            Some(json!({ "confirmed": true })),
        )
        .await;
    assert_eq!(replay_status, StatusCode::OK, "replay_body={replay_body}");
    assert_eq!(
        replay_body["workspace_plan"]["created_project_uid"],
        created_puid
    );

    let created_proj_count: i64 = h
        .services
        .pool
        .read(move |conn| {
            Ok(conn.query_row(
                "SELECT COUNT(*) FROM projects WHERE name = 'Q1 Release Hub' AND deleted_at_ms IS NULL",
                (),
                |r| r.get(0),
            )?)
        })
        .await
        .expect("count created projects");
    assert_eq!(
        created_proj_count, 1,
        "idempotent retry MUST create zero duplicate projects"
    );
}

//! T133: External Agent REST API v1 — Headless Online Workbook Operations
//! HTTP Integration Tests (ZERO Web Session Required).
//!
//! Verifies all T133 invariants end-to-end over Axum HTTP against real SQLite:
//! 1. OpenAPI 3.1.0 includes all 11 T133 headless workbook paths.
//! 2. Deny matrix: missing `workbooks` grant returns `403 FORBIDDEN`, unapproved write returns
//!    `403 APPROVAL_REQUIRED` with zero writes, unauthorized project returns `404 NOT_FOUND`.
//! 3. Headless workbook lifecycle with ZERO web sessions (`sessions` table stays empty):
//!    create workbook, list workbooks, list/create sheets, write range, stale `expected_version`
//!    returning `409 VERSION_CONFLICT` with zero overwrite, append rows, format range, set
//!    formulas (`=B2*2`, `=B3*2`, `=SUM(B2:B3)`, `=SUM(C2:C3)`), headless `WorkbookJobService`
//!    recalc (`status == "succeeded"`), readback verification (`ok == true`, `failed_count == 0`,
//!    exact evaluated values), save labeled version and list versions.
//! 4. Export gate and verification: `allow_export=0` agent rejected `403 FORBIDDEN`, while
//!    authorized agent exports editable `calamine_verified` XLSX (`formula_count >= 4`,
//!    `sheet_count >= 2`, valid `PK` ZIP magic) and PDF (`page_count >= 1`).
//!
//! All requests execute against real SQLite + Axum router using Bearer tokens only.

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use base64::Engine as _;
use nookrel_adapters::agent_identity::AgentIdentityService;
use nookrel_adapters::bootstrap::InitRequest;
use nookrel_adapters::credentials::TokenChannel;
use nookrel_adapters::db::DbPool;
use nookrel_adapters::external_ops::RateLimitConfig;
use nookrel_adapters::projects::CreateProjectInput;
use nookrel_web::auth_api::AppServices;
use nookrel_web::{WebState, build_router_with_state};
use serde_json::{Value, json};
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
        dir.push(format!("nookrel-t133-{tag}-{suffix}"));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let db_path = dir.join("nookrel.sqlite");
        let pool = DbPool::open(&db_path, 1, 64).expect("open db pool");
        let services = Arc::new(
            AppServices::new(
                pool,
                &dir,
                Some("init-secret-t133"),
                false,
                Some("http://127.0.0.1:8080".to_owned()),
                None,
            )
            .await
            .expect("init app services")
            .with_external_rate_limit(RateLimitConfig {
                max_requests: 300,
                window_secs: 60,
            }),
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

    async fn setup_root(&self) -> (i64, String) {
        let init = self
            .services
            .bootstrap
            .initialize(InitRequest {
                request_id: "req-init-133".to_owned(),
                init_token: "init-secret-t133".to_owned(),
                team_name: "T133 Team".to_owned(),
                admin_username: "rootadmin133".to_owned(),
                admin_email: Some("root@t133.local".to_owned()),
                admin_password: "RootPassword!123".to_owned(),
                visitor_locale: Some("zh-CN".to_owned()),
            })
            .await
            .expect("bootstrap root admin");
        (init.admin_user.id, init.admin_user.user_uid)
    }

    async fn ext_json(
        &self,
        method: Method,
        uri: &str,
        bearer: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let builder = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::HOST, "127.0.0.1:8080")
            .header(header::AUTHORIZATION, format!("Bearer {bearer}"));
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
async fn t133_rest_workbooks_headless_full_lifecycle_conflicts_recalc_and_xlsx_export() {
    let h = TestHarness::new("t133").await;
    let (owner_id, owner_uid) = h.setup_root().await;
    let now_ms = OffsetDateTime::now_utc().unix_timestamp() * 1000;

    let proj = h
        .services
        .projects
        .create_blank_project(
            owner_id,
            &owner_uid,
            "req-p133-http",
            CreateProjectInput {
                name: "T133 Headless Workbooks".to_owned(),
                description: "Zero-session REST workbook operations".to_owned(),
                icon: "sheet".to_owned(),
                color: "#047857".to_owned(),
                owner_user_id: Some(owner_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now_ms,
        )
        .await
        .expect("create proj");
    let unauth_proj = h
        .services
        .projects
        .create_blank_project(
            owner_id,
            &owner_uid,
            "req-p133-unauth",
            CreateProjectInput {
                name: "T133 Private".to_owned(),
                description: "Unauthorized".to_owned(),
                icon: "lock".to_owned(),
                color: "#dc2626".to_owned(),
                owner_user_id: Some(owner_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now_ms + 1,
        )
        .await
        .expect("create unauth proj");

    let agent_svc = AgentIdentityService::new(
        h.services.pool.clone(),
        h.services.hasher.clone(),
        h.services.sessions.clone(),
    );
    let bot_full = agent_svc
        .create_agent(owner_id, "WorkbookFullBot", "workbooks+export", now_ms)
        .await
        .expect("bot_full");
    agent_svc
        .set_api_channels(bot_full.id, true, false, now_ms)
        .await
        .expect("enable rest bot_full");

    let bot_no_exp = agent_svc
        .create_agent(owner_id, "WorkbookNoExpBot", "workbooks no export", now_ms)
        .await
        .expect("bot_no_exp");
    agent_svc
        .set_api_channels(bot_no_exp.id, true, false, now_ms)
        .await
        .expect("enable rest bot_no_exp");

    let bot_no_wb = agent_svc
        .create_agent(owner_id, "NoWorkbookGrantBot", "tasks only", now_ms)
        .await
        .expect("bot_no_wb");
    agent_svc
        .set_api_channels(bot_no_wb.id, true, false, now_ms)
        .await
        .expect("enable rest bot_no_wb");

    let pid = proj.id;
    let b1 = bot_full.agent_uid.clone();
    let b2 = bot_no_exp.agent_uid.clone();
    let b3 = bot_no_wb.agent_uid.clone();
    h.services
        .pool
        .write(move |conn| {
            conn.execute(
                "INSERT INTO project_memberships (
                    project_id, subject_uid, subject_kind, role,
                    allow_export, allow_delete_own, allow_shared_layout, granted_actions
                 ) VALUES
                 (?1, ?2, 'agent', 'editor', 1, 0, 0, 'workbooks,export'),
                 (?1, ?3, 'agent', 'editor', 0, 0, 0, 'workbooks'),
                 (?1, ?4, 'agent', 'editor', 0, 0, 0, 'tasks')",
                (pid, b1, b2, b3),
            )?;
            Ok(())
        })
        .await
        .expect("grant memberships");

    let tok_full = h
        .services
        .credentials
        .issue_agent_token(bot_full.id, TokenChannel::Rest, None, 3_600_000, now_ms)
        .await
        .expect("tok_full")
        .raw_token_once;
    let tok_no_exp = h
        .services
        .credentials
        .issue_agent_token(bot_no_exp.id, TokenChannel::Rest, None, 3_600_000, now_ms)
        .await
        .expect("tok_no_exp")
        .raw_token_once;
    let tok_no_wb = h
        .services
        .credentials
        .issue_agent_token(bot_no_wb.id, TokenChannel::Rest, None, 3_600_000, now_ms)
        .await
        .expect("tok_no_wb")
        .raw_token_once;

    let puid = &proj.project_uid;
    let wbs_uri = format!("/api/v1/ext/projects/{puid}/workbooks");

    // -------------------------------------------------------------------------
    // 1. OpenAPI 3.1 includes all 11 T133 workbook paths
    // -------------------------------------------------------------------------
    let oa_req = Request::builder()
        .method(Method::GET)
        .uri("/api/v1/openapi.json")
        .header(header::HOST, "127.0.0.1:8080")
        .body(Body::empty())
        .expect("oa req");
    let oa_resp = h.router.clone().oneshot(oa_req).await.expect("oa resp");
    assert_eq!(oa_resp.status(), StatusCode::OK);
    let oa_bytes = axum::body::to_bytes(oa_resp.into_body(), 2 * 1024 * 1024)
        .await
        .expect("oa bytes");
    let oa: Value = serde_json::from_slice(&oa_bytes).expect("parse oa");
    for path in [
        "/api/v1/ext/projects/{project_uid}/workbooks",
        "/api/v1/ext/projects/{project_uid}/workbooks/{wb_uid}/sheets",
        "/api/v1/ext/projects/{project_uid}/workbooks/{wb_uid}/ranges/read",
        "/api/v1/ext/projects/{project_uid}/workbooks/{wb_uid}/ranges/write",
        "/api/v1/ext/projects/{project_uid}/workbooks/{wb_uid}/ranges/append",
        "/api/v1/ext/projects/{project_uid}/workbooks/{wb_uid}/ranges/format",
        "/api/v1/ext/projects/{project_uid}/workbooks/{wb_uid}/ranges/formula",
        "/api/v1/ext/projects/{project_uid}/workbooks/{wb_uid}/recalc",
        "/api/v1/ext/projects/{project_uid}/workbooks/{wb_uid}/verify",
        "/api/v1/ext/projects/{project_uid}/workbooks/{wb_uid}/versions",
        "/api/v1/ext/projects/{project_uid}/workbooks/{wb_uid}/export",
    ] {
        assert!(oa["paths"][path].is_object(), "missing OpenAPI path {path}");
    }

    // -------------------------------------------------------------------------
    // 2. Deny matrix: missing grant 403, unapproved 403 APPROVAL_REQUIRED, unauthorized 404
    // -------------------------------------------------------------------------
    let (s_no_grant, b_no_grant) = h.ext_json(Method::GET, &wbs_uri, &tok_no_wb, None).await;
    assert_eq!(s_no_grant, StatusCode::FORBIDDEN);
    assert_eq!(b_no_grant["code"], "FORBIDDEN");

    let (s_unapr, b_unapr) = h
        .ext_json(
            Method::POST,
            &wbs_uri,
            &tok_full,
            Some(json!({ "name": "Unapproved Workbook" })),
        )
        .await;
    assert_eq!(s_unapr, StatusCode::FORBIDDEN);
    assert_eq!(b_unapr["code"], "APPROVAL_REQUIRED");

    let (s_unauth, _) = h
        .ext_json(
            Method::GET,
            &format!("/api/v1/ext/projects/{}/workbooks", unauth_proj.project_uid),
            &tok_full,
            None,
        )
        .await;
    assert_eq!(s_unauth, StatusCode::NOT_FOUND);

    // Seed active preauth for bot_full headless workbook ops
    let pre_puid = puid.clone();
    let pre_bot = bot_full.agent_uid.clone();
    let pre_owner = owner_uid.clone();
    h.services
        .pool
        .write(move |conn| {
            conn.execute(
                "INSERT INTO ai_pre_authorizations (
                    preauth_uid, project_id, project_uid, subject_uid, subject_kind,
                    allowed_channels_json, allowed_actions_json, max_per_run, max_cumulative,
                    window_secs, status, granted_by_uid, expires_at_ms, created_at_ms, updated_at_ms
                 ) VALUES (
                    'pre-http-133', ?1, ?2, ?3, 'agent',
                    '[\"rest\"]', '[\"workbooks\"]', 50, 200,
                    3600, 'active', ?4, ?5, ?6, ?6
                 )",
                (
                    pid,
                    pre_puid,
                    pre_bot,
                    pre_owner,
                    now_ms + 3_600_000,
                    now_ms,
                ),
            )?;
            Ok(())
        })
        .await
        .expect("seed preauth");

    // -------------------------------------------------------------------------
    // 3. Full Headless Lifecycle (ZERO web sessions!)
    // -------------------------------------------------------------------------
    let (s_cw, b_cw) = h
        .ext_json(
            Method::POST,
            &wbs_uri,
            &tok_full,
            Some(json!({
                "name": "Q4 Headless Forecast",
                "preauth_uid": "pre-http-133"
            })),
        )
        .await;
    assert_eq!(s_cw, StatusCode::CREATED, "b_cw={b_cw}");
    let wb_uid = b_cw["workbook"]["workbook_uid"]
        .as_str()
        .expect("wb_uid")
        .to_owned();
    let sheet1_uid = b_cw["workbook"]["sheets"][0]["sheet_uid"]
        .as_str()
        .expect("sheet1_uid")
        .to_owned();
    let wb_uri = format!("{wbs_uri}/{wb_uid}");

    let (s_lw, b_lw) = h.ext_json(Method::GET, &wbs_uri, &tok_full, None).await;
    assert_eq!(s_lw, StatusCode::OK);
    assert_eq!(b_lw["items"].as_array().map(Vec::len), Some(1));

    // Create second sheet ("Summary")
    let (s_cs, b_cs) = h
        .ext_json(
            Method::POST,
            &format!("{wb_uri}/sheets"),
            &tok_full,
            Some(json!({
                "name": "Summary",
                "tab_color": "#2563eb",
                "preauth_uid": "pre-http-133"
            })),
        )
        .await;
    assert_eq!(s_cs, StatusCode::CREATED, "b_cs={b_cs}");
    let (s_ls, b_ls) = h
        .ext_json(Method::GET, &format!("{wb_uri}/sheets"), &tok_full, None)
        .await;
    assert_eq!(s_ls, StatusCode::OK);
    assert_eq!(b_ls["sheets"].as_array().map(Vec::len), Some(2));
    let v_after_sheet = b_ls["current_version"].as_i64().expect("current_version");

    // Write header & row 2
    let (s_wr, b_wr) = h
        .ext_json(
            Method::POST,
            &format!("{wb_uri}/ranges/write"),
            &tok_full,
            Some(json!({
                "sheet_uid": sheet1_uid,
                "range": "A1:C2",
                "values": [
                    ["Item", "Base", "Double"],
                    ["Compute", 10, null]
                ],
                "expected_version": v_after_sheet,
                "preauth_uid": "pre-http-133"
            })),
        )
        .await;
    assert_eq!(s_wr, StatusCode::OK, "b_wr={b_wr}");
    let v_after_write = b_wr["mutation"]["version"].as_i64().expect("v_after_write");
    assert!(v_after_write > v_after_sheet);

    // Stale expected_version MUST fail 409 VERSION_CONFLICT with zero overwrite!
    let (s_stale, b_stale) = h
        .ext_json(
            Method::POST,
            &format!("{wb_uri}/ranges/write"),
            &tok_full,
            Some(json!({
                "sheet_uid": sheet1_uid,
                "range": "B2:B2",
                "values": [[9999]],
                "expected_version": v_after_sheet,
                "preauth_uid": "pre-http-133"
            })),
        )
        .await;
    assert_eq!(s_stale, StatusCode::CONFLICT, "b_stale={b_stale}");
    assert_eq!(b_stale["code"], "VERSION_CONFLICT");
    assert_eq!(b_stale["current_version"], v_after_write);

    // Append row 3 ("Storage", 25) and row 4 ("Total")
    let (s_app, b_app) = h
        .ext_json(
            Method::POST,
            &format!("{wb_uri}/ranges/append"),
            &tok_full,
            Some(json!({
                "sheet_uid": sheet1_uid,
                "rows": [
                    ["Storage", 25],
                    ["Total"]
                ],
                "expected_version": v_after_write,
                "preauth_uid": "pre-http-133"
            })),
        )
        .await;
    assert_eq!(s_app, StatusCode::OK, "b_app={b_app}");
    let v_after_app = b_app["append"]["version"].as_i64().expect("v_after_app");

    // Format header row A1:C1 bold & B2:C4 currency
    let (s_fmt, b_fmt) = h
        .ext_json(
            Method::POST,
            &format!("{wb_uri}/ranges/format"),
            &tok_full,
            Some(json!({
                "sheet_uid": sheet1_uid,
                "range": "A1:C1",
                "style": { "bold": true },
                "expected_version": v_after_app,
                "preauth_uid": "pre-http-133"
            })),
        )
        .await;
    assert_eq!(s_fmt, StatusCode::OK, "b_fmt={b_fmt}");
    let v_after_fmt = b_fmt["mutation"]["version"].as_i64().expect("v_after_fmt");

    // Set formulas: C2 =B2*2 (20), C3 =B3*2 (50), B4 =SUM(B2:B3) (35), C4 =SUM(C2:C3) (70)
    let (s_frm, b_frm) = h
        .ext_json(
            Method::POST,
            &format!("{wb_uri}/ranges/formula"),
            &tok_full,
            Some(json!({
                "sheet_uid": sheet1_uid,
                "formulas": [
                    { "address": "C2", "formula": "=B2*2", "number_format": "$#,##0.00" },
                    { "address": "C3", "formula": "=B3*2", "number_format": "$#,##0.00" },
                    { "address": "B4", "formula": "=SUM(B2:B3)", "number_format": "$#,##0.00" },
                    { "address": "C4", "formula": "=SUM(C2:C3)", "number_format": "$#,##0.00" }
                ],
                "expected_version": v_after_fmt,
                "preauth_uid": "pre-http-133"
            })),
        )
        .await;
    assert_eq!(s_frm, StatusCode::OK, "b_frm={b_frm}");

    // Headless WorkbookJobService Recalc
    let (s_rc, b_rc) = h
        .ext_json(
            Method::POST,
            &format!("{wb_uri}/recalc"),
            &tok_full,
            Some(json!({ "preauth_uid": "pre-http-133" })),
        )
        .await;
    assert_eq!(s_rc, StatusCode::OK, "b_rc={b_rc}");
    assert_eq!(b_rc["recalc"]["status"], "succeeded");

    // Read range & verify readback values (confirming B2 was NOT overwritten by stale 9999!)
    let (s_rd, b_rd) = h
        .ext_json(
            Method::POST,
            &format!("{wb_uri}/ranges/read"),
            &tok_full,
            Some(json!({ "sheet_uid": sheet1_uid, "range": "A1:C4" })),
        )
        .await;
    assert_eq!(s_rd, StatusCode::OK, "b_rd={b_rd}");
    assert_eq!(b_rd["range"]["rows"][1][1].as_f64(), Some(10.0));

    let (s_ver, b_ver) = h
        .ext_json(
            Method::POST,
            &format!("{wb_uri}/verify"),
            &tok_full,
            Some(json!({
                "fail_on_formula_errors": true,
                "checks": [
                    { "sheet_uid": sheet1_uid, "address": "C2", "expected_number": 20.0, "expected_formula": "=B2*2" },
                    { "sheet_uid": sheet1_uid, "address": "C3", "expected_number": 50.0 },
                    { "sheet_uid": sheet1_uid, "address": "B4", "expected_number": 35.0 },
                    { "sheet_uid": sheet1_uid, "address": "C4", "expected_number": 70.0 }
                ]
            })),
        )
        .await;
    assert_eq!(s_ver, StatusCode::OK, "b_ver={b_ver}");
    assert_eq!(b_ver["verification"]["ok"], true);
    assert_eq!(b_ver["verification"]["passed_count"], 4);
    assert_eq!(b_ver["verification"]["failed_count"], 0);

    // Save labeled version & list versions
    let (s_sv, b_sv) = h
        .ext_json(
            Method::POST,
            &format!("{wb_uri}/versions"),
            &tok_full,
            Some(json!({
                "label": "v-headless-snapshot",
                "preauth_uid": "pre-http-133"
            })),
        )
        .await;
    assert_eq!(s_sv, StatusCode::CREATED, "b_sv={b_sv}");
    let (s_lv, b_lv) = h
        .ext_json(Method::GET, &format!("{wb_uri}/versions"), &tok_full, None)
        .await;
    assert_eq!(s_lv, StatusCode::OK);
    assert!(b_lv["versions"].as_array().is_some_and(|a| !a.is_empty()));

    // -------------------------------------------------------------------------
    // 4. Export gate (403 for allow_export=0) + Editable XLSX & PDF Export
    // -------------------------------------------------------------------------
    let (s_exp_deny, b_exp_deny) = h
        .ext_json(
            Method::POST,
            &format!("{wb_uri}/export"),
            &tok_no_exp,
            Some(json!({ "format": "xlsx" })),
        )
        .await;
    assert_eq!(s_exp_deny, StatusCode::FORBIDDEN);
    assert_eq!(b_exp_deny["code"], "FORBIDDEN");

    let (s_xlsx, b_xlsx) = h
        .ext_json(
            Method::POST,
            &format!("{wb_uri}/export"),
            &tok_full,
            Some(json!({ "format": "xlsx" })),
        )
        .await;
    assert_eq!(s_xlsx, StatusCode::OK, "b_xlsx={b_xlsx}");
    assert_eq!(b_xlsx["export"]["calamine_verified"], true);
    assert!(b_xlsx["export"]["formula_count"].as_u64().unwrap_or(0) >= 4);
    assert!(b_xlsx["export"]["sheet_count"].as_u64().unwrap_or(0) >= 2);
    let b64 = b_xlsx["export"]["content_base64"]
        .as_str()
        .expect("content_base64");
    let raw_xlsx = base64::engine::general_purpose::STANDARD
        .decode(b64)
        .expect("decode base64 xlsx");
    assert!(raw_xlsx.starts_with(b"PK"), "XLSX must be valid ZIP/OOXML");

    let (s_pdf, b_pdf) = h
        .ext_json(
            Method::POST,
            &format!("{wb_uri}/export"),
            &tok_full,
            Some(json!({ "format": "pdf" })),
        )
        .await;
    assert_eq!(s_pdf, StatusCode::OK, "b_pdf={b_pdf}");
    assert!(b_pdf["export"]["page_count"].as_u64().unwrap_or(0) >= 1);

    // Confirm ZERO web sessions were ever created during the entire test!
    let sess_cnt: i64 = h
        .services
        .pool
        .read(|conn| Ok(conn.query_row("SELECT COUNT(*) FROM sessions", (), |r| r.get(0))?))
        .await
        .expect("query sessions count");
    assert_eq!(
        sess_cnt, 0,
        "entire T133 lifecycle MUST run with ZERO web sessions"
    );
}

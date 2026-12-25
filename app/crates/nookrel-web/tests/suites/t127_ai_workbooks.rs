//! T127: Built-in AI Workbook Operations (PRD §8.2) HTTP Integration Tests.
//!
//! Verifies all T127 invariants end-to-end over Axum HTTP against real SQLite:
//! 1. CSRF enforcement (`403 CSRF_REJECTED`) and non-member rejection (`403 FORBIDDEN`).
//! 2. Out-of-range `edit_selection` rejection (`400 INVALID_INPUT`).
//! 3. Zero-write preview (`201 CREATED`) across all §8.2 operations (`edit_selection`,
//!    `append_rows`, `set_formulas`, `set_styles`, `create_sheet`) binding `bound_version`
//!    and `target_ranges` while leaving workbook version and sheets untouched.
//! 4. Concurrent manual edit after preview marks the plan stale on `GET .../ops/{op_plan_uid}`
//!    and blocks `POST .../commit` with `409 VERSION_CONFLICT` (`bound_version`,
//!    `current_version`, `recovery_options: ["repreview"]`) and zero writes.
//! 5. `POST .../repreview` refreshes `bound_version` and clears `is_stale`; subsequent
//!    `POST .../commit` applies only the targeted operations, runs background recalc, verifies
//!    `untouched_verified == true` (preserving `E5` verbatim) and `readback_verified == true`
//!    (`B7` formula `=SUM(B2,B6)` evaluates to `200`, `B2` bold style applied).
//! 6. Headless `POST .../export` produces verified XLSX (`inspected_sheet_count == 2`,
//!    `inspected_formula_count >= 1`, `readback_verified == true`) and PDF exports.
//!
//! All requests execute against real SQLite + Axum router with session and CSRF checks.

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use nookrel_adapters::bootstrap::InitRequest;
use nookrel_adapters::db::DbPool;
use nookrel_adapters::projects::CreateProjectInput;
use nookrel_adapters::workbooks::{CellPatchInput, workbook_resource_key};
use nookrel_domain::workbook_calc::DateSystem;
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
        dir.push(format!("nookrel-t127-{tag}-{suffix}"));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let db_path = dir.join("nookrel.sqlite");
        let pool = DbPool::open(&db_path, 1, 64).expect("open db pool");
        let services = Arc::new(
            AppServices::new(
                pool,
                &dir,
                Some("init-secret-t127"),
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
                request_id: "req-init-127".to_owned(),
                init_token: "init-secret-t127".to_owned(),
                team_name: "T127 Team".to_owned(),
                admin_username: "rootadmin127".to_owned(),
                admin_email: Some("root@t127.local".to_owned()),
                admin_password: "RootPassword!123".to_owned(),
                visitor_locale: Some("zh-CN".to_owned()),
            })
            .await
            .expect("bootstrap root admin");
        let (cookie, csrf) = self.login("rootadmin127", "RootPassword!123").await;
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
                "req-create-member-127",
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
async fn t127_ai_workbooks_http_e2e_preview_conflict_repreview_commit_recalc_and_export() {
    let h = TestHarness::new("workbooks").await;
    let (admin_cookie, admin_csrf, admin_id, admin_uid) = h.setup_root_and_login().await;
    let (outsider_cookie, outsider_csrf, _outsider_id, _outsider_uid) = h
        .create_human_and_login(admin_id, "outsider127", "OutsiderPass!123")
        .await;

    let now_ms = OffsetDateTime::now_utc().unix_timestamp() * 1000;
    let proj = h
        .services
        .projects
        .create_blank_project(
            admin_id,
            &admin_uid,
            "req-proj-127",
            CreateProjectInput {
                name: "T127 AI Workbooks".to_owned(),
                description: "AI workbook ops HTTP integration test".to_owned(),
                icon: "sheet".to_owned(),
                color: "#047857".to_owned(),
                owner_user_id: Some(admin_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now_ms,
        )
        .await
        .expect("create project");
    let puid = proj.project_uid.clone();

    let wb = h
        .services
        .workbooks
        .create_workbook(
            puid.clone(),
            "Q4 Budget".to_owned(),
            DateSystem::Date1900,
            admin_uid.clone(),
            now_ms,
        )
        .await
        .expect("create workbook");
    let wb_uid = wb.workbook_uid.clone();
    let sheet_uid = wb.sheets[0].sheet_uid.clone();

    // Seed initial cells including E5 ("KEEP_UNTOUCHED") far outside the AI edit range.
    let res_key = workbook_resource_key(&wb_uid);
    let lease = h
        .services
        .edit_lock
        .acquire_lease(&res_key, &admin_uid, "human", 60_000, now_ms)
        .await
        .expect("acquire seed lease");
    let seeded = h
        .services
        .workbooks
        .patch_cells(
            &h.services.edit_lock,
            puid.clone(),
            wb_uid.clone(),
            admin_uid.clone(),
            Some(lease.lease_token.clone()),
            wb.current_version,
            vec![
                CellPatchInput {
                    sheet_uid: sheet_uid.clone(),
                    row: 0,
                    col: 0,
                    input: Some("Item".to_owned()),
                    number_format: None,
                    style: None,
                },
                CellPatchInput {
                    sheet_uid: sheet_uid.clone(),
                    row: 0,
                    col: 1,
                    input: Some("Cost".to_owned()),
                    number_format: None,
                    style: None,
                },
                CellPatchInput {
                    sheet_uid: sheet_uid.clone(),
                    row: 1,
                    col: 0,
                    input: Some("Server".to_owned()),
                    number_format: None,
                    style: None,
                },
                CellPatchInput {
                    sheet_uid: sheet_uid.clone(),
                    row: 1,
                    col: 1,
                    input: Some("100".to_owned()),
                    number_format: None,
                    style: None,
                },
                CellPatchInput {
                    sheet_uid: sheet_uid.clone(),
                    row: 4,
                    col: 4,
                    input: Some("KEEP_UNTOUCHED".to_owned()),
                    number_format: None,
                    style: Some(json!({ "italic": true })),
                },
            ],
            Some("seed".to_owned()),
            now_ms + 10,
        )
        .await
        .expect("seed workbook cells");
    h.services
        .edit_lock
        .release_lease(&res_key, &lease.lease_token)
        .await
        .expect("release seed lease");

    let preview_uri = format!("/api/v1/projects/{puid}/ai/workbooks/{wb_uid}/ops/preview");
    let export_uri = format!("/api/v1/projects/{puid}/ai/workbooks/{wb_uid}/export");

    // -------------------------------------------------------------------------
    // 1. CSRF and non-member guards
    // -------------------------------------------------------------------------
    let (csrf_status, csrf_body) = h
        .request_json(
            Method::POST,
            &preview_uri,
            &admin_cookie,
            None,
            None,
            Some(json!({ "ops": [] })),
        )
        .await;
    assert_eq!(csrf_status, StatusCode::FORBIDDEN);
    assert_eq!(csrf_body["code"], "CSRF_REJECTED");

    let (out_prev_status, out_prev_body) = h
        .request_json(
            Method::POST,
            &preview_uri,
            &outsider_cookie,
            Some(&outsider_csrf),
            None,
            Some(json!({
                "ops": [{
                    "op": "create_sheet",
                    "name": "Unauthorized"
                }]
            })),
        )
        .await;
    assert_eq!(out_prev_status, StatusCode::FORBIDDEN);
    assert_eq!(out_prev_body["code"], "FORBIDDEN");

    let (out_exp_status, out_exp_body) = h
        .request_json(
            Method::POST,
            &export_uri,
            &outsider_cookie,
            Some(&outsider_csrf),
            None,
            Some(json!({ "format": "xlsx" })),
        )
        .await;
    assert_eq!(out_exp_status, StatusCode::FORBIDDEN);
    assert_eq!(out_exp_body["code"], "FORBIDDEN");

    // -------------------------------------------------------------------------
    // 2. Out-of-range edit_selection MUST fail with 400 INVALID_INPUT
    // -------------------------------------------------------------------------
    let (bad_status, bad_body) = h
        .request_json(
            Method::POST,
            &preview_uri,
            &admin_cookie,
            Some(&admin_csrf),
            None,
            Some(json!({
                "title": "Bad Range",
                "ops": [{
                    "op": "edit_selection",
                    "sheet_uid": &sheet_uid,
                    "range_a1": "A2:B2",
                    "cells": [{
                        "cell_ref": "E5",
                        "input": "OVERWRITE"
                    }]
                }]
            })),
        )
        .await;
    assert_eq!(bad_status, StatusCode::BAD_REQUEST, "bad_body={bad_body}");
    assert_eq!(bad_body["code"], "INVALID_INPUT");

    // -------------------------------------------------------------------------
    // 3. Preview all 5 PRD §8.2 ops with ZERO workbook mutations
    // -------------------------------------------------------------------------
    let (prev_status, prev_body) = h
        .request_json(
            Method::POST,
            &preview_uri,
            &admin_cookie,
            Some(&admin_csrf),
            Some("idem-http-wb-127"),
            Some(json!({
                "title": "Q4 Budget AI Update",
                "ops": [
                    {
                        "op": "edit_selection",
                        "sheet_uid": &sheet_uid,
                        "range_a1": "A2:B2",
                        "cells": [{
                            "cell_ref": "B2",
                            "input": "150"
                        }]
                    },
                    {
                        "op": "append_rows",
                        "sheet_uid": &sheet_uid,
                        "rows": [[
                            { "col": 0, "input": "CDN" },
                            { "col": 1, "input": "50" }
                        ]]
                    },
                    {
                        "op": "set_formulas",
                        "sheet_uid": &sheet_uid,
                        "cells": [{
                            "cell_ref": "B7",
                            "formula": "=SUM(B2,B6)",
                            "number_format": "$#,##0.00"
                        }]
                    },
                    {
                        "op": "set_styles",
                        "sheet_uid": &sheet_uid,
                        "range_a1": "B2:B2",
                        "style": { "bold": true },
                        "number_format": "$#,##0.00"
                    },
                    {
                        "op": "create_sheet",
                        "name": "Summary",
                        "tab_color": "#2563eb"
                    }
                ]
            })),
        )
        .await;
    assert_eq!(prev_status, StatusCode::CREATED, "prev_body={prev_body}");
    let op_plan_uid = prev_body["op_plan"]["op_plan_uid"]
        .as_str()
        .expect("op_plan_uid")
        .to_owned();
    assert_eq!(prev_body["op_plan"]["bound_version"], seeded.version);
    assert_eq!(prev_body["op_plan"]["is_stale"], false);
    assert!(
        prev_body["op_plan"]["diffs"]
            .as_array()
            .is_some_and(|a| !a.is_empty())
    );

    let wb_after_prev = h
        .services
        .workbooks
        .get_workbook(puid.clone(), wb_uid.clone())
        .await
        .expect("get workbook after preview");
    assert_eq!(
        wb_after_prev.current_version, seeded.version,
        "preview MUST NOT mutate workbook version"
    );
    assert_eq!(wb_after_prev.sheets.len(), 1);

    let plan_uri = format!("/api/v1/projects/{puid}/ai/workbooks/{wb_uid}/ops/{op_plan_uid}");
    let repreview_uri = format!("{plan_uri}/repreview");
    let commit_uri = format!("{plan_uri}/commit");

    // -------------------------------------------------------------------------
    // 4. Manual concurrent edit -> plan becomes stale; commit MUST fail 409
    // -------------------------------------------------------------------------
    let lease2 = h
        .services
        .edit_lock
        .acquire_lease(&res_key, &admin_uid, "human", 60_000, now_ms + 50)
        .await
        .expect("acquire lease2");
    let bumped = h
        .services
        .workbooks
        .patch_cells(
            &h.services.edit_lock,
            puid.clone(),
            wb_uid.clone(),
            admin_uid.clone(),
            Some(lease2.lease_token.clone()),
            seeded.version,
            vec![CellPatchInput {
                sheet_uid: sheet_uid.clone(),
                row: 1,
                col: 0,
                input: Some("Server-Prod".to_owned()),
                number_format: None,
                style: None,
            }],
            Some("manual-concurrent-edit".to_owned()),
            now_ms + 60,
        )
        .await
        .expect("manual concurrent edit");
    h.services
        .edit_lock
        .release_lease(&res_key, &lease2.lease_token)
        .await
        .expect("release lease2");

    let (stale_get_status, stale_get_body) = h
        .request_json(Method::GET, &plan_uri, &admin_cookie, None, None, None)
        .await;
    assert_eq!(stale_get_status, StatusCode::OK);
    assert_eq!(stale_get_body["op_plan"]["is_stale"], true);
    assert_eq!(stale_get_body["op_plan"]["current_version"], bumped.version);

    let (conflict_status, conflict_body) = h
        .request_json(
            Method::POST,
            &commit_uri,
            &admin_cookie,
            Some(&admin_csrf),
            None,
            Some(json!({ "confirmed": true })),
        )
        .await;
    assert_eq!(
        conflict_status,
        StatusCode::CONFLICT,
        "conflict_body={conflict_body}"
    );
    assert_eq!(conflict_body["code"], "VERSION_CONFLICT");
    assert_eq!(conflict_body["error"]["code"], "VERSION_CONFLICT");
    assert_eq!(conflict_body["bound_version"], seeded.version);
    assert_eq!(conflict_body["current_version"], bumped.version);
    assert_eq!(conflict_body["error"]["bound_version"], seeded.version);
    assert_eq!(conflict_body["error"]["current_version"], bumped.version);
    assert_eq!(conflict_body["recovery_options"], json!(["repreview"]));

    // Ensure zero writes occurred during rejected stale commit
    let wb_after_conflict = h
        .services
        .workbooks
        .get_workbook(puid.clone(), wb_uid.clone())
        .await
        .expect("get workbook after conflict");
    assert_eq!(wb_after_conflict.current_version, bumped.version);
    assert_eq!(wb_after_conflict.sheets.len(), 1);

    // -------------------------------------------------------------------------
    // 5. Re-preview -> Commit with background recalc & readback verification
    // -------------------------------------------------------------------------
    let (reprev_status, reprev_body) = h
        .request_json(
            Method::POST,
            &repreview_uri,
            &admin_cookie,
            Some(&admin_csrf),
            None,
            None,
        )
        .await;
    assert_eq!(reprev_status, StatusCode::OK, "reprev_body={reprev_body}");
    assert_eq!(reprev_body["op_plan"]["is_stale"], false);
    assert_eq!(reprev_body["op_plan"]["bound_version"], bumped.version);

    let (commit_status, commit_body) = h
        .request_json(
            Method::POST,
            &commit_uri,
            &admin_cookie,
            Some(&admin_csrf),
            None,
            Some(json!({
                "confirmed": true,
                "run_recalc": true
            })),
        )
        .await;
    assert_eq!(commit_status, StatusCode::OK, "commit_body={commit_body}");
    assert_eq!(commit_body["untouched_verified"], true);
    assert_eq!(commit_body["readback_verified"], true);
    assert_eq!(commit_body["op_plan"]["status"], "committed");
    let readback_cells = commit_body["readback_cells"]
        .as_array()
        .expect("readback_cells array");
    let b7 = readback_cells
        .iter()
        .find(|c| c["cell_ref"] == "B7")
        .expect("B7 cell in readback");
    assert_eq!(b7["formula"], "=SUM(B2,B6)");
    assert!(
        b7["display_text"]
            .as_str()
            .is_some_and(|s| s.contains("200")),
        "expected B7 evaluated sum 200, got {}",
        b7["display_text"]
    );
    assert_eq!(b7["number_format"], "$#,##0.00");

    let b2 = readback_cells
        .iter()
        .find(|c| c["cell_ref"] == "B2")
        .expect("B2 cell in readback");
    assert_eq!(b2["style"], json!({ "bold": true }));

    // -------------------------------------------------------------------------
    // 6. Headless XLSX and PDF export with OOXML readback inspection
    // -------------------------------------------------------------------------
    let (xlsx_status, xlsx_body) = h
        .request_json(
            Method::POST,
            &export_uri,
            &admin_cookie,
            Some(&admin_csrf),
            None,
            Some(json!({
                "format": "xlsx",
                "verify_readback": true
            })),
        )
        .await;
    assert_eq!(xlsx_status, StatusCode::OK, "xlsx_body={xlsx_body}");
    assert_eq!(xlsx_body["format"], "xlsx");
    assert_eq!(xlsx_body["readback_verified"], true);
    assert_eq!(xlsx_body["inspected_sheet_count"], 2);
    assert!(xlsx_body["inspected_formula_count"].as_u64().unwrap_or(0) >= 1);
    assert!(xlsx_body["byte_len"].as_u64().unwrap_or(0) > 0);
    assert!(
        xlsx_body["base64_data"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
    );
    assert_eq!(
        xlsx_body["sha256_hex"].as_str().map(str::len),
        Some(64),
        "expected 64-char sha256_hex"
    );

    let (pdf_status, pdf_body) = h
        .request_json(
            Method::POST,
            &export_uri,
            &admin_cookie,
            Some(&admin_csrf),
            None,
            Some(json!({
                "format": "pdf",
                "verify_readback": true
            })),
        )
        .await;
    assert_eq!(pdf_status, StatusCode::OK, "pdf_body={pdf_body}");
    assert_eq!(pdf_body["format"], "pdf");
    assert_eq!(pdf_body["readback_verified"], true);
    assert!(pdf_body["byte_len"].as_u64().unwrap_or(0) > 0);
}

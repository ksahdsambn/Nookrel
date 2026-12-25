//! T160 Attempt 6 Regression Suite (`DEF-T174-01`):
//! Verifies that AI table-backed report plans NEVER double-count `total_amount` across:
//!   (a) initial `POST /ai/docs/generate/preview` (`impact_summary.total_amount == 700.0`),
//!   (b) source-record mutation (`200 -> 250`) + `POST /ai/change-plans/{plan_uid}/repreview`
//!       (`impact_summary.total_amount == 750.0`, `after.total_amount == 750.0`, and
//!       `after.report_binding` synced to `750.0` & `v2`),
//!   (c) executing the repreviewed plan directly & calling `POST /ai/docs/{doc_uid}/refresh-report/preview`
//!       after a second edit (`250 -> 300`, yielding exact `impact_summary.total_amount == 800.0`).

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use nookrel_adapters::db::DbPool;
use nookrel_web::auth_api::AppServices;
use nookrel_web::{WebState, build_router_with_state};
use serde_json::{Value, json};
use std::sync::Arc;
use time::OffsetDateTime;
use tower::ServiceExt;

async fn send_json(
    app: &axum::Router,
    method: Method,
    uri: &str,
    cookie: Option<&str>,
    csrf: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value, Vec<String>) {
    let mut b = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, "127.0.0.1:8080")
        .header(header::ORIGIN, "http://127.0.0.1:8080");
    if let Some(c) = cookie {
        b = b.header(header::COOKIE, c);
    }
    if let Some(t) = csrf {
        b = b.header("x-csrf-token", t);
    }
    let req = if let Some(val) = body {
        b.header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(val.to_string()))
            .unwrap()
    } else {
        b.body(Body::empty()).unwrap()
    };
    let resp = app.clone().oneshot(req).await.unwrap();
    let st = resp.status();
    let cookies: Vec<String> = resp
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok().map(str::to_owned))
        .collect();
    let bytes = axum::body::to_bytes(resp.into_body(), 2 * 1024 * 1024)
        .await
        .unwrap();
    let val: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (st, val, cookies)
}

#[tokio::test]
async fn t160_v6_ai_report_preview_repreview_and_refresh_zero_double_count() {
    let dir = std::env::temp_dir().join(format!(
        "nk-t160v6-report-repreview-{}",
        OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("t160v6.db");
    let pool = DbPool::open(&db_path, 2, 16).unwrap();
    let services = Arc::new(
        AppServices::new(pool.clone(), &dir, Some("init-t160v6"), false, None, None)
            .await
            .unwrap(),
    );
    let app = build_router_with_state(WebState {
        services: Some(services),
        ..WebState::default()
    });

    // 1. Bootstrap owner + project + ledger table (100 + 400 + 200 = 700.0)
    let (st, _, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-t160v6",
            "team_name": "T160v6 Team",
            "admin_username": "admin_v6",
            "admin_password": "AdminPassword123!"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st_login, login_v, cookies) = send_json(
        &app,
        Method::POST,
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({
            "identifier": "admin_v6",
            "password": "AdminPassword123!"
        })),
    )
    .await;
    assert_eq!(st_login, StatusCode::OK);
    let cookie = cookies
        .iter()
        .find_map(|c| c.split(';').next().map(str::to_owned))
        .unwrap();
    let csrf = login_v["csrf_token"].as_str().unwrap().to_owned();

    let (st_p, proj_v, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/projects",
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "name": "A14 Report Math" })),
    )
    .await;
    assert_eq!(st_p, StatusCode::CREATED);
    let puid = proj_v["project"]["project_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st_t, tbl_v, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/projects/{puid}/tables"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "name": "Q4 Ledger",
            "fields": [
                { "name": "item", "field_type": "text", "is_primary": true },
                { "name": "amount", "field_type": "currency", "config": { "default_currency": "USD", "scale": 2 } }
            ]
        })),
    )
    .await;
    assert_eq!(st_t, StatusCode::CREATED, "tbl={tbl_v}");
    let tuid = tbl_v["table"]["table_uid"].as_str().unwrap().to_owned();
    let fields = tbl_v["table"]["fields"].as_array().unwrap();
    let f_item = fields.iter().find(|f| f["name"] == "item").unwrap()["field_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let f_amt = fields.iter().find(|f| f["name"] == "amount").unwrap()["field_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let mut rec_uids = Vec::new();
    for (name, amt) in [
        ("Host", "100.00"),
        ("Compute", "400.00"),
        ("Backup", "200.00"),
    ] {
        let (st_r, rv, _) = send_json(
            &app,
            Method::POST,
            &format!("/api/v1/projects/{puid}/tables/{tuid}/records"),
            Some(&cookie),
            Some(&csrf),
            Some(json!({
                "values": {
                    &f_item: name,
                    &f_amt: { "amount": amt, "currency": "USD" }
                }
            })),
        )
        .await;
        assert_eq!(st_r, StatusCode::CREATED, "rec={rv}");
        rec_uids.push(rv["record"]["record_uid"].as_str().unwrap().to_owned());
    }

    // 2. Initial report preview MUST report exact 700.0 (NOT double-counted 1400.0!)
    let (st_gp, gp_v, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/projects/{puid}/ai/docs/generate/preview"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "title": "Q4 Expense Summary",
            "mode": "report_from_table",
            "table_uid": tuid,
            "amount_field_uid": f_amt,
            "criteria_text": "All Q4 entries"
        })),
    )
    .await;
    assert_eq!(st_gp, StatusCode::CREATED, "gp={gp_v}");
    assert_eq!(gp_v["report_preview"]["total_amount"], 700.0);
    assert_eq!(
        gp_v["plan"]["impact_summary"]["total_amount"], 700.0,
        "initial generate_report_preview double-counted total_amount: {gp_v}"
    );
    let plan_uid = gp_v["plan"]["plan_uid"].as_str().unwrap().to_owned();

    // 3. Edit Record 3 (200 -> 250, true total = 750.0) -> repreview MUST yield exact 750.0 (NOT 1450.0!)
    let (st_patch, _, _) = send_json(
        &app,
        Method::PATCH,
        &format!(
            "/api/v1/projects/{puid}/tables/{tuid}/records/{}",
            rec_uids[2]
        ),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "values": {
                &f_amt: { "amount": "250.00", "currency": "USD" }
            }
        })),
    )
    .await;
    assert_eq!(st_patch, StatusCode::OK);

    let (st_re, re_v, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/projects/{puid}/ai/change-plans/{plan_uid}/repreview"),
        Some(&cookie),
        Some(&csrf),
        None,
    )
    .await;
    assert_eq!(st_re, StatusCode::OK, "repreview={re_v}");
    assert_eq!(
        re_v["plan"]["impact_summary"]["total_amount"], 750.0,
        "repreview double-counted total_amount: {re_v}"
    );
    assert_eq!(re_v["plan"]["has_conflicts"], false);

    // Check synced after.total_amount AND after.report_binding (computed_totals=750.0 & rec3 bound_version=2)
    let (st_it, items_v, _) = send_json(
        &app,
        Method::GET,
        &format!("/api/v1/projects/{puid}/ai/change-plans/{plan_uid}/items"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st_it, StatusCode::OK);
    let item_after = &items_v["items"][0]["after"];
    assert_eq!(item_after["total_amount"], 750.0);
    assert_eq!(
        item_after["report_binding"]["computed_totals"]["total_amount"],
        750.0
    );
    let rec3_bs = item_after["report_binding"]["bound_sources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["resource_uid"] == rec_uids[2])
        .expect("rec3 in bound_sources");
    assert_eq!(rec3_bs["bound_version"], 2);

    // 4. Approve & execute the repreviewed plan directly -> data-check passes at 750.0!
    let (st_sub, sub_v, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/projects/{puid}/ai/change-plans/{plan_uid}/submit-for-approval"),
        Some(&cookie),
        Some(&csrf),
        None,
    )
    .await;
    assert_eq!(st_sub, StatusCode::OK, "submit={sub_v}");
    let apr_uid = sub_v["approval"]["approval_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st_apr, apr_v, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/projects/{puid}/ai/approvals/{apr_uid}/approve"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "note": "ok" })),
    )
    .await;
    assert_eq!(st_apr, StatusCode::OK, "approve={apr_v}");

    let (st_run, run_v, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/projects/{puid}/ai/runs"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "plan_uid": plan_uid, "approval_uid": apr_uid })),
    )
    .await;
    assert_eq!(st_run, StatusCode::CREATED, "run={run_v}");
    let doc_uid = run_v["run"]["steps"][0]["resource_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st_dc, dc_v, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/projects/{puid}/ai/docs/{doc_uid}/data-check"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(st_dc, StatusCode::OK, "dc={dc_v}");
    assert_eq!(dc_v["check"]["is_consistent"], true);
    assert_eq!(dc_v["check"]["actual_total"], 750.0);

    // 5. Mutate Record 3 again (250 -> 300, total = 800.0) -> refresh-report/preview MUST report 800.0 (zero double-count!)
    let (st_patch2, _, _) = send_json(
        &app,
        Method::PATCH,
        &format!(
            "/api/v1/projects/{puid}/tables/{tuid}/records/{}",
            rec_uids[2]
        ),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "values": {
                &f_amt: { "amount": "300.00", "currency": "USD" }
            }
        })),
    )
    .await;
    assert_eq!(st_patch2, StatusCode::OK);

    let (st_rf, rf_v, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/projects/{puid}/ai/docs/{doc_uid}/refresh-report/preview"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(st_rf, StatusCode::CREATED, "refresh={rf_v}");
    assert_eq!(rf_v["report_preview"]["total_amount"], 800.0);
    assert_eq!(
        rf_v["plan"]["impact_summary"]["total_amount"], 800.0,
        "refresh_report_preview double-counted total_amount: {rf_v}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

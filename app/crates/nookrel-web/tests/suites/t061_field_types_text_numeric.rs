//! T061 integration tests: text (leading zeros & long IDs), url, email, phone,
//! integer, decimal, currency (exact fixed-point & grouped sums, no cross-currency sum without FX),
//! and percent.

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
    let tmp = TempDirGuard::new("t061");
    let db_path = tmp.0.join("nookrel.sqlite");
    let pool = DbPool::open(&db_path, 1, 32).unwrap();
    let services = Arc::new(
        AppServices::new(pool, &tmp.0, Some("init-tok-t061"), false, None, None)
            .await
            .unwrap(),
    );
    let state = WebState {
        services: Some(services.clone()),
        ..WebState::default()
    };
    (build_router_with_state(state), services, tmp)
}

async fn send_json(
    app: &axum::Router,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
    csrf: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Option<String>, Value) {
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
    let val = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, set_cookie, val)
}

#[tokio::test]
async fn t061_text_contact_numeric_currency_precision_rounding_and_cross_currency_guard() {
    let (app, _services, _tmp) = make_app().await;

    let (st, _, _) = send_json(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t061",
            "team_name": "Nookrel T061 Team",
            "admin_username": "owner",
            "admin_password": "Password123!@#"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, c_opt, login) = send_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "owner", "password": "Password123!@#" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let cookie = c_opt.unwrap();
    let csrf = login["csrf_token"].as_str().unwrap().to_owned();

    let (st, _, proj) = send_json(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "name": "财务字段测试项目" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let puid = proj["project"]["project_uid"].as_str().unwrap().to_owned();

    // Create table with all 8 T061 field types
    let (st, _, tbl) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "name": "发票与合同台账",
            "fields": [
                { "name": "长编号", "field_type": "text", "is_primary": true, "config": { "multiline": false } },
                { "name": "官网", "field_type": "url" },
                { "name": "联系邮箱", "field_type": "email" },
                { "name": "联系电话", "field_type": "phone" },
                { "name": "数量", "field_type": "integer", "config": { "min": -100, "max": 1000 } },
                { "name": "单价", "field_type": "decimal", "config": { "scale": 2, "rounding": "half_up" } },
                { "name": "金额", "field_type": "currency", "config": { "scale": 2, "default_currency": "CNY", "rounding": "half_even" } },
                { "name": "税率", "field_type": "percent", "config": { "scale": 2 } }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let tuid = tbl["table"]["table_uid"].as_str().unwrap().to_owned();
    let fields = tbl["table"]["fields"].as_array().unwrap();
    let f_code = fields[0]["field_uid"].as_str().unwrap().to_owned();
    let f_url = fields[1]["field_uid"].as_str().unwrap().to_owned();
    let f_email = fields[2]["field_uid"].as_str().unwrap().to_owned();
    let f_phone = fields[3]["field_uid"].as_str().unwrap().to_owned();
    let f_int = fields[4]["field_uid"].as_str().unwrap().to_owned();
    let f_dec = fields[5]["field_uid"].as_str().unwrap().to_owned();
    let f_ccy = fields[6]["field_uid"].as_str().unwrap().to_owned();
    let f_pct = fields[7]["field_uid"].as_str().unwrap().to_owned();

    // 1. Reject invalid formats & bounds
    let bad_cases = vec![
        json!({ f_code.clone(): "line1\nline2" }), // single-line newline rejected
        json!({ f_url.clone(): "javascript:alert(1)" }), // unsafe URL rejected
        json!({ f_email.clone(): "invalid-email" }), // invalid email rejected
        json!({ f_int.clone(): 1.5 }),             // float in integer rejected
        json!({ f_int.clone(): 9999 }),            // exceeds max=1000 rejected
    ];
    for values in bad_cases {
        let (st, _, _) = send_json(
            &app,
            "POST",
            &format!("/api/v1/projects/{puid}/tables/{tuid}/records"),
            Some(&cookie),
            Some(&csrf),
            Some(json!({ "values": values })),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "expected 400 for {values}");
    }

    // 2. Insert valid records with leading zeros, 22-digit long ID, negatives, rounding, CNY + USD
    let (st, _, r1) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "values": {
                f_code.clone(): "0001234567890123456789",
                f_url.clone(): "https://example.com/inv/001",
                f_email.clone(): "Finance@Example.COM",
                f_phone.clone(): "010-0088-6600",
                f_int.clone(): -42,
                f_dec.clone(): "1.235",
                f_ccy.clone(): { "amount": "0.10", "currency": "CNY" },
                f_pct.clone(): "12.5"
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(r1["record"]["values"][&f_code], "0001234567890123456789");
    assert_eq!(r1["record"]["values"][&f_phone], "010-0088-6600");
    assert_eq!(r1["record"]["values"][&f_int], -42);
    assert_eq!(r1["record"]["values"][&f_dec], "1.24"); // half_up
    assert_eq!(r1["record"]["values"][&f_ccy]["amount"], "0.10");
    assert_eq!(r1["record"]["values"][&f_pct], "12.50");

    // Second CNY record (0.20 -> exact 0.10 + 0.20 = 0.30, zero float drift!)
    let (st, _, _) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "values": {
                f_code.clone(): "0002",
                f_ccy.clone(): { "amount": "0.20", "currency": "CNY" }
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    // Single currency aggregate returns exact grand_total CNY 0.30
    let (st, _, agg1) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_ccy}/aggregate?require_single_total=true"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(agg1["aggregate"]["sums_by_currency"]["CNY"], "0.30");
    assert_eq!(agg1["aggregate"]["grand_total"]["amount"], "0.30");
    assert_eq!(agg1["aggregate"]["mixed_currencies"], false);

    // Add USD record (30.00) -> mixed currencies!
    let (st, _, _) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "values": {
                f_code.clone(): "0003",
                f_ccy.clone(): { "amount": "30.00", "currency": "USD" }
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    // Grouped sum succeeds with CNY 0.30 & USD 30.00 and NO grand_total
    let (st, _, agg2) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_ccy}/aggregate"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(agg2["aggregate"]["sums_by_currency"]["CNY"], "0.30");
    assert_eq!(agg2["aggregate"]["sums_by_currency"]["USD"], "30.00");
    assert!(agg2["aggregate"]["grand_total"].is_null());
    assert_eq!(agg2["aggregate"]["mixed_currencies"], true);
    assert_eq!(
        agg2["aggregate"]["error_code"],
        "table.currency.mixed_currency_sum_forbidden"
    );

    // Explicitly demanding single total without FX rate MUST fail with 400!
    let (st, _, _) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_ccy}/aggregate?require_single_total=true"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
}

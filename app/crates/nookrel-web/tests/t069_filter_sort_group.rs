//! T069 integration tests: `POST /api/v1/projects/{project_uid}/tables/{table_uid}/records/query`
//!
//! Seeds a 20-record golden benchmark dataset and verifies exact row-by-row parity for:
//! - Nested filter groups `(A AND (B OR C))`
//! - `in` & `not_in`
//! - `is_empty` & `is_not_empty`
//! - `relative_date` (`today`, `yesterday`, `tomorrow`, `past_7_days`, `next_7_days`, `this_week`, `this_month`)
//!   with deterministic `reference_date: "2026-12-14"`
//! - `$me` and `is_current_user` (exact distinct sets for Owner vs Editor)
//! - Multi-level sort (`status ASC, score DESC`) with deterministic tie-breaker (`record_id ASC`)
//!   paginated with `limit: 5` across all pages (zero duplicates, zero omissions)
//! - 2-level nested grouping (`region` -> `status`) with exact count parity, score total parity,
//!   and strict multi-currency (`USD` vs `CNY`) segregation
//! - Sensitive column anti-leakage across filter, search, sort, group, totals, visible_fields,
//!   and raw response JSON (plus 404 zero-existence leak for non-members)

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use nookrel_adapters::db::DbPool;
use nookrel_web::auth_api::AppServices;
use nookrel_web::{WebState, build_router_with_state};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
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
    let tmp = TempDirGuard::new("t069");
    let db_path = tmp.0.join("nookrel.sqlite");
    let pool = DbPool::open(&db_path, 1, 32).unwrap();
    let services = Arc::new(
        AppServices::new(pool, &tmp.0, Some("init-tok-t069"), false, None, None)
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

async fn login_user(app: &axum::Router, username: &str) -> (String, String, String) {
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
    (
        ck.unwrap(),
        body["csrf_token"].as_str().unwrap().to_owned(),
        body["user"]["user_uid"].as_str().unwrap().to_owned(),
    )
}

fn extract_uids(resp: &Value) -> Vec<String> {
    resp["records"]
        .as_array()
        .expect("records array")
        .iter()
        .map(|r| r["record_uid"].as_str().unwrap().to_owned())
        .collect()
}

fn find_aggregate<'a>(aggregates: &'a [Value], field_uid: &str) -> &'a Value {
    aggregates
        .iter()
        .find(|a| a["field_uid"].as_str() == Some(field_uid))
        .unwrap_or_else(|| panic!("missing aggregate for {field_uid} in {aggregates:?}"))
}

fn assert_f64_near(actual: f64, expected: f64, label: &str) {
    assert!(
        (actual - expected).abs() < 1e-6,
        "{label}: expected {expected}, got {actual}"
    );
}

#[tokio::test]
async fn t069_golden_benchmark_filter_sort_group_and_sensitive_anti_leakage() {
    let (app, _services, _tmp) = make_app().await;

    // 1. Setup team owner + editor, viewer, outsider
    let (st, _, _) = send_json(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t069",
            "team_name": "Nookrel T069 Team",
            "admin_username": "owner69",
            "admin_password": "Password123!@#"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let (own_c, own_csrf, owner_uid) = login_user(&app, "owner69").await;

    let mut created_uids = Vec::new();
    for uname in ["editor69", "viewer69", "outsider69"] {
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
        created_uids.push(u["user_uid"].as_str().unwrap().to_owned());
    }
    let (editor_uid, viewer_uid) = (created_uids[0].clone(), created_uids[1].clone());

    let (st, _, proj) = send_json(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "name": "T069 Benchmark Project" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let puid = proj["project"]["project_uid"].as_str().unwrap().to_owned();

    for (uid, role) in [(&editor_uid, "editor"), (&viewer_uid, "viewer")] {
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

    let (ed_c, ed_csrf, ed_uid_check) = login_user(&app, "editor69").await;
    assert_eq!(ed_uid_check, editor_uid);
    let (vw_c, vw_csrf, _) = login_user(&app, "viewer69").await;
    let (out_c, out_csrf, _) = login_user(&app, "outsider69").await;

    // 2. Create benchmark table with all 9 fields
    let (st, _, tbl) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "name": "T069 Golden Dataset",
            "fields": [
                { "name": "Title", "field_type": "text", "is_primary": true, "is_required": true },
                {
                    "name": "Region",
                    "field_type": "single_select",
                    "config": {
                        "options": [
                            { "id": "East", "label": "East", "color": "#2563eb" },
                            { "id": "West", "label": "West", "color": "#16a34a" },
                            { "id": "North", "label": "North", "color": "#d97706" }
                        ]
                    }
                },
                {
                    "name": "Status",
                    "field_type": "status",
                    "config": {
                        "options": [
                            { "id": "todo", "label": "To Do", "color": "#64748b" },
                            { "id": "doing", "label": "Doing", "color": "#2563eb" },
                            { "id": "done", "label": "Done", "color": "#16a34a" }
                        ]
                    }
                },
                {
                    "name": "Amount",
                    "field_type": "currency",
                    "config": { "default_currency": "USD", "scale": 2 }
                },
                { "name": "Score", "field_type": "integer" },
                { "name": "Due Date", "field_type": "date" },
                { "name": "Owner", "field_type": "member" },
                { "name": "Note", "field_type": "text" },
                { "name": "Secret Note", "field_type": "text" }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create table failed: {tbl}");
    let tuid = tbl["table"]["table_uid"].as_str().unwrap().to_owned();
    let fields = tbl["table"]["fields"].as_array().unwrap();
    let f_title = fields[0]["field_uid"].as_str().unwrap().to_owned();
    let f_region = fields[1]["field_uid"].as_str().unwrap().to_owned();
    let f_status = fields[2]["field_uid"].as_str().unwrap().to_owned();
    let f_amount = fields[3]["field_uid"].as_str().unwrap().to_owned();
    let f_score = fields[4]["field_uid"].as_str().unwrap().to_owned();
    let f_due = fields[5]["field_uid"].as_str().unwrap().to_owned();
    let f_owner = fields[6]["field_uid"].as_str().unwrap().to_owned();
    let f_note = fields[7]["field_uid"].as_str().unwrap().to_owned();
    let f_secret = fields[8]["field_uid"].as_str().unwrap().to_owned();

    // Restrict `Secret Note` strictly to admin/owner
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
    let (st, _, pol_res) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_secret}"),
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

    // 3. Seed 20-record golden benchmark dataset
    struct SeedRow {
        idx: usize,
        region: &'static str,
        status: &'static str,
        amount: &'static str,
        currency: &'static str,
        score: i64,
        due_date: &'static str,
        is_owner: bool,
        note: Option<&'static str>,
        secret: Option<&'static str>,
    }

    let seed_rows = [
        SeedRow {
            idx: 1,
            region: "East",
            status: "todo",
            amount: "100.50",
            currency: "USD",
            score: 90,
            due_date: "2026-12-14",
            is_owner: true,
            note: Some("note-01"),
            secret: Some("SECRET-GOLD-ALPHA"),
        },
        SeedRow {
            idx: 2,
            region: "East",
            status: "todo",
            amount: "200.00",
            currency: "CNY",
            score: 90,
            due_date: "2026-12-13",
            is_owner: false,
            note: None,
            secret: Some("SECRET-ZEBRA-OMEGA"),
        },
        SeedRow {
            idx: 3,
            region: "East",
            status: "doing",
            amount: "50.25",
            currency: "USD",
            score: 80,
            due_date: "2026-12-15",
            is_owner: true,
            note: Some("note-03"),
            secret: None,
        },
        SeedRow {
            idx: 4,
            region: "East",
            status: "doing",
            amount: "300.00",
            currency: "CNY",
            score: 70,
            due_date: "2026-12-08",
            is_owner: false,
            note: Some("note-04"),
            secret: Some("SECRET-GOLD-ALPHA"),
        },
        SeedRow {
            idx: 5,
            region: "East",
            status: "done",
            amount: "125.00",
            currency: "USD",
            score: 95,
            due_date: "2026-12-21",
            is_owner: true,
            note: None,
            secret: None,
        },
        SeedRow {
            idx: 6,
            region: "East",
            status: "done",
            amount: "400.50",
            currency: "CNY",
            score: 60,
            due_date: "2026-12-01",
            is_owner: false,
            note: Some("note-06"),
            secret: Some("SECRET-ZEBRA-OMEGA"),
        },
        SeedRow {
            idx: 7,
            region: "East",
            status: "todo",
            amount: "75.25",
            currency: "USD",
            score: 50,
            due_date: "2026-11-30",
            is_owner: true,
            note: Some("note-07"),
            secret: None,
        },
        SeedRow {
            idx: 8,
            region: "West",
            status: "todo",
            amount: "150.00",
            currency: "USD",
            score: 85,
            due_date: "2026-12-14",
            is_owner: false,
            note: None,
            secret: Some("SECRET-GOLD-ALPHA"),
        },
        SeedRow {
            idx: 9,
            region: "West",
            status: "todo",
            amount: "500.00",
            currency: "CNY",
            score: 85,
            due_date: "2026-12-10",
            is_owner: true,
            note: Some("note-09"),
            secret: None,
        },
        SeedRow {
            idx: 10,
            region: "West",
            status: "doing",
            amount: "250.00",
            currency: "USD",
            score: 90,
            due_date: "2026-12-18",
            is_owner: false,
            note: Some("note-10"),
            secret: Some("SECRET-ZEBRA-OMEGA"),
        },
        SeedRow {
            idx: 11,
            region: "West",
            status: "doing",
            amount: "600.25",
            currency: "CNY",
            score: 40,
            due_date: "2026-12-22",
            is_owner: true,
            note: None,
            secret: None,
        },
        SeedRow {
            idx: 12,
            region: "West",
            status: "done",
            amount: "80.00",
            currency: "USD",
            score: 75,
            due_date: "2026-12-31",
            is_owner: false,
            note: Some("note-12"),
            secret: Some("SECRET-GOLD-ALPHA"),
        },
        SeedRow {
            idx: 13,
            region: "West",
            status: "done",
            amount: "100.00",
            currency: "CNY",
            score: 75,
            due_date: "2027-01-05",
            is_owner: true,
            note: Some("note-13"),
            secret: None,
        },
        SeedRow {
            idx: 14,
            region: "West",
            status: "doing",
            amount: "20.00",
            currency: "USD",
            score: 65,
            due_date: "2026-12-07",
            is_owner: false,
            note: None,
            secret: Some("SECRET-ZEBRA-OMEGA"),
        },
        SeedRow {
            idx: 15,
            region: "North",
            status: "todo",
            amount: "310.00",
            currency: "USD",
            score: 100,
            due_date: "2026-12-16",
            is_owner: true,
            note: Some("note-15"),
            secret: Some("SECRET-GOLD-ALPHA"),
        },
        SeedRow {
            idx: 16,
            region: "North",
            status: "todo",
            amount: "150.25",
            currency: "CNY",
            score: 30,
            due_date: "2026-12-12",
            is_owner: false,
            note: None,
            secret: None,
        },
        SeedRow {
            idx: 17,
            region: "North",
            status: "doing",
            amount: "45.00",
            currency: "USD",
            score: 80,
            due_date: "2026-12-14",
            is_owner: true,
            note: Some("note-17"),
            secret: Some("SECRET-ZEBRA-OMEGA"),
        },
        SeedRow {
            idx: 18,
            region: "North",
            status: "doing",
            amount: "250.00",
            currency: "CNY",
            score: 55,
            due_date: "2026-12-20",
            is_owner: false,
            note: Some("note-18"),
            secret: None,
        },
        SeedRow {
            idx: 19,
            region: "North",
            status: "done",
            amount: "95.00",
            currency: "USD",
            score: 88,
            due_date: "2026-11-15",
            is_owner: true,
            note: None,
            secret: Some("SECRET-GOLD-ALPHA"),
        },
        SeedRow {
            idx: 20,
            region: "North",
            status: "done",
            amount: "700.00",
            currency: "CNY",
            score: 45,
            due_date: "2026-12-09",
            is_owner: false,
            note: Some("note-20"),
            secret: Some("SECRET-ZEBRA-OMEGA"),
        },
    ];

    let mut r: HashMap<usize, String> = HashMap::new();
    for row in &seed_rows {
        let mut vals = serde_json::Map::new();
        vals.insert(f_title.clone(), json!(format!("R{:02}", row.idx)));
        vals.insert(f_region.clone(), json!(row.region));
        vals.insert(f_status.clone(), json!(row.status));
        vals.insert(
            f_amount.clone(),
            json!({ "amount": row.amount, "currency": row.currency }),
        );
        vals.insert(f_score.clone(), json!(row.score));
        vals.insert(f_due.clone(), json!(row.due_date));
        vals.insert(
            f_owner.clone(),
            json!(if row.is_owner {
                &owner_uid
            } else {
                &editor_uid
            }),
        );
        if let Some(n) = row.note {
            vals.insert(f_note.clone(), json!(n));
        }
        if let Some(s) = row.secret {
            vals.insert(f_secret.clone(), json!(s));
        }
        let (st, _, rec) = send_json(
            &app,
            "POST",
            &format!("/api/v1/projects/{puid}/tables/{tuid}/records"),
            Some(&own_c),
            Some(&own_csrf),
            Some(json!({ "values": Value::Object(vals) })),
        )
        .await;
        assert_eq!(
            st,
            StatusCode::CREATED,
            "seed row {} failed: {rec}",
            row.idx
        );
        let ruid = rec["record"]["record_uid"].as_str().unwrap().to_owned();
        r.insert(row.idx, ruid);
    }
    let expected_uids =
        |indices: &[usize]| -> Vec<String> { indices.iter().map(|i| r[i].clone()).collect() };

    let query_uri = format!("/api/v1/projects/{puid}/tables/{tuid}/records/query");

    // 4. Nested filter group: (region == "East" AND (status == "done" OR score >= 85))
    let (st, _, res) = send_json(
        &app,
        "POST",
        &query_uri,
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "filter": {
                "logic": "and",
                "nodes": [
                    {
                        "kind": "condition",
                        "field_uid": f_region,
                        "operator": "eq",
                        "value": "East"
                    },
                    {
                        "kind": "group",
                        "logic": "or",
                        "nodes": [
                            {
                                "kind": "condition",
                                "field_uid": f_status,
                                "operator": "eq",
                                "value": "done"
                            },
                            {
                                "kind": "condition",
                                "field_uid": f_score,
                                "operator": "gte",
                                "value": 85
                            }
                        ]
                    }
                ]
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "nested filter failed: {res}");
    assert_eq!(res["total_matched"], 4);
    assert_eq!(res["hidden_sensitive_count"], 0);
    assert_eq!(res["visible_fields"].as_array().unwrap().len(), 9);
    assert_eq!(extract_uids(&res), expected_uids(&[1, 2, 5, 6]));

    // 5. `in` & `not_in`
    let (st, _, res_in) = send_json(
        &app,
        "POST",
        &query_uri,
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "filter": {
                "logic": "and",
                "nodes": [{
                    "kind": "condition",
                    "field_uid": f_region,
                    "operator": "in",
                    "values": ["East", "North"]
                }]
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(res_in["total_matched"], 13);
    assert_eq!(
        extract_uids(&res_in),
        expected_uids(&[1, 2, 3, 4, 5, 6, 7, 15, 16, 17, 18, 19, 20])
    );

    let (st, _, res_not_in) = send_json(
        &app,
        "POST",
        &query_uri,
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "filter": {
                "logic": "and",
                "nodes": [{
                    "kind": "condition",
                    "field_uid": f_status,
                    "operator": "not_in",
                    "values": ["done", "doing"]
                }]
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(res_not_in["total_matched"], 7);
    assert_eq!(
        extract_uids(&res_not_in),
        expected_uids(&[1, 2, 7, 8, 9, 15, 16])
    );

    // 6. `is_empty` & `is_not_empty` on `note`
    let (st, _, res_empty) = send_json(
        &app,
        "POST",
        &query_uri,
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "filter": {
                "logic": "and",
                "nodes": [{
                    "kind": "condition",
                    "field_uid": f_note,
                    "operator": "is_empty"
                }]
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(res_empty["total_matched"], 7);
    assert_eq!(
        extract_uids(&res_empty),
        expected_uids(&[2, 5, 8, 11, 14, 16, 19])
    );

    let (st, _, res_not_empty) = send_json(
        &app,
        "POST",
        &query_uri,
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "filter": {
                "logic": "and",
                "nodes": [{
                    "kind": "condition",
                    "field_uid": f_note,
                    "operator": "is_not_empty"
                }]
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(res_not_empty["total_matched"], 13);
    assert_eq!(
        extract_uids(&res_not_empty),
        expected_uids(&[1, 3, 4, 6, 7, 9, 10, 12, 13, 15, 17, 18, 20])
    );

    // 7. `relative_date` presets with deterministic `reference_date: "2026-12-14"`
    let rel_cases: &[(&str, &[usize])] = &[
        ("today", &[1, 8, 17]),
        ("yesterday", &[2]),
        ("tomorrow", &[3]),
        ("past_7_days", &[1, 2, 4, 8, 9, 16, 17, 20]),
        ("next_7_days", &[1, 3, 5, 8, 10, 15, 17, 18]),
        ("this_week", &[1, 3, 8, 10, 15, 17, 18]),
        (
            "this_month",
            &[1, 2, 3, 4, 5, 6, 8, 9, 10, 11, 12, 14, 15, 16, 17, 18, 20],
        ),
    ];
    for (preset, exp_idx) in rel_cases {
        let (st, _, res_rel) = send_json(
            &app,
            "POST",
            &query_uri,
            Some(&own_c),
            Some(&own_csrf),
            Some(json!({
                "reference_date": "2026-12-14",
                "filter": {
                    "logic": "and",
                    "nodes": [{
                        "kind": "condition",
                        "field_uid": f_due,
                        "operator": "relative_date",
                        "relative_date": preset
                    }]
                }
            })),
        )
        .await;
        assert_eq!(
            st,
            StatusCode::OK,
            "relative_date {preset} failed: {res_rel}"
        );
        assert_eq!(
            res_rel["total_matched"],
            exp_idx.len(),
            "relative_date {preset} count mismatch"
        );
        assert_eq!(
            extract_uids(&res_rel),
            expected_uids(exp_idx),
            "relative_date {preset} UID mismatch"
        );
    }

    // 8. `$me` and `is_current_user` (Owner gets odd rows; Editor gets even rows)
    let owner_expected = expected_uids(&[1, 3, 5, 7, 9, 11, 13, 15, 17, 19]);
    let editor_expected = expected_uids(&[2, 4, 6, 8, 10, 12, 14, 16, 18, 20]);

    for filter_body in [
        json!({
            "filter": {
                "logic": "and",
                "nodes": [{
                    "kind": "condition",
                    "field_uid": f_owner,
                    "operator": "eq",
                    "value": "$me"
                }]
            }
        }),
        json!({
            "filter": {
                "logic": "and",
                "nodes": [{
                    "kind": "condition",
                    "field_uid": f_owner,
                    "operator": "is_current_user"
                }]
            }
        }),
    ] {
        let (st_o, _, res_o) = send_json(
            &app,
            "POST",
            &query_uri,
            Some(&own_c),
            Some(&own_csrf),
            Some(filter_body.clone()),
        )
        .await;
        assert_eq!(st_o, StatusCode::OK);
        assert_eq!(res_o["total_matched"], 10);
        assert_eq!(extract_uids(&res_o), owner_expected);

        let (st_e, _, res_e) = send_json(
            &app,
            "POST",
            &query_uri,
            Some(&ed_c),
            Some(&ed_csrf),
            Some(filter_body),
        )
        .await;
        assert_eq!(st_e, StatusCode::OK);
        assert_eq!(res_e["total_matched"], 10);
        assert_eq!(extract_uids(&res_e), editor_expected);
    }

    // 9. Multi-level sort (`status ASC, score DESC`) paginated with `limit: 5` across all pages
    let expected_sorted = expected_uids(&[
        10, 3, 17, 4, 14, 18, 11, 5, 19, 12, 13, 6, 20, 15, 1, 2, 8, 9, 7, 16,
    ]);
    let mut collected: Vec<String> = Vec::new();
    let mut cursor: Option<String> = None;
    let mut page_count = 0usize;
    loop {
        page_count += 1;
        assert!(page_count <= 10, "pagination loop runaway");
        let (st, _, page) = send_json(
            &app,
            "POST",
            &query_uri,
            Some(&own_c),
            Some(&own_csrf),
            Some(json!({
                "sorts": [
                    { "field_uid": f_status, "direction": "asc" },
                    { "field_uid": f_score, "direction": "desc" }
                ],
                "limit": 5,
                "cursor": cursor
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "page {page_count} failed: {page}");
        assert_eq!(page["total_matched"], 20);
        let page_uids = extract_uids(&page);
        assert_eq!(page_uids.len(), 5, "each of 4 pages must have 5 records");
        collected.extend(page_uids);
        let has_more = page["has_more"].as_bool().unwrap();
        cursor = page["next_cursor"].as_str().map(str::to_owned);
        if !has_more {
            assert!(cursor.is_none());
            break;
        }
        assert!(cursor.is_some());
    }
    assert_eq!(page_count, 4);
    assert_eq!(collected.len(), 20);
    let unique_set: HashSet<&String> = collected.iter().collect();
    assert_eq!(unique_set.len(), 20, "zero duplicates across cursor pages");
    assert_eq!(
        collected, expected_sorted,
        "exact sorted sequence with deterministic record_id ASC tie-breaker"
    );

    // 10. 2-level nested grouping (`region ASC` -> `status ASC`) + multi-currency segregation
    let (st, _, grp_res) = send_json(
        &app,
        "POST",
        &query_uri,
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "groups": [
                { "field_uid": f_region, "direction": "asc" },
                { "field_uid": f_status, "direction": "asc" }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "nested group query failed: {grp_res}");
    assert_eq!(grp_res["total_matched"], 20);

    let totals = grp_res["totals"].as_array().unwrap();
    let grand_score = find_aggregate(totals, &f_score);
    assert_f64_near(
        grand_score["sum"].as_f64().unwrap(),
        1448.0,
        "grand score sum",
    );

    let grand_amount = find_aggregate(totals, &f_amount);
    assert!(
        grand_amount["sum"].is_null(),
        "mixed-currency grand total scalar sum MUST be null, got: {grand_amount}"
    );
    assert_f64_near(
        grand_amount["currency_sums"]["USD"].as_f64().unwrap(),
        1301.0,
        "grand USD sum",
    );
    assert_f64_near(
        grand_amount["currency_sums"]["CNY"].as_f64().unwrap(),
        3201.0,
        "grand CNY sum",
    );

    let parent_groups = grp_res["groups"].as_array().unwrap();
    assert_eq!(parent_groups.len(), 3);
    let parent_keys: Vec<&str> = parent_groups
        .iter()
        .map(|g| g["group_key"].as_str().unwrap())
        .collect();
    assert_eq!(parent_keys, vec!["East", "North", "West"]);

    let mut sum_parent_counts = 0usize;
    let mut sum_parent_scores = 0.0f64;
    let mut sum_parent_usd = 0.0f64;
    let mut sum_parent_cny = 0.0f64;

    let mut sum_leaf_counts = 0usize;
    let mut sum_leaf_scores = 0.0f64;
    let mut sum_leaf_usd = 0.0f64;
    let mut sum_leaf_cny = 0.0f64;

    for pg in parent_groups {
        let p_count = pg["count"].as_u64().unwrap() as usize;
        sum_parent_counts += p_count;

        let p_aggs = pg["aggregates"].as_array().unwrap();
        let p_score = find_aggregate(p_aggs, &f_score)["sum"].as_f64().unwrap();
        let p_amt = find_aggregate(p_aggs, &f_amount);
        assert!(
            p_amt["sum"].is_null(),
            "parent region bucket has mixed currencies so scalar sum must be null"
        );
        let p_usd = p_amt["currency_sums"]["USD"].as_f64().unwrap_or(0.0);
        let p_cny = p_amt["currency_sums"]["CNY"].as_f64().unwrap_or(0.0);
        sum_parent_scores += p_score;
        sum_parent_usd += p_usd;
        sum_parent_cny += p_cny;

        let subgroups = pg["subgroups"].as_array().unwrap();
        assert_eq!(subgroups.len(), 3);
        let mut child_count = 0usize;
        let mut child_score = 0.0f64;
        let mut child_usd = 0.0f64;
        let mut child_cny = 0.0f64;
        for sg in subgroups {
            let c = sg["count"].as_u64().unwrap() as usize;
            child_count += c;
            sum_leaf_counts += c;

            let s_aggs = sg["aggregates"].as_array().unwrap();
            let s_score = find_aggregate(s_aggs, &f_score)["sum"].as_f64().unwrap();
            let s_amt = find_aggregate(s_aggs, &f_amount);
            assert!(
                s_amt["sum"].is_null(),
                "each (region, status) leaf in golden set has both USD and CNY so scalar sum must be null"
            );
            let s_usd = s_amt["currency_sums"]["USD"].as_f64().unwrap_or(0.0);
            let s_cny = s_amt["currency_sums"]["CNY"].as_f64().unwrap_or(0.0);
            child_score += s_score;
            child_usd += s_usd;
            child_cny += s_cny;
            sum_leaf_scores += s_score;
            sum_leaf_usd += s_usd;
            sum_leaf_cny += s_cny;
        }
        assert_eq!(child_count, p_count, "leaf counts must equal parent count");
        assert_f64_near(child_score, p_score, "leaf score sum == parent score sum");
        assert_f64_near(child_usd, p_usd, "leaf USD sum == parent USD sum");
        assert_f64_near(child_cny, p_cny, "leaf CNY sum == parent CNY sum");
    }

    assert_eq!(sum_parent_counts, 20);
    assert_eq!(sum_leaf_counts, 20);
    assert_f64_near(sum_parent_scores, 1448.0, "parent score totals == grand");
    assert_f64_near(sum_leaf_scores, 1448.0, "leaf score totals == grand");
    assert_f64_near(sum_parent_usd, 1301.0, "parent USD totals == grand");
    assert_f64_near(sum_leaf_usd, 1301.0, "leaf USD totals == grand");
    assert_f64_near(sum_parent_cny, 3201.0, "parent CNY totals == grand");
    assert_f64_near(sum_leaf_cny, 3201.0, "leaf CNY totals == grand");

    // 11. Sensitive column anti-leakage & side-channel verification
    // Owner (authorized) CAN filter on secret_note and gets the exact 6 matching rows
    let (st, _, own_sec) = send_json(
        &app,
        "POST",
        &query_uri,
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "filter": {
                "logic": "and",
                "nodes": [{
                    "kind": "condition",
                    "field_uid": f_secret,
                    "operator": "eq",
                    "value": "SECRET-GOLD-ALPHA"
                }]
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(own_sec["total_matched"], 6);
    assert_eq!(
        extract_uids(&own_sec),
        expected_uids(&[1, 4, 8, 12, 15, 19])
    );

    // Viewer (unauthorized): unfiltered query strips secret_note from records, visible_fields, totals, and raw JSON
    let (st, _, raw_vw_all, vw_all) = send_json_raw(
        &app,
        "POST",
        &query_uri,
        Some(&vw_c),
        Some(&vw_csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(vw_all["total_matched"], 20);
    assert_eq!(vw_all["hidden_sensitive_count"], 1);
    assert_eq!(vw_all["visible_fields"].as_array().unwrap().len(), 8);
    assert!(
        !raw_vw_all.contains("SECRET-GOLD-ALPHA")
            && !raw_vw_all.contains("SECRET-ZEBRA-OMEGA")
            && !raw_vw_all.contains(&f_secret),
        "raw viewer JSON must NEVER leak sensitive column values or field_uid"
    );
    let default_order_uids = extract_uids(&vw_all);

    // Viewer filter probes: eq, neq, is_empty, is_not_empty, contains -> ALL return 0 matches!
    for probe_op in [
        json!({ "kind": "condition", "field_uid": f_secret, "operator": "eq", "value": "SECRET-GOLD-ALPHA" }),
        json!({ "kind": "condition", "field_uid": f_secret, "operator": "neq", "value": "SECRET-GOLD-ALPHA" }),
        json!({ "kind": "condition", "field_uid": f_secret, "operator": "is_empty" }),
        json!({ "kind": "condition", "field_uid": f_secret, "operator": "is_not_empty" }),
        json!({ "kind": "condition", "field_uid": f_secret, "operator": "contains", "value": "SECRET" }),
    ] {
        let (st, _, raw, res) = send_json_raw(
            &app,
            "POST",
            &query_uri,
            Some(&vw_c),
            Some(&vw_csrf),
            Some(json!({ "filter": { "logic": "and", "nodes": [probe_op] } })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(
            res["total_matched"], 0,
            "viewer filter probe on sensitive field must not leak count: {res}"
        );
        assert!(res["records"].as_array().unwrap().is_empty());
        assert!(!raw.contains("SECRET-GOLD-ALPHA") && !raw.contains("SECRET-ZEBRA-OMEGA"));
    }

    // Viewer OR probe: (region == "East" OR secret_note == "SECRET-GOLD-ALPHA") must match ONLY the 7 East rows
    let (st, _, raw_or, vw_or) = send_json_raw(
        &app,
        "POST",
        &query_uri,
        Some(&vw_c),
        Some(&vw_csrf),
        Some(json!({
            "filter": {
                "logic": "or",
                "nodes": [
                    { "kind": "condition", "field_uid": f_region, "operator": "eq", "value": "East" },
                    { "kind": "condition", "field_uid": f_secret, "operator": "eq", "value": "SECRET-GOLD-ALPHA" }
                ]
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(vw_or["total_matched"], 7);
    assert_eq!(extract_uids(&vw_or), expected_uids(&[1, 2, 3, 4, 5, 6, 7]));
    assert!(!raw_or.contains("SECRET-GOLD-ALPHA") && !raw_or.contains("SECRET-ZEBRA-OMEGA"));

    // Viewer search probe on secret text -> 0 matches
    let (st, _, vw_search) = send_json(
        &app,
        "POST",
        &query_uri,
        Some(&vw_c),
        Some(&vw_csrf),
        Some(json!({ "search": "SECRET-GOLD-ALPHA" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(vw_search["total_matched"], 0);

    // Viewer sort probe: ASC and DESC on secret_note MUST produce identical default order (zero order leak)
    let (st_a, _, raw_sa, vw_sort_asc) = send_json_raw(
        &app,
        "POST",
        &query_uri,
        Some(&vw_c),
        Some(&vw_csrf),
        Some(json!({ "sorts": [{ "field_uid": f_secret, "direction": "asc" }] })),
    )
    .await;
    let (st_d, _, raw_sd, vw_sort_desc) = send_json_raw(
        &app,
        "POST",
        &query_uri,
        Some(&vw_c),
        Some(&vw_csrf),
        Some(json!({ "sorts": [{ "field_uid": f_secret, "direction": "desc" }] })),
    )
    .await;
    assert_eq!(st_a, StatusCode::OK);
    assert_eq!(st_d, StatusCode::OK);
    assert_eq!(extract_uids(&vw_sort_asc), default_order_uids);
    assert_eq!(extract_uids(&vw_sort_desc), default_order_uids);
    assert!(!raw_sa.contains("SECRET-GOLD-ALPHA") && !raw_sd.contains("SECRET-ZEBRA-OMEGA"));

    // Viewer group probe on secret_note -> empty groups, zero bucket leak, zero field_uid leak
    let (st, _, raw_grp, vw_grp) = send_json_raw(
        &app,
        "POST",
        &query_uri,
        Some(&vw_c),
        Some(&vw_csrf),
        Some(json!({ "groups": [{ "field_uid": f_secret, "direction": "asc" }] })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        vw_grp["groups"].as_array().unwrap().is_empty(),
        "grouping by unauthorized sensitive field must produce zero buckets: {vw_grp}"
    );
    assert!(!raw_grp.contains(&f_secret) && !raw_grp.contains("SECRET-GOLD-ALPHA"));

    // Outsider (non-member) gets 404 NOT_FOUND (zero existence leak)
    let (st, _, _) = send_json(
        &app,
        "POST",
        &query_uri,
        Some(&out_c),
        Some(&out_csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

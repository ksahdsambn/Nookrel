//! T062 integration tests: pure timezone-invariant `date`, RFC3339 `datetime`,
//! `duration`, strict `checkbox`, and `status` / `single_select` / `multi_select`
//! stable `opt_...` IDs & option lifecycle (rename, impact preview, merge, delete).

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::table_fields::{format_pure_date_for_timezone, validate_datetime_rfc3339};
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
    let tmp = TempDirGuard::new("t062");
    let db_path = tmp.0.join("nookrel.sqlite");
    let pool = DbPool::open(&db_path, 1, 32).unwrap();
    let services = Arc::new(
        AppServices::new(pool, &tmp.0, Some("init-tok-t062"), false, None, None)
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
async fn t062_temporal_checkbox_and_select_option_lifecycle() {
    let (app, services, _tmp) = make_app().await;

    let (st, _, _) = send_json(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t062",
            "team_name": "Nookrel T062 Team",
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
        Some(json!({ "name": "时间与选项字段测试项目" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let puid = proj["project"]["project_uid"].as_str().unwrap().to_owned();

    // Create table with temporal, checkbox, indexed status, and single_select fields
    let (st, _, tbl) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "name": "里程碑与工单表",
            "fields": [
                { "name": "事项", "field_type": "text", "is_primary": true },
                { "name": "计划日期", "field_type": "date" },
                { "name": "截止时间", "field_type": "datetime" },
                { "name": "预计时长", "field_type": "duration" },
                { "name": "已完成", "field_type": "checkbox" },
                {
                    "name": "状态",
                    "field_type": "status",
                    "is_indexed": true,
                    "config": {
                        "options": [
                            { "label": "待处理", "color": "#64748b", "group": "todo" },
                            { "label": "进行中", "color": "#2563eb", "group": "in_progress" },
                            { "label": "已完成", "color": "#16a34a", "group": "done" }
                        ]
                    }
                },
                {
                    "name": "优先级",
                    "field_type": "single_select",
                    "config": {
                        "options": [
                            { "label": "高", "color": "#dc2626" },
                            { "label": "中", "color": "#d97706" },
                            { "label": "低", "color": "#64748b" }
                        ]
                    }
                }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create_table failed: {tbl}");
    let tuid = tbl["table"]["table_uid"].as_str().unwrap().to_owned();
    let fields = tbl["table"]["fields"].as_array().unwrap();
    let f_title = fields[0]["field_uid"].as_str().unwrap().to_owned();
    let f_date = fields[1]["field_uid"].as_str().unwrap().to_owned();
    let f_dt = fields[2]["field_uid"].as_str().unwrap().to_owned();
    let f_dur = fields[3]["field_uid"].as_str().unwrap().to_owned();
    let f_chk = fields[4]["field_uid"].as_str().unwrap().to_owned();
    let f_status = fields[5]["field_uid"].as_str().unwrap().to_owned();
    let f_single = fields[6]["field_uid"].as_str().unwrap().to_owned();

    // Verify stable opt_... IDs were assigned automatically on table creation
    let status_opts = fields[5]["config"]["options"].as_array().unwrap();
    assert_eq!(status_opts.len(), 3);
    let status_a = status_opts[0]["id"].as_str().unwrap().to_owned();
    let status_b = status_opts[1]["id"].as_str().unwrap().to_owned();
    let status_c = status_opts[2]["id"].as_str().unwrap().to_owned();
    for oid in [&status_a, &status_b, &status_c] {
        assert!(oid.starts_with("opt_"), "expected opt_ prefix, got {oid}");
    }

    let single_opts = fields[6]["config"]["options"].as_array().unwrap();
    assert_eq!(single_opts.len(), 3);
    let single_a = single_opts[0]["id"].as_str().unwrap().to_owned();
    let single_b = single_opts[1]["id"].as_str().unwrap().to_owned();
    let single_c = single_opts[2]["id"].as_str().unwrap().to_owned();
    for oid in [&single_a, &single_b, &single_c] {
        assert!(oid.starts_with("opt_"), "expected opt_ prefix, got {oid}");
    }

    // Add multi_select field via POST /fields and verify opt_... IDs assigned
    let (st, _, added) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "name": "标签",
            "field_type": "multi_select",
            "config": {
                "options": [
                    { "label": "前端", "color": "#2563eb" },
                    { "label": "后端", "color": "#7c3aed" }
                ]
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "add_field failed: {added}");
    let f_multi = added["field"]["field_uid"].as_str().unwrap().to_owned();
    let multi_opts_init = added["field"]["config"]["options"].as_array().unwrap();
    assert_eq!(multi_opts_init.len(), 2);
    let multi_a = multi_opts_init[0]["id"].as_str().unwrap().to_owned();
    let multi_b = multi_opts_init[1]["id"].as_str().unwrap().to_owned();
    assert!(multi_a.starts_with("opt_"));
    assert!(multi_b.starts_with("opt_"));

    // Update multi_select via PATCH /fields/{f_multi} to append a new option without an ID
    let (st, _, patched_field) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_multi}"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "config": {
                "options": [
                    { "id": multi_a, "label": "前端", "color": "#2563eb", "order": 0 },
                    { "id": multi_b, "label": "后端", "color": "#7c3aed", "order": 1 },
                    { "label": "安全", "color": "#dc2626", "order": 2 }
                ]
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "update_field failed: {patched_field}");
    let multi_opts = patched_field["field"]["config"]["options"]
        .as_array()
        .unwrap();
    assert_eq!(multi_opts.len(), 3);
    assert_eq!(multi_opts[0]["id"], multi_a);
    assert_eq!(multi_opts[1]["id"], multi_b);
    let multi_c = multi_opts[2]["id"].as_str().unwrap().to_owned();
    assert!(multi_c.starts_with("opt_"));

    // 1. Validation rejections: bad pure dates, bad datetime, negative durations, string checkbox, unknown option
    let bad_cases = vec![
        json!({ f_date.clone(): "2025-02-29" }),
        json!({ f_date.clone(): "2026-05-01T00:00:00Z" }),
        json!({ f_dt.clone(): "2026-06-15" }),
        json!({ f_dur.clone(): -60 }),
        json!({ f_dur.clone(): "-00:10:00" }),
        json!({ f_chk.clone(): "true" }),
        json!({ f_status.clone(): "opt_does_not_exist" }),
        json!({ f_single.clone(): "opt_does_not_exist" }),
        json!({ f_multi.clone(): ["opt_does_not_exist"] }),
    ];
    for values in bad_cases {
        let (st, _, body) = send_json(
            &app,
            "POST",
            &format!("/api/v1/projects/{puid}/tables/{tuid}/records"),
            Some(&cookie),
            Some(&csrf),
            Some(json!({ "values": values })),
        )
        .await;
        assert_eq!(
            st,
            StatusCode::BAD_REQUEST,
            "expected 400 for {values}, got {body}"
        );
    }

    // 2. Insert 3 valid records covering pure date, datetime offset, duration, checkbox, status, single_select, multi_select
    let (st, _, r1) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "values": {
                f_title.clone(): "任务一",
                f_date.clone(): "2024-02-29",
                f_dt.clone(): "2026-06-15T09:30:00+08:00",
                f_dur.clone(): "01:30:00",
                f_chk.clone(): true,
                f_status.clone(): status_a,
                f_single.clone(): single_a,
                f_multi.clone(): [multi_a, multi_b]
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "r1 failed: {r1}");
    let r1_uid = r1["record"]["record_uid"].as_str().unwrap().to_owned();

    // Pure date is timezone-invariant across UTC, Asia/Shanghai, America/New_York
    let stored_date = r1["record"]["values"][&f_date].as_str().unwrap();
    assert_eq!(stored_date, "2024-02-29");
    assert_eq!(
        format_pure_date_for_timezone(stored_date, "UTC"),
        "2024-02-29"
    );
    assert_eq!(
        format_pure_date_for_timezone(stored_date, "Asia/Shanghai"),
        "2024-02-29"
    );
    assert_eq!(
        format_pure_date_for_timezone(stored_date, "America/New_York"),
        "2024-02-29"
    );

    // DateTime preserves RFC3339 offset semantics
    let stored_dt = r1["record"]["values"][&f_dt].as_str().unwrap();
    assert_eq!(stored_dt, "2026-06-15T09:30:00+08:00");
    let (_, ms_shanghai) = validate_datetime_rfc3339(stored_dt).unwrap();
    let (_, ms_utc) = validate_datetime_rfc3339("2026-06-15T01:30:00Z").unwrap();
    assert_eq!(ms_shanghai, ms_utc);

    // Duration "01:30:00" -> 5400 seconds; checkbox strict boolean
    assert_eq!(r1["record"]["values"][&f_dur], 5400);
    assert_eq!(r1["record"]["values"][&f_chk], true);

    let (st, _, r2) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "values": {
                f_title.clone(): "任务二",
                f_date.clone(): "2024-02-29",
                f_dur.clone(): 120,
                f_chk.clone(): false,
                f_status.clone(): status_a,
                f_single.clone(): single_a,
                f_multi.clone(): [multi_a, multi_c]
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "r2 failed: {r2}");
    let r2_uid = r2["record"]["record_uid"].as_str().unwrap().to_owned();
    assert_eq!(r2["record"]["values"][&f_chk], false);

    let (st, _, r3) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "values": {
                f_title.clone(): "任务三",
                f_status.clone(): status_a,
                f_single.clone(): single_a,
                f_multi.clone(): [multi_a]
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "r3 failed: {r3}");
    let r3_uid = r3["record"]["record_uid"].as_str().unwrap().to_owned();

    // 3. Rename option label on status & multi_select -> opt_id stays unchanged on all 3 records
    let (st, _, renamed_status) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_status}/options/{status_a}"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "label": "待分派",
            "color": "#0ea5e9"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "rename status failed: {renamed_status}");
    assert_eq!(renamed_status["result"]["affected_record_count"], 0);
    let schema_after_rename = renamed_status["result"]["schema_version"].as_i64().unwrap();
    let renamed_opt = renamed_status["result"]["options"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["id"] == status_a)
        .unwrap();
    assert_eq!(renamed_opt["label"], "待分派");
    assert_eq!(renamed_opt["color"], "#0ea5e9");

    // Stale expected_schema_version must return 409 CONFLICT
    let (st, _, _) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_status}/options/{status_a}"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "label": "冲突测试",
            "expected_schema_version": 1
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);

    let (st, _, renamed_multi) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_multi}/options/{multi_a}"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "label": "Web前端",
            "expected_schema_version": schema_after_rename
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "rename multi failed: {renamed_multi}");
    assert_eq!(renamed_multi["result"]["affected_record_count"], 0);

    // Verify all 3 records still reference unchanged opt_... IDs
    let (st, _, page_after_rename) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let recs = page_after_rename["records"].as_array().unwrap();
    assert_eq!(recs.len(), 3);
    for rec in recs {
        assert_eq!(rec["values"][&f_status], status_a);
        let tags = rec["values"][&f_multi].as_array().unwrap();
        assert!(tags.iter().any(|v| v == &multi_a));
    }

    // 4. Impact preview before delete/merge
    let (st, _, impact_status) = send_json(
        &app,
        "GET",
        &format!(
            "/api/v1/projects/{puid}/tables/{tuid}/fields/{f_status}/options/{status_a}/impact"
        ),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "impact status failed: {impact_status}");
    assert_eq!(impact_status["impact"]["option_id"], status_a);
    assert_eq!(impact_status["impact"]["option_label"], "待分派");
    assert_eq!(impact_status["impact"]["affected_record_count"], 3);
    assert_eq!(
        impact_status["impact"]["sample_record_uids"]
            .as_array()
            .unwrap()
            .len(),
        3
    );

    let (st, _, impact_multi) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_multi}/options/{multi_a}/impact"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "impact multi failed: {impact_multi}");
    assert_eq!(impact_multi["impact"]["affected_record_count"], 3);

    // 5. Merge status_a -> status_b (also exercises typed-index re-sync on indexed field!)
    let (st, _, merge_status) = send_json(
        &app,
        "POST",
        &format!(
            "/api/v1/projects/{puid}/tables/{tuid}/fields/{f_status}/options/{status_a}/delete"
        ),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "merge_into_option_id": status_b })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "merge status failed: {merge_status}");
    assert_eq!(merge_status["result"]["affected_record_count"], 3);
    let remaining_status_ids: Vec<&str> = merge_status["result"]["options"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["id"].as_str().unwrap())
        .collect();
    assert!(!remaining_status_ids.contains(&status_a.as_str()));
    assert!(remaining_status_ids.contains(&status_b.as_str()));

    let stats = services.tables.storage_stats(&puid, &tuid).await.unwrap();
    assert_eq!(stats.typed_index_rows, 3);

    // 6. Merge multi_a -> multi_b (must remap AND deduplicate [multi_a, multi_b] -> [multi_b]!)
    let (st, _, merge_multi) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_multi}/options/{multi_a}/delete"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "merge_into_option_id": multi_b })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "merge multi failed: {merge_multi}");
    assert_eq!(merge_multi["result"]["affected_record_count"], 3);
    let remaining_multi_ids: Vec<&str> = merge_multi["result"]["options"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["id"].as_str().unwrap())
        .collect();
    assert!(!remaining_multi_ids.contains(&multi_a.as_str()));
    assert!(remaining_multi_ids.contains(&multi_b.as_str()));
    assert!(remaining_multi_ids.contains(&multi_c.as_str()));

    // Verify merged & deduplicated record values
    let (st, _, page_after_merge) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let merged_recs = page_after_merge["records"].as_array().unwrap();
    let rec1 = merged_recs
        .iter()
        .find(|r| r["record_uid"] == r1_uid)
        .unwrap();
    let rec2 = merged_recs
        .iter()
        .find(|r| r["record_uid"] == r2_uid)
        .unwrap();
    let rec3 = merged_recs
        .iter()
        .find(|r| r["record_uid"] == r3_uid)
        .unwrap();

    assert_eq!(rec1["values"][&f_status], status_b);
    assert_eq!(rec2["values"][&f_status], status_b);
    assert_eq!(rec3["values"][&f_status], status_b);

    assert_eq!(rec1["values"][&f_multi], json!([multi_b])); // deduplicated!
    assert_eq!(rec2["values"][&f_multi], json!([multi_b, multi_c]));
    assert_eq!(rec3["values"][&f_multi], json!([multi_b]));

    // 7. Delete used option multi_c without merge target -> removed cleanly from record 2 and config
    let (st, _, del_multi_c) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_multi}/options/{multi_c}/delete"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "delete multi_c failed: {del_multi_c}");
    assert_eq!(del_multi_c["result"]["affected_record_count"], 1);
    assert_eq!(
        del_multi_c["result"]["options"].as_array().unwrap().len(),
        1
    );

    // 8. Delete used single_select option single_a without merge target -> cleared from all 3 records
    let (st, _, del_single_a) = send_json(
        &app,
        "POST",
        &format!(
            "/api/v1/projects/{puid}/tables/{tuid}/fields/{f_single}/options/{single_a}/delete"
        ),
        Some(&cookie),
        Some(&csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "delete single_a failed: {del_single_a}");
    assert_eq!(del_single_a["result"]["affected_record_count"], 3);

    // 9. Delete unused single_select option single_c without merge target -> 0 affected records
    let (st, _, del_single_c) = send_json(
        &app,
        "POST",
        &format!(
            "/api/v1/projects/{puid}/tables/{tuid}/fields/{f_single}/options/{single_c}/delete"
        ),
        Some(&cookie),
        Some(&csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "delete single_c failed: {del_single_c}");
    assert_eq!(del_single_c["result"]["affected_record_count"], 0);
    let single_remaining: Vec<&str> = del_single_c["result"]["options"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["id"].as_str().unwrap())
        .collect();
    assert_eq!(single_remaining, vec![single_b.as_str()]);

    // Verify final records & field config reflect all deletions cleanly
    let (st, _, final_records) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    for rec in final_records["records"].as_array().unwrap() {
        assert!(
            rec["values"].get(&f_single).is_none(),
            "single_a should be cleared from record values: {rec}"
        );
        assert_eq!(rec["values"][&f_multi], json!([multi_b]));
    }

    let (st, _, final_table) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let final_fields = final_table["table"]["fields"].as_array().unwrap();
    let final_status_field = final_fields
        .iter()
        .find(|f| f["field_uid"] == f_status)
        .unwrap();
    assert!(
        !final_status_field["config"]["options"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["id"] == status_a)
    );
}

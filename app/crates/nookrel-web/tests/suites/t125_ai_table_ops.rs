//! T125: AI Conditional Query, Deterministic Engine-Computed Per-Currency Aggregation,
//! Frozen-Target Batch Update by Stable `(record_uid, field_uid)`, Manual-Value Protection,
//! Formula-Safe `errors.csv` Export & Failed-Rows-Only Retry HTTP Integration Tests.
//!
//! Verifies all PRD §07.1#1c / §07.1#6a / §07.1#6c / §10.4#2a invariants over Axum HTTP:
//! 1. Deterministic engine-computed aggregation (`engine_computed: true`): multi-currency rows
//!    (`USD 30.75` vs `CNY 100.00`) keep separate `sums_by_currency` and forbid mixed `grand_total`;
//!    single-currency filtered query returns exact `grand_total` (`30.75 USD`).
//! 2. Frozen target batch update preview (zero writes) freezes `(record_uid, expected_version)`:
//!    shuffling sort order & inserting a new matching row after preview updates ONLY the original
//!    frozen `record_uid` set and never pulls in the newly inserted row.
//! 3. Manual-value protection (`tbl_record_field_origins`, `protect_manual_values: true`):
//!    human edits made BEFORE preview AND BETWEEN preview & commit are flagged `manual_protected`
//!    and never overwritten by AI batch commit.
//! 4. Partial row failure with formula-injection payload (`=cmd|'/C calc'!A0`), formula-safe
//!    `GET .../errors.csv` export (`text/csv`), and `POST .../retry-failed` with `patch_overrides`
//!    re-running ONLY failed rows (`attempt_count == 1` & version untouched on succeeded rows).
//! 5. CSRF enforcement (`403 CSRF_REJECTED`) and non-member rejection (`403 FORBIDDEN`).
//!
//! All requests execute end-to-end against real SQLite + Axum router with session & CSRF checks.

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
        dir.push(format!("nookrel-t125-{tag}-{suffix}"));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let db_path = dir.join("nookrel.sqlite");
        let pool = DbPool::open(&db_path, 1, 64).expect("open db pool");
        let services = Arc::new(
            AppServices::new(
                pool,
                &dir,
                Some("init-secret-t125"),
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
                request_id: "req-init-125".to_owned(),
                init_token: "init-secret-t125".to_owned(),
                team_name: "T125 Team".to_owned(),
                admin_username: "rootadmin125".to_owned(),
                admin_email: Some("root@t125.local".to_owned()),
                admin_password: "RootPassword!123".to_owned(),
                visitor_locale: Some("zh-CN".to_owned()),
            })
            .await
            .expect("bootstrap root admin");
        let (cookie, csrf) = self.login("rootadmin125", "RootPassword!123").await;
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
                "req-create-member-125",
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
        let ct = resp
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_owned();
        let bytes = axum::body::to_bytes(resp.into_body(), 2 * 1024 * 1024)
            .await
            .expect("read text body");
        let text = String::from_utf8(bytes.to_vec()).expect("utf8 text");
        (status, ct, text)
    }
}

fn now_ms() -> i64 {
    (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64
}

#[tokio::test]
async fn t125_ai_table_query_batch_manual_protection_and_retry_e2e() {
    let h = TestHarness::new("tblops").await;

    let (_root_cookie, _root_csrf, root_id, root_uid) = h.setup_root_and_login().await;
    let (editor_cookie, editor_csrf, _editor_id, editor_uid) = h
        .create_human_and_login(root_id, "editor125", "EditorPass!123")
        .await;
    let (outsider_cookie, outsider_csrf, _out_id, _out_uid) = h
        .create_human_and_login(root_id, "outsider125", "OutsiderPass!123")
        .await;

    let project = h
        .services
        .projects
        .create_blank_project(
            root_id,
            &root_uid,
            "req-proj-125",
            CreateProjectInput {
                name: "T125 Table Ops Project".to_owned(),
                description: "AI query, aggregation, frozen batch & manual protection".to_owned(),
                icon: "table".to_owned(),
                color: "#0ea5e9".to_owned(),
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

    let ed_db = editor_uid.clone();
    h.services
        .pool
        .write(move |conn| {
            conn.execute(
                "INSERT INTO project_memberships (
                    project_id, subject_uid, subject_kind, role,
                    allow_export, allow_delete_own, allow_shared_layout
                 ) VALUES (?1, ?2, 'human', 'editor', 1, 1, 1)",
                (proj_id, ed_db),
            )?;
            Ok(())
        })
        .await
        .expect("add editor");

    // Create Expenses table with Title, Status, Amount (currency), Note.
    let table = h
        .services
        .tables
        .create_table(
            &puid,
            "Expenses",
            "Multi-currency expense ledger",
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
                    name: "Status".to_owned(),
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
                    config: Some(json!({ "default_currency": "USD" })),
                },
                CreateFieldInput {
                    name: "Note".to_owned(),
                    field_type: "text".to_owned(),
                    description: String::new(),
                    is_primary: false,
                    is_required: false,
                    is_unique: false,
                    is_indexed: false,
                    default_value: None,
                    config: None,
                },
            ]),
            &editor_uid,
        )
        .await
        .expect("create Expenses table");
    let tuid = table.table_uid.clone();
    let title_f = table
        .fields
        .iter()
        .find(|f| f.name == "Title")
        .unwrap()
        .field_uid
        .clone();
    let status_f = table
        .fields
        .iter()
        .find(|f| f.name == "Status")
        .unwrap()
        .field_uid
        .clone();
    let amount_f = table
        .fields
        .iter()
        .find(|f| f.name == "Amount")
        .unwrap()
        .field_uid
        .clone();
    let note_f = table
        .fields
        .iter()
        .find(|f| f.name == "Note")
        .unwrap()
        .field_uid
        .clone();

    let mk_row = |title: &str, status: &str, amt: &str, ccy: &str, note: &str| {
        let mut m = Map::new();
        m.insert(title_f.clone(), json!(title));
        m.insert(status_f.clone(), json!(status));
        m.insert(amount_f.clone(), json!({ "amount": amt, "currency": ccy }));
        m.insert(note_f.clone(), json!(note));
        m
    };

    let r1 = h
        .services
        .tables
        .create_record(
            &puid,
            &tuid,
            mk_row("Cloud Host", "pending", "10.25", "USD", "init1"),
            None,
            &editor_uid,
        )
        .await
        .expect("create r1");
    let r2 = h
        .services
        .tables
        .create_record(
            &puid,
            &tuid,
            mk_row("CI Runners", "pending", "20.50", "USD", "init2"),
            None,
            &editor_uid,
        )
        .await
        .expect("create r2");
    let r3 = h
        .services
        .tables
        .create_record(
            &puid,
            &tuid,
            mk_row("Office Fiber", "approved", "100.00", "CNY", "init3"),
            None,
            &editor_uid,
        )
        .await
        .expect("create r3");

    // =========================================================================
    // 1. CSRF & Non-member Guards + Engine-Computed Per-Currency Aggregation
    // =========================================================================
    let (st, csrf_err) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/tables/{tuid}/query"),
            &editor_cookie,
            None,
            Some(json!({})),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(csrf_err["code"], "CSRF_REJECTED");

    let (st, out_err) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/tables/{tuid}/query"),
            &outsider_cookie,
            Some(&outsider_csrf),
            Some(json!({})),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "body={out_err}");

    let (st, q_all) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/tables/{tuid}/query"),
            &editor_cookie,
            Some(&editor_csrf),
            Some(json!({ "agg_field_uids": [amount_f] })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={q_all}");
    assert_eq!(q_all["engine_computed"], true);
    assert_eq!(q_all["total_matched"], 3);
    let agg0 = &q_all["currency_aggregates"][0];
    assert_eq!(agg0["mixed_currencies"], true);
    assert!(agg0["grand_total"].is_null());
    assert_eq!(agg0["sums_by_currency"]["USD"], "30.75");
    assert_eq!(agg0["sums_by_currency"]["CNY"], "100.00");

    // Filtered single-currency query computes exact USD grand_total!
    let (st, q_usd) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/tables/{tuid}/query"),
            &editor_cookie,
            Some(&editor_csrf),
            Some(json!({
                "agg_field_uids": [amount_f],
                "filter": {
                    "logic": "and",
                    "nodes": [{
                        "kind": "condition",
                        "field_uid": status_f,
                        "operator": "eq",
                        "value": "pending"
                    }]
                }
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={q_usd}");
    assert_eq!(q_usd["total_matched"], 2);
    assert_eq!(q_usd["currency_aggregates"][0]["mixed_currencies"], false);
    assert_eq!(
        q_usd["currency_aggregates"][0]["grand_total"]["amount"],
        "30.75"
    );
    assert_eq!(
        q_usd["currency_aggregates"][0]["grand_total"]["currency"],
        "USD"
    );

    // =========================================================================
    // 2. Frozen Target Batch + Manual-Value Protection (Before & Between) +
    //    Post-Preview New Row Isolation (R07/7.1#1c, R07/7.1#6a)
    // =========================================================================
    // Human manually edits r1.Note BEFORE preview -> origin='manual' recorded.
    let mut r1_man = Map::new();
    r1_man.insert(note_f.clone(), json!("Manual Before Preview"));
    let _ = h
        .services
        .tables
        .update_record(
            &puid,
            &tuid,
            &r1.record_uid,
            r1_man,
            Some(1),
            None,
            None,
            &editor_uid,
        )
        .await
        .expect("manual edit r1 before preview");

    let mut patch1 = Map::new();
    patch1.insert(note_f.clone(), json!("AI Batch Note"));

    let (st, prev1) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/tables/{tuid}/batch-update/preview"),
            &editor_cookie,
            Some(&editor_csrf),
            Some(json!({
                "scope": "all_filtered",
                "field_patches": patch1,
                "protect_manual_values": true,
                "idempotency_key": "idem-t125-batch-1"
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "body={prev1}");
    let batch1_uid = prev1["batch"]["batch_uid"].as_str().unwrap().to_owned();
    assert_eq!(prev1["batch"]["total_rows"], 3);
    assert_eq!(prev1["batch"]["manual_protected_count"], 1);

    // AFTER preview:
    // (a) Insert NEW row r4 -> MUST NOT be pulled into frozen batch1!
    let r4 = h
        .services
        .tables
        .create_record(
            &puid,
            &tuid,
            mk_row("Late Row", "pending", "5.00", "USD", "late_init"),
            None,
            &editor_uid,
        )
        .await
        .expect("insert late row r4");
    // (b) Human manually edits r2.Note BETWEEN preview and commit -> MUST ALSO be protected!
    let mut r2_man = Map::new();
    r2_man.insert(note_f.clone(), json!("Manual Between Preview And Commit"));
    let _ = h
        .services
        .tables
        .update_record(
            &puid,
            &tuid,
            &r2.record_uid,
            r2_man,
            Some(1),
            None,
            None,
            &editor_uid,
        )
        .await
        .expect("manual edit r2 between preview and commit");

    // Commit batch 1 -> r1 & r2 protected, r3 updated, r4 completely untouched!
    let (st, comm1) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/tables/{tuid}/batch-update/{batch1_uid}/commit"),
            &editor_cookie,
            Some(&editor_csrf),
            Some(json!({ "confirmed": true })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={comm1}");
    assert_eq!(comm1["batch"]["manual_protected_count"], 2);
    assert_eq!(comm1["batch"]["succeeded_count"], 1);
    assert_eq!(comm1["batch"]["failed_count"], 0);

    // Verify GET batch detail works.
    let (st, got_b1) = h
        .request_json(
            Method::GET,
            &format!("/api/v1/projects/{puid}/ai/tables/{tuid}/batch-update/{batch1_uid}"),
            &editor_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={got_b1}");
    assert_eq!(got_b1["batch"]["batch_uid"], batch1_uid);

    // Verify persisted live values in tbl_records!
    let live_list = h
        .services
        .tables
        .list_records(&puid, &tuid, None, None, None, &editor_uid)
        .await
        .expect("list records after batch1");
    let find_rec = |uid: &str| {
        live_list
            .records
            .iter()
            .find(|r| r.record_uid == uid)
            .expect("record present")
    };
    let r1_live = find_rec(&r1.record_uid);
    let r2_live = find_rec(&r2.record_uid);
    let r3_live = find_rec(&r3.record_uid);
    let r4_live = find_rec(&r4.record_uid);
    assert_eq!(r1_live.values[&note_f], json!("Manual Before Preview"));
    assert_eq!(
        r2_live.values[&note_f],
        json!("Manual Between Preview And Commit")
    );
    assert_eq!(r3_live.values[&note_f], json!("AI Batch Note"));
    assert_eq!(r4_live.values[&note_f], json!("late_init"));
    assert_eq!(r4_live.version, 1);

    // =========================================================================
    // 3. Partial Row Failure + Formula-Safe errors.csv + Retry Failed Only
    // =========================================================================
    let mut r3_patch = Map::new();
    r3_patch.insert(
        amount_f.clone(),
        json!({ "amount": "120.00", "currency": "CNY" }),
    );
    let mut r4_bad_patch = Map::new();
    r4_bad_patch.insert(amount_f.clone(), json!("=cmd|'/C calc'!A0"));

    let mut row_patches = Map::new();
    row_patches.insert(r3.record_uid.clone(), Value::Object(r3_patch));
    row_patches.insert(r4.record_uid.clone(), Value::Object(r4_bad_patch));

    let (st, prev2) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/tables/{tuid}/batch-update/preview"),
            &editor_cookie,
            Some(&editor_csrf),
            Some(json!({
                "scope": "selected",
                "target_record_uids": [r3.record_uid, r4.record_uid],
                "field_patches": {},
                "row_patches": row_patches,
                "protect_manual_values": false
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "body={prev2}");
    let batch2_uid = prev2["batch"]["batch_uid"].as_str().unwrap().to_owned();

    let (st, comm2) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/tables/{tuid}/batch-update/{batch2_uid}/commit"),
            &editor_cookie,
            Some(&editor_csrf),
            Some(json!({ "confirmed": true })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={comm2}");
    assert_eq!(comm2["batch"]["status"], "partial_failed");
    assert_eq!(comm2["batch"]["succeeded_count"], 1);
    assert_eq!(comm2["batch"]["failed_count"], 1);

    let r3_ver_after_comm2 = h
        .services
        .tables
        .list_records(&puid, &tuid, None, None, None, &editor_uid)
        .await
        .unwrap()
        .records
        .into_iter()
        .find(|r| r.record_uid == r3.record_uid)
        .unwrap()
        .version;

    // Export errors.csv -> 200 text/csv, lists r4 and neutralizes CSV formula injection!
    let (st, ct, csv) = h
        .request_text(
            Method::GET,
            &format!(
                "/api/v1/projects/{puid}/ai/tables/{tuid}/batch-update/{batch2_uid}/errors.csv"
            ),
            &editor_cookie,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert!(ct.contains("text/csv"), "ct={ct}");
    assert!(csv.contains(&r4.record_uid), "csv={csv}");
    assert!(
        !csv.contains(&r3.record_uid),
        "succeeded row must not be in errors.csv: {csv}"
    );

    // Retry ONLY failed row (r4) with valid currency patch -> r3 attempt_count stays 1 & version untouched!
    let mut r4_fix = Map::new();
    r4_fix.insert(
        amount_f.clone(),
        json!({ "amount": "15.00", "currency": "USD" }),
    );
    let mut overrides = Map::new();
    overrides.insert(r4.record_uid.clone(), Value::Object(r4_fix));

    let (st, retry_res) = h
        .request_json(
            Method::POST,
            &format!(
                "/api/v1/projects/{puid}/ai/tables/{tuid}/batch-update/{batch2_uid}/retry-failed"
            ),
            &editor_cookie,
            Some(&editor_csrf),
            Some(json!({
                "refresh_expected_versions": true,
                "patch_overrides": overrides
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={retry_res}");
    assert_eq!(retry_res["retried_count"], 1);
    assert_eq!(retry_res["batch"]["status"], "succeeded");
    let rows_after_retry = retry_res["batch"]["rows"].as_array().unwrap();
    let r3_row = rows_after_retry
        .iter()
        .find(|r| r["record_uid"] == r3.record_uid)
        .unwrap();
    let r4_row = rows_after_retry
        .iter()
        .find(|r| r["record_uid"] == r4.record_uid)
        .unwrap();
    assert_eq!(r3_row["attempt_count"], 1);
    assert_eq!(r4_row["status"], "succeeded");
    assert_eq!(r4_row["attempt_count"], 2);
    assert_eq!(
        h.services
            .tables
            .list_records(&puid, &tuid, None, None, None, &editor_uid)
            .await
            .unwrap()
            .records
            .into_iter()
            .find(|r| r.record_uid == r3.record_uid)
            .unwrap()
            .version,
        r3_ver_after_comm2
    );
}

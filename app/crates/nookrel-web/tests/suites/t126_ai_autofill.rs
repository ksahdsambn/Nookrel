//! T126: AI Auto-Fill Column (`ai_fill`) Configuration, Self-Loop Prevention,
//! Input-Version SHA-256 Deduplication, Manual-Override Protection,
//! Strict Output-Type Validation & Daily/Monthly Quota Cap HTTP Integration Tests.
//!
//! Verifies all PRD §7.2 / §7.5 invariants over Axum HTTP:
//! 1. CSRF enforcement (`403 CSRF_REJECTED`) and non-member rejection (`403 FORBIDDEN`).
//! 2. Creating an `ai_fill` column, self-loop rejection (`400 SELF_LOOP_FORBIDDEN`), valid
//!    `PUT .../autofill` configuration + `GET .../autofill` retrieval, and T145 field dependency
//!    registration in `tbl_field_dependencies`.
//! 3. Initial manual run (`POST .../autofill/run`) fills empty cells, stamps `ai_autofill` origin
//!    and `trigger_suppression_token` (`ai_autofill:<config_uid>`), and exposes cell state metadata
//!    (`source_summary`, `model_id`, `ran_at_ms`, `trigger_source`) on both `/states` and `/status`.
//! 4. Repeat run on unchanged inputs skips via SHA-256 dedup (`skipped_dedup_count == 2`,
//!    `model_calls_made == 0`).
//! 5. Manual override protection: human edit sets `origin = 'manual'`; subsequent regenerate skips
//!    the cell (`skipped_manual_count == 1`, `model_calls_made == 0`) and preserves the human value.
//! 6. Strict output-type validation: invalid output (`"not-an-integer"` for `integer`) is NEVER
//!    written to `tbl_records`; cell state records `status == "failed"` with non-empty
//!    `failure_reason`.
//! 7. Daily quota cap exceeded returns `429 AUTOFILL_QUOTA_EXCEEDED` with `daily_used`/`daily_limit`
//!    (top-level and nested `error.*`), zero model calls, and cell state `blocked_quota`.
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
        dir.push(format!("nookrel-t126-{tag}-{suffix}"));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let db_path = dir.join("nookrel.sqlite");
        let pool = DbPool::open(&db_path, 1, 64).expect("open db pool");
        let services = Arc::new(
            AppServices::new(
                pool,
                &dir,
                Some("init-secret-t126"),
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
                request_id: "req-init-126".to_owned(),
                init_token: "init-secret-t126".to_owned(),
                team_name: "T126 Team".to_owned(),
                admin_username: "rootadmin126".to_owned(),
                admin_email: Some("root@t126.local".to_owned()),
                admin_password: "RootPassword!123".to_owned(),
                visitor_locale: Some("zh-CN".to_owned()),
            })
            .await
            .expect("bootstrap root admin");
        let (cookie, csrf) = self.login("rootadmin126", "RootPassword!123").await;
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
                "req-create-member-126",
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
}

#[tokio::test]
async fn t126_autofill_http_e2e_self_loop_dedup_manual_protection_type_validation_and_quota() {
    let h = TestHarness::new("autofill").await;
    let (admin_cookie, admin_csrf, admin_id, admin_uid) = h.setup_root_and_login().await;
    let (outsider_cookie, outsider_csrf, _outsider_id, _outsider_uid) = h
        .create_human_and_login(admin_id, "outsider126", "OutsiderPass!123")
        .await;

    let now_ms = OffsetDateTime::now_utc().unix_timestamp() * 1000;
    let proj = h
        .services
        .projects
        .create_blank_project(
            admin_id,
            &admin_uid,
            "req-proj-126",
            CreateProjectInput {
                name: "T126 Autofill Project".to_owned(),
                description: "AI Auto-Fill HTTP integration test".to_owned(),
                icon: "sparkles".to_owned(),
                color: "#7c3aed".to_owned(),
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

    let tbl = h
        .services
        .tables
        .create_table(
            &puid,
            "Support Queue",
            "Tickets with AI priority score column",
            Some(vec![
                CreateFieldInput {
                    name: "Summary".to_owned(),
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
                    name: "AI Priority Score".to_owned(),
                    field_type: "ai_fill".to_owned(),
                    description: "Auto-filled integer priority 1..100".to_owned(),
                    is_primary: false,
                    is_required: false,
                    is_unique: false,
                    is_indexed: false,
                    default_value: None,
                    config: None,
                },
            ]),
            &admin_uid,
        )
        .await
        .expect("create table with ai_fill column");
    let tuid = tbl.table_uid.clone();
    let summary_f = tbl.fields[0].field_uid.clone();
    let ai_score_f = tbl.fields[1].field_uid.clone();

    let cfg_uri = format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{ai_score_f}/autofill");
    let run_uri = format!("{cfg_uri}/run");
    let states_uri = format!("{cfg_uri}/states");
    let status_uri = format!("{cfg_uri}/status");

    // -------------------------------------------------------------------------
    // 1. CSRF & non-member guards
    // -------------------------------------------------------------------------
    let (csrf_status, csrf_body) = h
        .request_json(
            Method::PUT,
            &cfg_uri,
            &admin_cookie,
            None,
            Some(json!({
                "input_field_uids": [&summary_f],
                "prompt_template": "Score urgency 1..100",
                "output_type": "integer"
            })),
        )
        .await;
    assert_eq!(csrf_status, StatusCode::FORBIDDEN);
    assert_eq!(csrf_body["code"], "CSRF_REJECTED");

    let (out_get_status, out_get_body) = h
        .request_json(Method::GET, &cfg_uri, &outsider_cookie, None, None)
        .await;
    assert_eq!(out_get_status, StatusCode::FORBIDDEN);
    assert_eq!(out_get_body["code"], "FORBIDDEN");

    let (out_put_status, out_put_body) = h
        .request_json(
            Method::PUT,
            &cfg_uri,
            &outsider_cookie,
            Some(&outsider_csrf),
            Some(json!({
                "input_field_uids": [&summary_f],
                "prompt_template": "Score urgency 1..100",
                "output_type": "integer"
            })),
        )
        .await;
    assert_eq!(out_put_status, StatusCode::FORBIDDEN);
    assert_eq!(out_put_body["code"], "FORBIDDEN");

    // -------------------------------------------------------------------------
    // 2. Self-loop MUST be rejected (400 SELF_LOOP_FORBIDDEN)
    // -------------------------------------------------------------------------
    let (loop_status, loop_body) = h
        .request_json(
            Method::PUT,
            &cfg_uri,
            &admin_cookie,
            Some(&admin_csrf),
            Some(json!({
                "input_field_uids": [&summary_f, &ai_score_f],
                "prompt_template": "Score urgency 1..100",
                "output_type": "integer"
            })),
        )
        .await;
    assert_eq!(loop_status, StatusCode::BAD_REQUEST);
    assert_eq!(loop_body["code"], "SELF_LOOP_FORBIDDEN");

    // -------------------------------------------------------------------------
    // 3. Configure valid ai_fill rule & verify GET + tbl_field_dependencies
    // -------------------------------------------------------------------------
    let (cfg_status, cfg_body) = h
        .request_json(
            Method::PUT,
            &cfg_uri,
            &admin_cookie,
            Some(&admin_csrf),
            Some(json!({
                "input_field_uids": [&summary_f],
                "model_id": "gpt-4o-mini",
                "prompt_template": "Assign integer urgency score 1..100",
                "output_type": "integer",
                "output_constraints": { "min": 1, "max": 100 },
                "trigger_mode": "manual",
                "overwrite_scope": "empty_only",
                "protect_manual_values": true,
                "daily_call_limit": 5,
                "monthly_call_limit": 50,
                "enabled": true
            })),
        )
        .await;
    assert_eq!(cfg_status, StatusCode::OK, "cfg_body={cfg_body}");
    let config_uid = cfg_body["config"]["config_uid"]
        .as_str()
        .expect("config_uid")
        .to_owned();
    assert_eq!(cfg_body["config"]["output_type"], "integer");
    assert_eq!(cfg_body["config"]["daily_call_limit"], 5);
    assert_eq!(cfg_body["config"]["protect_manual_values"], true);

    let (get_cfg_status, get_cfg_body) = h
        .request_json(Method::GET, &cfg_uri, &admin_cookie, None, None)
        .await;
    assert_eq!(get_cfg_status, StatusCode::OK);
    assert_eq!(get_cfg_body["config"]["config_uid"], config_uid);

    let dep_cnt: i64 = h
        .services
        .pool
        .read({
            let c_uid = config_uid.clone();
            move |conn| {
                Ok(conn.query_row(
                    "SELECT COUNT(*) FROM tbl_field_dependencies WHERE consumer_kind = 'automation' AND consumer_uid = ?1",
                    (c_uid,),
                    |r| r.get(0),
                )?)
            }
        })
        .await
        .expect("query tbl_field_dependencies");
    assert_eq!(dep_cnt, 1, "input field dependency must be registered");

    // Seed 2 records with empty AI Priority Score.
    let mut v1 = Map::new();
    v1.insert(summary_f.clone(), json!("Production database outage"));
    let rec1 = h
        .services
        .tables
        .create_record(&puid, &tuid, v1, None, &admin_uid)
        .await
        .expect("create rec1");

    let mut v2 = Map::new();
    v2.insert(summary_f.clone(), json!("Minor typo on footer"));
    let rec2 = h
        .services
        .tables
        .create_record(&puid, &tuid, v2, None, &admin_uid)
        .await
        .expect("create rec2");

    // -------------------------------------------------------------------------
    // 4. First manual run -> populates empty cells + provenance + states API
    // -------------------------------------------------------------------------
    let (run1_status, run1_body) = h
        .request_json(
            Method::POST,
            &run_uri,
            &admin_cookie,
            Some(&admin_csrf),
            None,
        )
        .await;
    assert_eq!(run1_status, StatusCode::OK, "run1_body={run1_body}");
    assert_eq!(run1_body["run"]["model_calls_made"], 2);
    assert_eq!(run1_body["run"]["succeeded_count"], 2);
    assert_eq!(run1_body["run"]["failed_count"], 0);
    let suppression_tok = run1_body["run"]["trigger_suppression_token"]
        .as_str()
        .expect("trigger_suppression_token");
    assert!(
        suppression_tok.starts_with("ai_autofill:"),
        "unexpected token: {suppression_tok}"
    );

    let origin_cnt: i64 = h
        .services
        .pool
        .read({
            let f_uid = ai_score_f.clone();
            move |conn| {
                Ok(conn.query_row(
                    "SELECT COUNT(*) FROM tbl_record_field_origins WHERE field_uid = ?1 AND origin = 'ai_autofill'",
                    (f_uid,),
                    |r| r.get(0),
                )?)
            }
        })
        .await
        .expect("query origins");
    assert_eq!(
        origin_cnt, 2,
        "both auto-filled cells must record ai_autofill origin"
    );

    // Check /states and /status alias both expose cell metadata
    let (states_status, states_body) = h
        .request_json(Method::GET, &states_uri, &admin_cookie, None, None)
        .await;
    assert_eq!(states_status, StatusCode::OK);
    assert_eq!(states_body["total"], 2);
    let items = states_body["items"].as_array().expect("states items");
    assert_eq!(items.len(), 2);
    for cell in items {
        assert_eq!(cell["status"], "succeeded");
        assert!(cell["source_summary"].is_object());
        assert!(
            cell["source_summary"]["input_field_uids"]
                .as_array()
                .is_some_and(|a| !a.is_empty())
        );
        assert_eq!(cell["model_id"], "gpt-4o-mini");
        assert!(cell["ran_at_ms"].as_i64().unwrap_or(0) > 0);
        assert!(
            cell["trigger_source"]
                .as_str()
                .is_some_and(|s| s.starts_with("ai_autofill:"))
        );
    }

    let (alias_status, alias_body) = h
        .request_json(Method::GET, &status_uri, &admin_cookie, None, None)
        .await;
    assert_eq!(alias_status, StatusCode::OK);
    assert_eq!(alias_body["total"], 2);

    // -------------------------------------------------------------------------
    // 5. Repeat run on unchanged inputs -> SHA-256 dedup, ZERO model calls
    // -------------------------------------------------------------------------
    let (run2_status, run2_body) = h
        .request_json(
            Method::POST,
            &run_uri,
            &admin_cookie,
            Some(&admin_csrf),
            Some(json!({})),
        )
        .await;
    assert_eq!(run2_status, StatusCode::OK, "run2_body={run2_body}");
    assert_eq!(run2_body["run"]["model_calls_made"], 0);
    assert_eq!(run2_body["run"]["skipped_dedup_count"], 2);

    // -------------------------------------------------------------------------
    // 6. Manual override protection: human value MUST NOT be overwritten
    // -------------------------------------------------------------------------
    let mut manual_val = Map::new();
    manual_val.insert(ai_score_f.clone(), json!(99));
    h.services
        .tables
        .update_record(
            &puid,
            &tuid,
            &rec1.record_uid,
            manual_val,
            Some(2),
            None,
            None,
            &admin_uid,
        )
        .await
        .expect("human override rec1 score to 99");

    let (run3_status, run3_body) = h
        .request_json(
            Method::POST,
            &run_uri,
            &admin_cookie,
            Some(&admin_csrf),
            Some(json!({
                "record_uids": [&rec1.record_uid],
                "mode": "regenerate"
            })),
        )
        .await;
    assert_eq!(run3_status, StatusCode::OK, "run3_body={run3_body}");
    assert_eq!(run3_body["run"]["model_calls_made"], 0);
    assert_eq!(run3_body["run"]["skipped_manual_count"], 1);

    let recs_now = h
        .services
        .tables
        .list_records(&puid, &tuid, None, None, None, &admin_uid)
        .await
        .expect("list records");
    let r1_val = recs_now
        .records
        .iter()
        .find(|r| r.record_uid == rec1.record_uid)
        .expect("rec1")
        .values
        .get(&ai_score_f)
        .cloned();
    assert_eq!(r1_val, Some(json!(99)));

    // -------------------------------------------------------------------------
    // 7. Strict output-type validation: invalid output NEVER written to tbl_records
    // -------------------------------------------------------------------------
    let r2_before = recs_now
        .records
        .iter()
        .find(|r| r.record_uid == rec2.record_uid)
        .expect("rec2")
        .values
        .get(&ai_score_f)
        .cloned();
    let mut bad_mock = Map::new();
    bad_mock.insert(rec2.record_uid.clone(), json!("not-an-integer"));
    let (run4_status, run4_body) = h
        .request_json(
            Method::POST,
            &run_uri,
            &admin_cookie,
            Some(&admin_csrf),
            Some(json!({
                "record_uids": [&rec2.record_uid],
                "mode": "regenerate",
                "mock_outputs": bad_mock
            })),
        )
        .await;
    assert_eq!(run4_status, StatusCode::OK, "run4_body={run4_body}");
    assert_eq!(run4_body["run"]["failed_count"], 1);
    assert_eq!(run4_body["run"]["succeeded_count"], 0);
    let r2_cell = &run4_body["run"]["cells"][0];
    assert_eq!(r2_cell["status"], "failed");
    assert!(
        r2_cell["failure_reason"]
            .as_str()
            .is_some_and(|s| !s.is_empty()),
        "expected non-empty failure_reason"
    );

    let recs_after_bad = h
        .services
        .tables
        .list_records(&puid, &tuid, None, None, None, &admin_uid)
        .await
        .expect("list records after bad output");
    let r2_after = recs_after_bad
        .records
        .iter()
        .find(|r| r.record_uid == rec2.record_uid)
        .expect("rec2")
        .values
        .get(&ai_score_f)
        .cloned();
    assert_eq!(
        r2_after, r2_before,
        "invalid output MUST NOT overwrite tbl_records"
    );

    // -------------------------------------------------------------------------
    // 8. Daily quota cap exceeded -> 429 AUTOFILL_QUOTA_EXCEEDED + blocked_quota
    // -------------------------------------------------------------------------
    // So far: 2 calls (run1) + 1 call (run4) = 3 calls used today; set limit to 3.
    let (tight_status, tight_body) = h
        .request_json(
            Method::PUT,
            &cfg_uri,
            &admin_cookie,
            Some(&admin_csrf),
            Some(json!({
                "input_field_uids": [&summary_f],
                "model_id": "gpt-4o-mini",
                "prompt_template": "Assign integer urgency score 1..100",
                "output_type": "integer",
                "output_constraints": { "min": 1, "max": 100 },
                "trigger_mode": "manual",
                "overwrite_scope": "empty_only",
                "protect_manual_values": true,
                "daily_call_limit": 3,
                "monthly_call_limit": 50,
                "enabled": true
            })),
        )
        .await;
    assert_eq!(tight_status, StatusCode::OK, "tight_body={tight_body}");

    let mut v3 = Map::new();
    v3.insert(summary_f.clone(), json!("New billing ticket"));
    let rec3 = h
        .services
        .tables
        .create_record(&puid, &tuid, v3, None, &admin_uid)
        .await
        .expect("create rec3");

    let (quota_status, quota_body) = h
        .request_json(
            Method::POST,
            &run_uri,
            &admin_cookie,
            Some(&admin_csrf),
            Some(json!({
                "record_uids": [&rec3.record_uid]
            })),
        )
        .await;
    assert_eq!(
        quota_status,
        StatusCode::TOO_MANY_REQUESTS,
        "quota_body={quota_body}"
    );
    assert_eq!(quota_body["code"], "AUTOFILL_QUOTA_EXCEEDED");
    assert_eq!(quota_body["error"]["code"], "AUTOFILL_QUOTA_EXCEEDED");
    assert_eq!(quota_body["daily_used"], 3);
    assert_eq!(quota_body["daily_limit"], 3);
    assert_eq!(quota_body["error"]["daily_used"], 3);
    assert_eq!(quota_body["error"]["daily_limit"], 3);

    let (final_states_status, final_states_body) = h
        .request_json(Method::GET, &states_uri, &admin_cookie, None, None)
        .await;
    assert_eq!(final_states_status, StatusCode::OK);
    assert_eq!(final_states_body["total"], 3);
    let r3_state = final_states_body["items"]
        .as_array()
        .expect("final items")
        .iter()
        .find(|s| s["record_uid"] == rec3.record_uid)
        .expect("rec3 state");
    assert_eq!(r3_state["status"], "blocked_quota");
    assert_eq!(r3_state["failure_reason"], "AUTOFILL_QUOTA_EXCEEDED");
}

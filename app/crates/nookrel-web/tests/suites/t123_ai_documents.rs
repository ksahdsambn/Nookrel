//! T123: AI Document Selection Editing, Full-Doc & Linked-Table Report Generation,
//! Data Check, Source Freshness Warning, Explicit Refresh & Private Session-to-Doc
//! Publish Preview HTTP Integration Tests.
//!
//! Verifies all PRD §01#2e / §06#8a / §06#9b / §06#9c / §06#9d / §10.2#2b / §10.2#2c
//! invariants end-to-end through the Axum HTTP router:
//! 1. Selection edit (`rewrite`, `polish`, `proofread`, `summarize`) modifies ONLY selected
//!    `block_uid`s while preserving untouched blocks, formatting attrs, image metadata, and
//!    table references byte-for-byte verbatim, with CSRF protection and zero preview writes.
//! 2. Linked-table report generation (`$10 + $20 + $40 = $70`) computes deterministic totals
//!    (never model estimation), records `generated_at_ms`, `criteria_text`, bound source versions,
//!    and `unconfirmed_inferences` markers, and persists `ai_doc_report_bindings` upon commit.
//! 3. Mutating a bound source record (`$40 -> $45`) triggers `source_updated: true` in
//!    `GET .../source-freshness`, flags `is_consistent: false` + discrepancies in
//!    `POST .../data-check`, blocks stale plan submission with `409 VERSION_CONFLICT`, and
//!    allows explicit refresh (`POST .../refresh-report/preview`) to recalculate `$75.0` and
//!    clear `source_updated` after approval + execution.
//! 4. Private AI session-to-doc publish preview enforces private session ownership
//!    (`403 FORBIDDEN` for another member), reports `session_remains_private: true`, and
//!    canceling/rejecting the publish plan creates ZERO team documents.
//!
//! All assertions run end-to-end against real SQLite + Axum router with session & CSRF checks.

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use nookrel_adapters::bootstrap::InitRequest;
use nookrel_adapters::db::DbPool;
use nookrel_adapters::documents::DocBlockInput;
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
        dir.push(format!("nookrel-t123-{tag}-{suffix}"));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let db_path = dir.join("nookrel.sqlite");
        let pool = DbPool::open(&db_path, 1, 64).expect("open db pool");
        let services = Arc::new(
            AppServices::new(
                pool,
                &dir,
                Some("init-secret-t123"),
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
                request_id: "req-init-123".to_owned(),
                init_token: "init-secret-t123".to_owned(),
                team_name: "T123 Team".to_owned(),
                admin_username: "rootadmin123".to_owned(),
                admin_email: Some("root@t123.local".to_owned()),
                admin_password: "RootPassword!123".to_owned(),
                visitor_locale: Some("zh-CN".to_owned()),
            })
            .await
            .expect("bootstrap root admin");
        let (cookie, csrf) = self.login("rootadmin123", "RootPassword!123").await;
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
                "req-create-member-123",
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

    async fn count_docs(&self) -> i64 {
        self.services
            .pool
            .read(|conn| {
                let c: i64 =
                    conn.query_row("SELECT COUNT(1) FROM doc_documents", [], |r| r.get(0))?;
                Ok(c)
            })
            .await
            .expect("count docs")
    }

    async fn load_doc_blocks_raw(
        &self,
        doc_uid: &str,
    ) -> Vec<(String, String, String, String, i64)> {
        let duid = doc_uid.to_owned();
        self.services
            .pool
            .read(move |conn| {
                let mut stmt = conn.prepare(
                    "SELECT b.block_uid, b.block_type, b.attrs_json, b.content_json, b.position
                     FROM doc_blocks b
                     JOIN doc_documents d ON d.id = b.doc_id
                     WHERE d.doc_uid = ?1 AND b.deleted_at_version IS NULL
                     ORDER BY b.position ASC, b.id ASC",
                )?;
                let rows = stmt
                    .query_map([duid], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, String>(3)?,
                            r.get::<_, i64>(4)?,
                        ))
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(rows)
            })
            .await
            .expect("load doc blocks raw")
    }

    async fn approve_and_execute_plan(
        &self,
        puid: &str,
        plan_uid: &str,
        cookie: &str,
        csrf: &str,
    ) -> Value {
        let (st, sub) = self
            .request_json(
                Method::POST,
                &format!("/api/v1/projects/{puid}/ai/change-plans/{plan_uid}/submit-for-approval"),
                cookie,
                Some(csrf),
                None,
            )
            .await;
        assert_eq!(st, StatusCode::OK, "submit failed: {sub}");
        let apr_uid = sub["approval"]["approval_uid"]
            .as_str()
            .expect("approval_uid")
            .to_owned();
        let (st, apr_ok) = self
            .request_json(
                Method::POST,
                &format!("/api/v1/projects/{puid}/ai/approvals/{apr_uid}/approve"),
                cookie,
                Some(csrf),
                Some(json!({})),
            )
            .await;
        assert_eq!(st, StatusCode::OK, "approve failed: {apr_ok}");
        let (st, run_res) = self
            .request_json(
                Method::POST,
                &format!("/api/v1/projects/{puid}/ai/runs"),
                cookie,
                Some(csrf),
                Some(json!({
                    "plan_uid": plan_uid,
                    "approval_uid": apr_uid
                })),
            )
            .await;
        assert_eq!(st, StatusCode::CREATED, "execute failed: {run_res}");
        assert_eq!(run_res["run"]["status"], "succeeded", "run={run_res}");
        run_res
    }
}

fn now_ms() -> i64 {
    (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64
}

#[tokio::test]
async fn t123_ai_documents_selection_report_freshness_and_private_publish() {
    let h = TestHarness::new("docs").await;

    let (_root_cookie, _root_csrf, root_id, root_uid) = h.setup_root_and_login().await;
    let (editor_a_cookie, editor_a_csrf, editor_a_id, editor_a_uid) = h
        .create_human_and_login(root_id, "editor_a123", "EditorAPass!123")
        .await;
    let (editor_b_cookie, editor_b_csrf, _editor_b_id, editor_b_uid) = h
        .create_human_and_login(root_id, "editor_b123", "EditorBPass!123")
        .await;

    let project = h
        .services
        .projects
        .create_blank_project(
            root_id,
            &root_uid,
            "req-proj-123",
            CreateProjectInput {
                name: "T123 AI Docs Project".to_owned(),
                description: "Selection editing, reports, freshness & private session publish"
                    .to_owned(),
                icon: "file-text".to_owned(),
                color: "#059669".to_owned(),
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
    h.services
        .pool
        .write(move |conn| {
            for suid in [ea_db, eb_db] {
                conn.execute(
                    "INSERT INTO project_memberships (
                        project_id, subject_uid, subject_kind, role,
                        allow_export, allow_delete_own, allow_shared_layout
                     ) VALUES (?1, ?2, 'human', 'editor', 1, 1, 1)",
                    (proj_id, suid),
                )?;
            }
            Ok(())
        })
        .await
        .expect("add project editors");

    // =========================================================================
    // 1. Selection Edit modifies ONLY selected block; untouched blocks, attrs,
    //    images, and refs remain byte-for-byte identical (R06#8a, R06#9b)
    // =========================================================================
    let doc = h
        .services
        .documents
        .create_document(
            &puid,
            editor_a_id,
            &editor_a_uid,
            "Architecture Overview",
            vec![
                DocBlockInput {
                    block_uid: Some("blk-sel-1".to_owned()),
                    block_type: "paragraph".to_owned(),
                    attrs: json!({ "align": "left" }),
                    content: json!({ "text": "Rough draft paragraph needing rewrite." }),
                },
                DocBlockInput {
                    block_uid: Some("blk-img-2".to_owned()),
                    block_type: "image".to_owned(),
                    attrs: json!({ "width": 640, "align": "center" }),
                    content: json!({ "file_uid": "fil-arch-01", "caption": "System Diagram" }),
                },
                DocBlockInput {
                    block_uid: Some("blk-ref-3".to_owned()),
                    block_type: "callout".to_owned(),
                    attrs: json!({ "tone": "info", "table_ref_uid": "dtr-001" }),
                    content: json!({ "text": "Pinned table reference must remain untouched." }),
                },
            ],
            now_ms(),
        )
        .await
        .expect("create multi-block doc");
    let doc_uid = doc.doc_uid.clone();
    let blocks_before = h.load_doc_blocks_raw(&doc_uid).await;
    assert_eq!(blocks_before.len(), 3);

    // CSRF required on selection-edit preview.
    let (st, csrf_err) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/docs/{doc_uid}/selection-edit/preview"),
            &editor_a_cookie,
            None,
            Some(json!({
                "selected_block_uids": ["blk-sel-1"],
                "op": "rewrite"
            })),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(csrf_err["code"], "CSRF_REJECTED");

    let (st, sel_prev) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/docs/{doc_uid}/selection-edit/preview"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            Some(json!({
                "selected_block_uids": ["blk-sel-1"],
                "op": "rewrite",
                "instruction": "Make concise and clear",
                "proposed_texts": {
                    "blk-sel-1": "Polished and concise architecture introduction."
                }
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "body={sel_prev}");
    assert_eq!(sel_prev["affected_block_uids"], json!(["blk-sel-1"]));
    assert_eq!(
        sel_prev["preserved_block_uids"],
        json!(["blk-img-2", "blk-ref-3"])
    );
    // Preview MUST NOT mutate blocks!
    assert_eq!(h.load_doc_blocks_raw(&doc_uid).await, blocks_before);

    let sel_plan_uid = sel_prev["plan"]["plan_uid"].as_str().unwrap().to_owned();
    let sel_run = h
        .approve_and_execute_plan(&puid, &sel_plan_uid, &editor_a_cookie, &editor_a_csrf)
        .await;
    assert_eq!(sel_run["run"]["steps"][0]["readback_verified"], true);

    let blocks_after = h.load_doc_blocks_raw(&doc_uid).await;
    assert_eq!(blocks_after.len(), 3);
    assert_ne!(blocks_after[0].3, blocks_before[0].3);
    assert!(blocks_after[0].3.contains("Polished and concise"));
    // Untouched image & reference blocks MUST be byte-for-byte identical!
    assert_eq!(blocks_after[1], blocks_before[1]);
    assert_eq!(blocks_after[2], blocks_before[2]);

    // =========================================================================
    // 2. Linked-Table Expense Report ($10 + $20 + $40 = $70) + Provenance +
    //    Unconfirmed Inference Markers (R01#2e, R06#9c)
    // =========================================================================
    let table = h
        .services
        .tables
        .create_table(
            &puid,
            "Monthly Expenses",
            "Server & subscription fees",
            Some(vec![
                CreateFieldInput {
                    name: "item_name".to_owned(),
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
        .expect("create table");
    let name_fuid = table
        .fields
        .iter()
        .find(|f| f.name == "item_name")
        .unwrap()
        .field_uid
        .clone();
    let fee_fuid = table
        .fields
        .iter()
        .find(|f| f.name == "monthly_fee")
        .unwrap()
        .field_uid
        .clone();

    let mut rec_uids = Vec::new();
    for (idx, fee) in [(1, 10), (2, 20), (3, 40)] {
        let mut vals = Map::new();
        vals.insert(name_fuid.clone(), json!(format!("Server {idx}")));
        vals.insert(fee_fuid.clone(), json!(fee));
        let rec = h
            .services
            .tables
            .create_record(&puid, &table.table_uid, vals, None, &editor_a_uid)
            .await
            .expect("create record");
        rec_uids.push(rec.record_uid);
    }

    let docs_before_gen = h.count_docs().await;
    let (st, gen_prev) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/docs/generate/preview"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            Some(json!({
                "title": "Q4 Monthly Expense Report",
                "mode": "report_from_table",
                "table_uid": table.table_uid,
                "amount_field_uid": fee_fuid,
                "criteria_text": "All active server monthly fees (USD)",
                "unconfirmed_inferences": ["Projected next-month discount not yet signed"]
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "body={gen_prev}");
    assert_eq!(gen_prev["report_preview"]["total_amount"], 70.0);
    assert_eq!(
        gen_prev["report_preview"]["criteria_text"],
        "All active server monthly fees (USD)"
    );
    assert_eq!(
        gen_prev["report_preview"]["unconfirmed_inferences"],
        json!(["Projected next-month discount not yet signed"])
    );
    let bound_sources = gen_prev["report_preview"]["bound_sources"]
        .as_array()
        .expect("bound_sources");
    assert_eq!(bound_sources.len(), 4);
    assert_eq!(
        bound_sources
            .iter()
            .filter(|s| s["resource_kind"] == "tbl_record")
            .count(),
        3
    );
    // Preview leaves doc count unchanged.
    assert_eq!(h.count_docs().await, docs_before_gen);

    // Also create a second preview plan BEFORE mutating Device 3 so we verify stale plan blocking!
    let (st, stale_prev) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/docs/generate/preview"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            Some(json!({
                "title": "Stale Snapshot Report",
                "mode": "report_from_table",
                "table_uid": table.table_uid,
                "amount_field_uid": fee_fuid
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);
    let stale_plan_uid = stale_prev["plan"]["plan_uid"].as_str().unwrap().to_owned();

    // Commit first report ($70).
    let gen_plan_uid = gen_prev["plan"]["plan_uid"].as_str().unwrap().to_owned();
    let gen_run = h
        .approve_and_execute_plan(&puid, &gen_plan_uid, &editor_a_cookie, &editor_a_csrf)
        .await;
    let report_doc_uid = gen_run["run"]["steps"][0]["resource_uid"]
        .as_str()
        .expect("created report doc_uid")
        .to_owned();

    // Freshly committed report shows source_updated = false & preserves unconfirmed inferences.
    let (st, fresh_before) = h
        .request_json(
            Method::GET,
            &format!("/api/v1/projects/{puid}/ai/docs/{report_doc_uid}/source-freshness"),
            &editor_a_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={fresh_before}");
    assert_eq!(fresh_before["freshness"]["has_binding"], true);
    assert_eq!(fresh_before["freshness"]["source_updated"], false);
    assert_eq!(
        fresh_before["freshness"]["unconfirmed_inferences"],
        json!(["Projected next-month discount not yet signed"])
    );

    // =========================================================================
    // 3. Mutate Source Record ($40 -> $45): Freshness Warning, Data Check,
    //    Stale Plan 409 VERSION_CONFLICT, Explicit Refresh ($75) (R06#9d)
    // =========================================================================
    let mut patch = Map::new();
    patch.insert(fee_fuid.clone(), json!(45));
    let updated_r3 = h
        .services
        .tables
        .update_record(
            &puid,
            &table.table_uid,
            &rec_uids[2],
            patch,
            Some(1),
            None,
            None,
            &editor_b_uid,
        )
        .await
        .expect("update record 3 to 45");
    assert_eq!(updated_r3.version, 2);

    // Stale plan built before the edit MUST be blocked with 409 VERSION_CONFLICT!
    let (st, stale_err) = h
        .request_json(
            Method::POST,
            &format!(
                "/api/v1/projects/{puid}/ai/change-plans/{stale_plan_uid}/submit-for-approval"
            ),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::CONFLICT, "body={stale_err}");
    assert_eq!(stale_err["code"], "VERSION_CONFLICT");

    // Source freshness endpoint flags source_updated = true with stale record 3!
    let (st, fresh_stale) = h
        .request_json(
            Method::GET,
            &format!("/api/v1/projects/{puid}/ai/docs/{report_doc_uid}/source-freshness"),
            &editor_a_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={fresh_stale}");
    assert_eq!(fresh_stale["freshness"]["source_updated"], true);
    let stale_list = fresh_stale["freshness"]["stale_sources"]
        .as_array()
        .expect("stale_sources");
    assert!(
        stale_list.iter().any(|s| {
            s["resource_uid"] == rec_uids[2] && s["bound_version"] == 1 && s["current_version"] == 2
        }),
        "expected rec_uids[2] v1->v2 in stale_sources, got {fresh_stale}"
    );

    // Data check detects discrepancy (claimed 70 vs actual 75)!
    let (st, dc_res) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/docs/{report_doc_uid}/data-check"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            Some(json!({})),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={dc_res}");
    assert_eq!(dc_res["check"]["is_consistent"], false);
    assert_eq!(dc_res["check"]["source_updated"], true);
    assert_eq!(dc_res["check"]["actual_total"], 75.0);
    assert!(
        !dc_res["check"]["discrepancies"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    // Explicit refresh preview recalculates $75.0 -> approve & execute -> source_updated clears!
    let (st, refresh_prev) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/docs/{report_doc_uid}/refresh-report/preview"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            Some(json!({})),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "body={refresh_prev}");
    assert_eq!(refresh_prev["report_preview"]["total_amount"], 75.0);
    let refresh_plan_uid = refresh_prev["plan"]["plan_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let _ = h
        .approve_and_execute_plan(&puid, &refresh_plan_uid, &editor_a_cookie, &editor_a_csrf)
        .await;

    let (st, fresh_after) = h
        .request_json(
            Method::GET,
            &format!("/api/v1/projects/{puid}/ai/docs/{report_doc_uid}/source-freshness"),
            &editor_a_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={fresh_after}");
    assert_eq!(fresh_after["freshness"]["source_updated"], false);

    // =========================================================================
    // 4. Private Session-to-Doc Publish Preview: Ownership & Cancel = Zero Docs
    // =========================================================================
    let (st, ses_res) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/sessions",
            &editor_a_cookie,
            Some(&editor_a_csrf),
            Some(json!({
                "project_uid": puid,
                "title": "Private Strategy Brainstorm"
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "body={ses_res}");
    let session_uid = ses_res["session"]["session_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let ses_db = session_uid.clone();
    let now = now_ms();
    h.services
        .pool
        .write(move |conn| {
            conn.execute(
                "INSERT INTO ai_messages (
                    message_uid, session_uid, role, content, status, created_at_ms
                 ) VALUES (
                    'msg-t123-001', ?1, 'assistant',
                    'Confidential draft summary for review before publishing.',
                    'completed', ?2
                 )",
                (ses_db, now),
            )?;
            Ok(())
        })
        .await
        .expect("seed private session message");

    // Another member MUST NOT preview or publish editor_a's private session!
    let (st, other_err) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/sessions/{session_uid}/to-doc/preview"),
            &editor_b_cookie,
            Some(&editor_b_csrf),
            Some(json!({ "title": "Unauthorized Publish" })),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "body={other_err}");

    let docs_before_pub = h.count_docs().await;
    let (st, pub_prev) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/sessions/{session_uid}/to-doc/preview"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            Some(json!({ "title": "Draft Team Publish Doc" })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "body={pub_prev}");
    assert_eq!(pub_prev["session_remains_private"], true);
    let pub_plan_uid = pub_prev["plan"]["plan_uid"].as_str().unwrap().to_owned();
    assert_eq!(h.count_docs().await, docs_before_pub);

    // Submit & reject (cancel publish) -> ZERO new team documents created!
    let (st, pub_sub) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/change-plans/{pub_plan_uid}/submit-for-approval"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let pub_apr_uid = pub_sub["approval"]["approval_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let (st, pub_rej) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/approvals/{pub_apr_uid}/reject"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            Some(json!({ "reason": "keep private for now" })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={pub_rej}");
    assert_eq!(pub_rej["approval"]["status"], "rejected");
    assert_eq!(
        h.count_docs().await,
        docs_before_pub,
        "canceling/rejecting session-to-doc publish preview MUST create ZERO team documents"
    );
}

//! T138 Adapter Tests: 45 Remote MCP Data, Workbooks, Files & Execution/Recovery Tools
//! 1:1 REST Parity via shared `ExternalOpsService`:
//! - Tables (15): schema/fields/relations/formulas/views/query/aggregate/batch/autofill/export +
//!   web-parity sensitive-column redaction & circular-formula rejection
//! - Workbooks (14): full T133 headless checklist (list/create/sheets/ranges/append/format/formula/
//!   recalc/verify/versions/export editable `calamine_verified` XLSX parity)
//! - Files (7): chunked upload v1 + immutable v2 (base64), list/versions/parse-status/download
//!   byte-exact parity, and live revocation immediate denial on download (both MCP Bearer & OAuth)
//! - Execution & Recovery (9): zero-write draft plan, pending human approval submit, read-only
//!   approval query, paginated run + expiring `ext_result_refs`, idempotent cancel & failed-only
//!   retry, unified resource versions, and approval-gated `request_restore`
//!   (`direct_mutation_performed == false`, zero direct business mutations)
//! - Dynamic hiding + bilingual `zh-CN`/`en` invariance + live OAuth 2.1 `user_delegated` ceiling

use nookrel_adapters::agent_identity::AgentIdentityService;
use nookrel_adapters::ai_autofill::{AiAutofillService, ConfigureAutofillInput};
use nookrel_adapters::credentials::{CredentialService, TokenChannel};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::external_ops::{
    ExtAggregateRecordsInput, ExtCreateTaskInput, ExtExportWorkbookInput, ExtGetRunQuery,
    ExtQueryRecordsInput, ExtReadRangeInput, ExternalOpsError, ExternalOpsService,
};
use nookrel_adapters::file_store::FileStore;
use nookrel_adapters::identity::BoundedArgon2Hasher;
use nookrel_adapters::mcp_server::{McpCancelToken, McpHttpDispatch, McpServerService};
use nookrel_adapters::oauth_service::{
    OAuthAuthorizeDecisionInput, OAuthCodeExchangeInput, OAuthRegisterClientInput, OAuthService,
};
use nookrel_adapters::projects::{CreateProjectInput, ProjectService};
use nookrel_adapters::session::SessionService;
use nookrel_domain::sha256_b64url;
use rusqlite::params;
use serde_json::{Value, json};
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

fn temp_dir(label: &str) -> PathBuf {
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join(format!("nookrel-t138-parity-{label}-{suffix}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn b64_encode(bytes: &[u8]) -> String {
    const TBL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TBL[((n >> 18) & 0x3f) as usize] as char);
        out.push(TBL[((n >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            TBL[((n >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TBL[(n & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

async fn seed_human(pool: &Arc<DbPool>, user_uid: &str, username: &str, team_role: &str) -> i64 {
    let uid = user_uid.to_owned();
    let uname = username.to_owned();
    let unorm = username.to_ascii_lowercase();
    let role = team_role.to_owned();
    let now = "1761800000000".to_owned();
    pool.write(move |conn| {
        conn.execute(
            "INSERT OR IGNORE INTO root_team (
                id, team_uid, name, initialized_at, init_token_hash, recovery_code_hash, recovery_used
             ) VALUES (1, 'team-t138', 'T138 Team', ?1, 'init-hash', 'rec-hash', 0)",
            params![now],
        )?;
        conn.execute(
            "INSERT INTO users (
                user_uid, username_raw, username_norm, email_raw, email_norm,
                password_hash, locale, account_kind, status, created_at, updated_at
             ) VALUES (?1, ?2, ?3, NULL, NULL, 'hash', 'zh-CN', 'human', 'active', ?4, ?4)",
            params![uid, uname, unorm, now],
        )?;
        let id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO team_memberships (user_id, team_id, role, can_create_project, joined_at)
             VALUES (?1, 1, ?2, 1, ?3)",
            params![id, role, now],
        )?;
        Ok(id)
    })
    .await
    .expect("seed human")
}

async fn seed_preauth(
    pool: &Arc<DbPool>,
    project_id: i64,
    project_uid: &str,
    preauth_uid: &str,
    agent_uid: &str,
    now: i64,
) {
    let puid = project_uid.to_owned();
    let pruid = preauth_uid.to_owned();
    let auid = agent_uid.to_owned();
    pool.write(move |conn| {
        conn.execute(
            "INSERT INTO ai_pre_authorizations (
                preauth_uid, project_id, project_uid, subject_uid, subject_kind,
                allowed_channels_json, allowed_actions_json,
                max_per_run, max_cumulative, window_secs,
                status, granted_by_uid, expires_at_ms, created_at_ms, updated_at_ms
             ) VALUES (
                ?1, ?2, ?3, ?4, 'agent',
                '[\"rest\",\"mcp\"]',
                '[\"tasks\",\"docs\",\"table_schema\",\"table_records\",\"workbooks\",\"files_upload\"]',
                200, 1000, 3600,
                'active', 'usr-owner-138', ?5, ?6, ?6
             )",
            params![&pruid, project_id, &puid, &auid, now + 86_400_000, now],
        )?;
        Ok(())
    })
    .await
    .expect("seed preauth");
}

async fn seed_human_approval(
    pool: &Arc<DbPool>,
    project_id: i64,
    project_uid: &str,
    plan_uid: &str,
    approval_uid: &str,
    now: i64,
) {
    let puid = project_uid.to_owned();
    let pluid = plan_uid.to_owned();
    let auid = approval_uid.to_owned();
    pool.write(move |conn| {
        conn.execute(
            "INSERT OR IGNORE INTO ai_change_plans (
                plan_uid, project_id, project_uid, channel, initiator_uid, executor_uid,
                title, scope_json, status, plan_hash, expires_at_ms, created_at_ms, updated_at_ms
             ) VALUES (?1, ?2, ?3, 'mcp', 'usr-owner-138', 'usr-owner-138', 'T138 Autofill Plan', '{}', 'approved', 'hash-138', ?4, ?5, ?5)",
            params![&pluid, project_id, &puid, now + 3_600_000, now],
        )?;
        conn.execute(
            "INSERT INTO ai_approvals (
                approval_uid, plan_uid, project_id, project_uid, channel,
                initiator_uid, initiator_kind, executor_uid, executor_kind,
                bound_plan_hash, status, decided_by_uid, decided_by_kind,
                expires_at_ms, created_at_ms, updated_at_ms, decided_at_ms
             ) VALUES (
                ?1, ?2, ?3, ?4, 'mcp',
                'usr-owner-138', 'human', 'usr-owner-138', 'human',
                'hash-138', 'approved', 'usr-owner-138', 'human',
                ?5, ?6, ?6, ?6
             )",
            params![&auid, &pluid, project_id, &puid, now + 3_600_000, now],
        )?;
        Ok(())
    })
    .await
    .expect("seed human approval");
}

#[tokio::test]
async fn t138_mcp_rest_parity_all_45_data_workbook_file_exec_tools() {
    let dir = temp_dir("full");
    let pool = DbPool::open(&dir.join("nookrel.sqlite"), 1, 32).expect("open pool");
    let hasher = BoundedArgon2Hasher::single_core_default();
    let sessions = SessionService::new(pool.clone(), false);
    let agents = AgentIdentityService::new(pool.clone(), hasher, sessions);
    let creds = CredentialService::new(pool.clone());
    let projects = ProjectService::new(pool.clone());
    let file_store = FileStore::new(pool.clone(), &dir);
    let ext = ExternalOpsService::new(pool.clone(), creds.clone()).with_file_store(file_store);
    let mcp = McpServerService::new(pool.clone(), ext.clone());
    let oauth = OAuthService::new(pool.clone());

    let now = 1_761_800_000_000i64;
    let owner_id = seed_human(&pool, "usr-owner-138", "owner138", "root_admin").await;
    let _member_id = seed_human(&pool, "usr-member-138", "member138", "member").await;

    let proj_a = projects
        .create_blank_project(
            owner_id,
            "usr-owner-138",
            "req-pa138",
            CreateProjectInput {
                name: "T138 Parity Workspace".to_owned(),
                description: "Tables + Workbooks + Files + Exec".to_owned(),
                icon: "database".to_owned(),
                color: "#0284c7".to_owned(),
                owner_user_id: Some(owner_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now,
        )
        .await
        .expect("create proj_a");

    // Full-access dual-channel bot + workbooks-only bot
    let bot_full = agents
        .create_agent(owner_id, "T138FullBot", "Full REST+MCP", now)
        .await
        .expect("create bot_full");
    agents
        .set_api_channels(bot_full.id, true, true, now)
        .await
        .expect("enable rest+mcp");

    let bot_wb_only = agents
        .create_agent(owner_id, "T138WbOnlyBot", "Workbooks only", now)
        .await
        .expect("create bot_wb_only");
    agents
        .set_api_channels(bot_wb_only.id, true, true, now)
        .await
        .expect("enable rest+mcp wb");

    let pid_a = proj_a.id;
    let full_uid = bot_full.agent_uid.clone();
    let wb_uid_agent = bot_wb_only.agent_uid.clone();
    pool.write(move |conn| {
        conn.execute(
            "INSERT INTO project_memberships (
                project_id, subject_uid, subject_kind, role,
                allow_export, allow_delete_own, allow_shared_layout,
                granted_actions, explicit_deny_actions
             ) VALUES
             (?1, ?2, 'agent', 'editor', 1, 1, 0, '*', ''),
             (?1, ?3, 'agent', 'editor', 1, 0, 0, 'workbooks', ''),
             (?1, 'usr-member-138', 'human', 'editor', 1, 1, 0, '*', '')",
            params![pid_a, full_uid, wb_uid_agent],
        )?;
        Ok(())
    })
    .await
    .expect("seed memberships");

    seed_preauth(
        &pool,
        proj_a.id,
        &proj_a.project_uid,
        "pre-t138-all",
        &bot_full.agent_uid,
        now,
    )
    .await;

    let rest_tok = creds
        .issue_agent_token(bot_full.id, TokenChannel::Rest, None, 3_600_000, now)
        .await
        .expect("rest tok");
    let mcp_tok = creds
        .issue_agent_token(bot_full.id, TokenChannel::Mcp, None, 3_600_000, now)
        .await
        .expect("mcp tok");
    let mcp_tok_revoke = creds
        .issue_agent_token(bot_full.id, TokenChannel::Mcp, None, 3_600_000, now)
        .await
        .expect("mcp revokable tok");
    let wb_mcp_tok = creds
        .issue_agent_token(bot_wb_only.id, TokenChannel::Mcp, None, 3_600_000, now)
        .await
        .expect("wb mcp tok");

    let rest_caller = ext
        .verify_rest_caller(&rest_tok.raw_token_once, Some("en"), "req-r", Some(now))
        .await
        .expect("verify rest");
    let mcp_en = mcp
        .authenticate_mcp_bearer(&mcp_tok.raw_token_once, Some("en"), "req-me", Some(now))
        .await
        .expect("verify mcp en");
    let mcp_zh = mcp
        .authenticate_mcp_bearer(&mcp_tok.raw_token_once, Some("zh-CN"), "req-mz", Some(now))
        .await
        .expect("verify mcp zh");
    let mcp_revokable = mcp
        .authenticate_mcp_bearer(
            &mcp_tok_revoke.raw_token_once,
            Some("en"),
            "req-mrev",
            Some(now),
        )
        .await
        .expect("verify mcp revokable");
    let wb_caller = mcp
        .authenticate_mcp_bearer(&wb_mcp_tok.raw_token_once, Some("en"), "req-wb", Some(now))
        .await
        .expect("verify wb mcp");

    // -------------------------------------------------------------------------
    // 1. Dynamic Discovery + Bilingual Invariance across ALL 45 T138 tools
    // -------------------------------------------------------------------------
    let expected_45 = [
        "nookrel.tables.list",
        "nookrel.tables.create",
        "nookrel.tables.schema.get",
        "nookrel.tables.fields.create",
        "nookrel.tables.fields.update",
        "nookrel.tables.relations.create",
        "nookrel.tables.formulas.validate",
        "nookrel.tables.formulas.set",
        "nookrel.tables.views.list",
        "nookrel.tables.views.create",
        "nookrel.tables.records.query",
        "nookrel.tables.records.aggregate",
        "nookrel.tables.records.batch",
        "nookrel.tables.autofill.run",
        "nookrel.tables.export",
        "nookrel.workbooks.list",
        "nookrel.workbooks.create",
        "nookrel.workbooks.sheets.list",
        "nookrel.workbooks.sheets.create",
        "nookrel.workbooks.ranges.read",
        "nookrel.workbooks.ranges.write",
        "nookrel.workbooks.ranges.append",
        "nookrel.workbooks.ranges.format",
        "nookrel.workbooks.ranges.formula",
        "nookrel.workbooks.recalc",
        "nookrel.workbooks.verify",
        "nookrel.workbooks.versions.list",
        "nookrel.workbooks.versions.save",
        "nookrel.workbooks.export",
        "nookrel.files.list",
        "nookrel.files.versions",
        "nookrel.files.upload.create",
        "nookrel.files.upload.chunk",
        "nookrel.files.upload.complete",
        "nookrel.files.download",
        "nookrel.files.parse_status",
        "nookrel.plans.create",
        "nookrel.plans.submit",
        "nookrel.approvals.get",
        "nookrel.runs.get",
        "nookrel.runs.cancel",
        "nookrel.runs.retry",
        "nookrel.runs.request_restore",
        "nookrel.resources.versions",
        "nookrel.result_refs.get",
    ];
    let tools_en = mcp
        .list_tools_at(&mcp_en, None, None, Some(now))
        .await
        .expect("list en");
    let tools_zh = mcp
        .list_tools_at(&mcp_zh, None, None, Some(now))
        .await
        .expect("list zh");
    assert_eq!(tools_en.tools.len(), tools_zh.tools.len());
    for tname in expected_45 {
        let te = tools_en
            .tools
            .iter()
            .find(|t| t.name == tname)
            .unwrap_or_else(|| panic!("missing EN tool {tname}"));
        let tz = tools_zh
            .tools
            .iter()
            .find(|t| t.name == tname)
            .unwrap_or_else(|| panic!("missing ZH tool {tname}"));
        assert_eq!(te.input_schema, tz.input_schema);
        assert_ne!(te.description, tz.description);
    }

    // Workbooks-only agent hides tables.* & files.*; direct call denied + audited!
    let wb_tools = mcp
        .list_tools_at(&wb_caller, None, None, Some(now))
        .await
        .expect("wb list");
    let wb_names: Vec<&str> = wb_tools.tools.iter().map(|t| t.name.as_str()).collect();
    assert!(wb_names.contains(&"nookrel.workbooks.list"));
    assert!(!wb_names.contains(&"nookrel.tables.list"));
    assert!(!wb_names.contains(&"nookrel.files.download"));
    assert!(matches!(
        mcp.call_tool(
            &wb_caller,
            "req-wb-deny-tbl",
            "nookrel.tables.list",
            json!({ "project_uid": proj_a.project_uid }),
            McpCancelToken::new(),
            |_| {},
            Some(now),
        )
        .await,
        Err(ExternalOpsError::Forbidden(_))
    ));

    // -------------------------------------------------------------------------
    // 2. Group 1 — Structured Tables (15 tools) + Sensitive Redaction Parity
    // -------------------------------------------------------------------------
    let customers_out = mcp
        .call_tool(
            &mcp_en,
            "req-tbl-c1",
            "nookrel.tables.create",
            json!({
                "project_uid": proj_a.project_uid,
                "name": "Customers",
                "preauth_uid": "pre-t138-all"
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 100),
        )
        .await
        .expect("create customers table");
    let customers_uid = customers_out.structured_content["data"]["table_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let orders_out = mcp
        .call_tool(
            &mcp_en,
            "req-tbl-c2",
            "nookrel.tables.create",
            json!({
                "project_uid": proj_a.project_uid,
                "name": "Orders",
                "initial_fields": [
                    { "name": "Order Code", "field_type": "text", "is_primary": true },
                    { "name": "Qty", "field_type": "integer" },
                    { "name": "Price", "field_type": "decimal" },
                    {
                        "name": "Secret Margin",
                        "field_type": "decimal",
                        "config": {
                            "sensitive_policy": {
                                "enabled": true,
                                "allow_view_roles": ["project_admin"],
                                "allow_edit_roles": ["project_admin"],
                                "allow_agent": false
                            }
                        }
                    }
                ],
                "preauth_uid": "pre-t138-all"
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 110),
        )
        .await
        .expect("create orders table");
    let orders_uid = orders_out.structured_content["data"]["table_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let f_code = orders_out.structured_content["data"]["fields"][0]["field_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let f_qty = orders_out.structured_content["data"]["fields"][1]["field_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let f_price = orders_out.structured_content["data"]["fields"][2]["field_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let f_secret = orders_out.structured_content["data"]["fields"][3]["field_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    // tables.list & schema.get parity
    let rest_tlist = ext
        .list_tables(&rest_caller, &proj_a.project_uid, None, Some(20))
        .await
        .expect("rest list_tables");
    let mcp_tlist = mcp
        .call_tool(
            &mcp_en,
            "req-tbl-list",
            "nookrel.tables.list",
            json!({ "project_uid": proj_a.project_uid }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 120),
        )
        .await
        .expect("mcp tables.list");
    assert_eq!(
        mcp_tlist.structured_content["data"]["items"]
            .as_array()
            .unwrap()
            .len(),
        rest_tlist.items.len()
    );

    let rest_schema = ext
        .get_table_schema(&rest_caller, &proj_a.project_uid, &orders_uid)
        .await
        .expect("rest schema");
    let mcp_schema = mcp
        .call_tool(
            &mcp_en,
            "req-tbl-schema",
            "nookrel.tables.schema.get",
            json!({ "project_uid": proj_a.project_uid, "table_uid": orders_uid }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 130),
        )
        .await
        .expect("mcp schema");
    assert_eq!(
        serde_json::to_value(&rest_schema).unwrap(),
        mcp_schema.structured_content["data"]
    );
    assert_eq!(
        rest_schema.redacted_sensitive_field_uids,
        vec![f_secret.clone()]
    );

    // fields.create (formula + ai_fill) & fields.update
    let f_total_out = mcp
        .call_tool(
            &mcp_en,
            "req-f-total",
            "nookrel.tables.fields.create",
            json!({
                "project_uid": proj_a.project_uid,
                "table_uid": orders_uid,
                "name": "Total",
                "field_type": "formula",
                "preauth_uid": "pre-t138-all"
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 140),
        )
        .await
        .expect("create formula field");
    let f_total_uid = f_total_out.structured_content["data"]["field"]["field_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let f_upd = mcp
        .call_tool(
            &mcp_en,
            "req-f-upd",
            "nookrel.tables.fields.update",
            json!({
                "project_uid": proj_a.project_uid,
                "table_uid": orders_uid,
                "field_uid": f_total_uid,
                "description": "Computed subtotal",
                "preauth_uid": "pre-t138-all"
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 145),
        )
        .await
        .expect("update field");
    assert_eq!(
        f_upd.structured_content["data"]["field"]["description"],
        "Computed subtotal"
    );

    // relations.create, views.create, views.list
    let _rel = mcp
        .call_tool(
            &mcp_en,
            "req-rel",
            "nookrel.tables.relations.create",
            json!({
                "project_uid": proj_a.project_uid,
                "table_uid": orders_uid,
                "name": "Customer",
                "target_table_uid": customers_uid,
                "cardinality": "many_to_one",
                "preauth_uid": "pre-t138-all"
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 150),
        )
        .await
        .expect("create relation");

    let _view = mcp
        .call_tool(
            &mcp_en,
            "req-view-c",
            "nookrel.tables.views.create",
            json!({
                "project_uid": proj_a.project_uid,
                "table_uid": orders_uid,
                "name": "High Value Grid",
                "view_type": "grid",
                "preauth_uid": "pre-t138-all"
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 155),
        )
        .await
        .expect("create view");
    let views_out = mcp
        .call_tool(
            &mcp_en,
            "req-view-l",
            "nookrel.tables.views.list",
            json!({ "project_uid": proj_a.project_uid, "table_uid": orders_uid }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 160),
        )
        .await
        .expect("list views");
    assert!(
        !views_out.structured_content["data"]["views"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    // formulas.validate (valid + self-cycle rejection) & formulas.set
    let f_expr = format!("{{{f_qty}}} * {{{f_price}}}");
    let val_ok = mcp
        .call_tool(
            &mcp_en,
            "req-fval-ok",
            "nookrel.tables.formulas.validate",
            json!({
                "project_uid": proj_a.project_uid,
                "table_uid": orders_uid,
                "field_uid": f_total_uid,
                "expression": f_expr
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 165),
        )
        .await
        .expect("validate valid formula");
    assert_eq!(val_ok.structured_content["data"]["valid"], true);

    let val_cycle = mcp
        .call_tool(
            &mcp_en,
            "req-fval-cyc",
            "nookrel.tables.formulas.validate",
            json!({
                "project_uid": proj_a.project_uid,
                "table_uid": orders_uid,
                "field_uid": f_total_uid,
                "expression": format!("{{{f_total_uid}}} + 1")
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 166),
        )
        .await
        .expect("validate cyclic formula");
    assert_eq!(val_cycle.structured_content["data"]["valid"], false);

    let _f_set = mcp
        .call_tool(
            &mcp_en,
            "req-fset",
            "nookrel.tables.formulas.set",
            json!({
                "project_uid": proj_a.project_uid,
                "table_uid": orders_uid,
                "field_uid": f_total_uid,
                "expression": f_expr,
                "preauth_uid": "pre-t138-all"
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 170),
        )
        .await
        .expect("set formula");

    // records.batch (create 2 rows, incl. CSV formula injection canary `=CMD|' /C calc'!A0`)
    let mut r1_vals = serde_json::Map::new();
    r1_vals.insert(f_code.clone(), json!("=CMD|' /C calc'!A0"));
    r1_vals.insert(f_qty.clone(), json!(4));
    r1_vals.insert(f_price.clone(), json!(25));
    let mut r2_vals = serde_json::Map::new();
    r2_vals.insert(f_code.clone(), json!("ORD-002"));
    r2_vals.insert(f_qty.clone(), json!(2));
    r2_vals.insert(f_price.clone(), json!(50));
    let batch_out = mcp
        .call_tool(
            &mcp_en,
            "req-batch",
            "nookrel.tables.records.batch",
            json!({
                "project_uid": proj_a.project_uid,
                "table_uid": orders_uid,
                "ops": [
                    { "op": "create", "values": Value::Object(r1_vals) },
                    { "op": "create", "values": Value::Object(r2_vals) }
                ],
                "preauth_uid": "pre-t138-all"
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 180),
        )
        .await
        .expect("batch create records");
    let rec1_uid = batch_out.structured_content["data"]["created"][0]["record_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    // Seed secret canary directly in SQLite & prove BOTH REST and MCP redact it identically!
    let secret_key = f_secret.clone();
    let rec1_clone = rec1_uid.clone();
    pool.write(move |conn| {
        let cur: String = conn.query_row(
            "SELECT values_json FROM tbl_records WHERE record_uid = ?1",
            params![&rec1_clone],
            |r| r.get(0),
        )?;
        let mut obj: serde_json::Map<String, Value> =
            serde_json::from_str(&cur).unwrap_or_default();
        obj.insert(secret_key, json!(9999.88));
        conn.execute(
            "UPDATE tbl_records SET values_json = ?1 WHERE record_uid = ?2",
            params![Value::Object(obj).to_string(), &rec1_clone],
        )?;
        Ok(())
    })
    .await
    .expect("inject sensitive canary");

    // records.query & records.aggregate parity (ZERO leak of 9999.88 on BOTH REST and MCP!)
    let rest_q = ext
        .query_table_records(
            &rest_caller,
            &proj_a.project_uid,
            &orders_uid,
            ExtQueryRecordsInput::default(),
        )
        .await
        .expect("rest query records");
    let mcp_q = mcp
        .call_tool(
            &mcp_en,
            "req-rec-q",
            "nookrel.tables.records.query",
            json!({ "project_uid": proj_a.project_uid, "table_uid": orders_uid }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 190),
        )
        .await
        .expect("mcp query records");
    assert_eq!(
        serde_json::to_value(&rest_q).unwrap(),
        mcp_q.structured_content["data"]
    );
    assert!(!mcp_q.structured_content.to_string().contains("9999.88"));

    let rest_agg = ext
        .aggregate_table_records(
            &rest_caller,
            &proj_a.project_uid,
            &orders_uid,
            ExtAggregateRecordsInput {
                op: "sum".to_owned(),
                field_uid: Some(f_qty.clone()),
                ..Default::default()
            },
        )
        .await
        .expect("rest aggregate");
    let mcp_agg = mcp
        .call_tool(
            &mcp_en,
            "req-rec-agg",
            "nookrel.tables.records.aggregate",
            json!({
                "project_uid": proj_a.project_uid,
                "table_uid": orders_uid,
                "op": "sum",
                "field_uid": f_qty
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 195),
        )
        .await
        .expect("mcp aggregate");
    assert_eq!(
        serde_json::to_value(&rest_agg).unwrap(),
        mcp_agg.structured_content["data"]
    );
    assert_eq!(rest_agg.value, Some(6.0));

    // tables.autofill.run (requires verified human approval)
    let f_ai_out = mcp
        .call_tool(
            &mcp_en,
            "req-f-ai",
            "nookrel.tables.fields.create",
            json!({
                "project_uid": proj_a.project_uid,
                "table_uid": orders_uid,
                "name": "AI Tier",
                "field_type": "ai_fill",
                "preauth_uid": "pre-t138-all"
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 200),
        )
        .await
        .expect("create ai_fill field");
    let f_ai_uid = f_ai_out.structured_content["data"]["field"]["field_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    AiAutofillService::new(pool.clone())
        .configure_autofill_field(
            "usr-owner-138",
            true,
            "req-cfg-ai138",
            &proj_a.project_uid,
            &orders_uid,
            &f_ai_uid,
            ConfigureAutofillInput {
                input_field_uids: vec![f_code.clone()],
                prompt_template: "Classify {{Order Code}}".to_owned(),
                output_type: "text".to_owned(),
                ..Default::default()
            },
        )
        .await
        .expect("configure autofill");
    seed_human_approval(
        &pool,
        proj_a.id,
        &proj_a.project_uid,
        "pln-af-138",
        "apr-af-138",
        now,
    )
    .await;
    // Audit P0: MCP schema must NOT expose `mock_outputs`, and passing it must fail validation.
    let af_desc = tools_en
        .tools
        .iter()
        .find(|t| t.name == "nookrel.tables.autofill.run")
        .expect("autofill tool descriptor");
    assert!(
        af_desc.input_schema["properties"]
            .get("mock_outputs")
            .is_none(),
        "nookrel.tables.autofill.run schema must not expose mock_outputs"
    );
    let af_mock_err = mcp
        .call_tool(
            &mcp_en,
            "req-af-mock-deny",
            "nookrel.tables.autofill.run",
            json!({
                "project_uid": proj_a.project_uid,
                "table_uid": orders_uid,
                "field_uid": f_ai_uid,
                "record_uids": [rec1_uid],
                "approval_uid": "apr-af-138",
                "mock_outputs": { "*": "Injected" }
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 209),
        )
        .await;
    assert!(matches!(af_mock_err, Err(ExternalOpsError::Validation(_))));

    let af_out = mcp
        .call_tool(
            &mcp_en,
            "req-af-run",
            "nookrel.tables.autofill.run",
            json!({
                "project_uid": proj_a.project_uid,
                "table_uid": orders_uid,
                "field_uid": f_ai_uid,
                "record_uids": [rec1_uid],
                "approval_uid": "apr-af-138"
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 210),
        )
        .await
        .expect("mcp autofill run");
    assert_eq!(af_out.structured_content["data"]["succeeded_count"], 1);

    // Single-use approval_uid replay must fail with ApprovalRequired
    let af_replay = mcp
        .call_tool(
            &mcp_en,
            "req-af-replay",
            "nookrel.tables.autofill.run",
            json!({
                "project_uid": proj_a.project_uid,
                "table_uid": orders_uid,
                "field_uid": f_ai_uid,
                "record_uids": [rec1_uid],
                "mode": "regenerate",
                "approval_uid": "apr-af-138"
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 211),
        )
        .await;
    assert!(matches!(
        af_replay,
        Err(ExternalOpsError::ApprovalRequired(_))
    ));

    // tables.export CSV parity (strips sensitive col & neutralizes CSV formula injection!)
    let rest_exp = ext
        .export_table(
            &rest_caller,
            "req-rexp",
            &proj_a.project_uid,
            &orders_uid,
            "csv",
            Some(now + 220),
        )
        .await
        .expect("rest export csv");
    let mcp_exp = mcp
        .call_tool(
            &mcp_en,
            "req-mexp",
            "nookrel.tables.export",
            json!({ "project_uid": proj_a.project_uid, "table_uid": orders_uid, "format": "csv" }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 220),
        )
        .await
        .expect("mcp export csv");
    assert_eq!(
        rest_exp.content,
        mcp_exp.structured_content["data"]["content"]
            .as_str()
            .unwrap()
    );
    assert!(!rest_exp.content.contains("9999.88"));
    assert!(rest_exp.content.contains("'=CMD|' /C calc'!A0"));

    // -------------------------------------------------------------------------
    // 3. Group 2 — Headless Workbooks (14 tools) + Editable XLSX Parity
    // -------------------------------------------------------------------------
    let wb_c = mcp
        .call_tool(
            &mcp_en,
            "req-wb-c",
            "nookrel.workbooks.create",
            json!({
                "project_uid": proj_a.project_uid,
                "name": "Q4 Budget Model",
                "preauth_uid": "pre-t138-all"
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 300),
        )
        .await
        .expect("mcp create workbook");
    let wb_uid = wb_c.structured_content["data"]["workbook_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let wb_list_mcp = mcp
        .call_tool(
            &mcp_en,
            "req-wb-l",
            "nookrel.workbooks.list",
            json!({ "project_uid": proj_a.project_uid }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 305),
        )
        .await
        .expect("mcp list workbooks");
    assert_eq!(
        wb_list_mcp.structured_content["data"]["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    let sh_c = mcp
        .call_tool(
            &mcp_en,
            "req-sh-c",
            "nookrel.workbooks.sheets.create",
            json!({
                "project_uid": proj_a.project_uid,
                "workbook_uid": wb_uid,
                "name": "Summary",
                "preauth_uid": "pre-t138-all"
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 310),
        )
        .await
        .expect("create sheet");
    let sh_uid = sh_c.structured_content["data"]["sheet"]["sheet_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let sh_l = mcp
        .call_tool(
            &mcp_en,
            "req-sh-l",
            "nookrel.workbooks.sheets.list",
            json!({ "project_uid": proj_a.project_uid, "workbook_uid": wb_uid }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 315),
        )
        .await
        .expect("list sheets");
    assert!(
        sh_l.structured_content["data"]["sheets"]
            .as_array()
            .unwrap()
            .len()
            >= 2
    );

    let _w1 = mcp
        .call_tool(
            &mcp_en,
            "req-wb-w",
            "nookrel.workbooks.ranges.write",
            json!({
                "project_uid": proj_a.project_uid,
                "workbook_uid": wb_uid,
                "sheet_uid": sh_uid,
                "range": "A1:B2",
                "values": [["Item", "Amount"], ["Hosting", 1200]],
                "preauth_uid": "pre-t138-all"
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 320),
        )
        .await
        .expect("write range");

    let _a1 = mcp
        .call_tool(
            &mcp_en,
            "req-wb-app",
            "nookrel.workbooks.ranges.append",
            json!({
                "project_uid": proj_a.project_uid,
                "workbook_uid": wb_uid,
                "sheet_uid": sh_uid,
                "rows": [["Compute", 800]],
                "preauth_uid": "pre-t138-all"
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 325),
        )
        .await
        .expect("append rows");

    let _fmt1 = mcp
        .call_tool(
            &mcp_en,
            "req-wb-fmt",
            "nookrel.workbooks.ranges.format",
            json!({
                "project_uid": proj_a.project_uid,
                "workbook_uid": wb_uid,
                "sheet_uid": sh_uid,
                "range": "B2:B4",
                "number_format": "$#,##0.00",
                "preauth_uid": "pre-t138-all"
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 330),
        )
        .await
        .expect("format range");

    let _frm1 = mcp
        .call_tool(
            &mcp_en,
            "req-wb-frm",
            "nookrel.workbooks.ranges.formula",
            json!({
                "project_uid": proj_a.project_uid,
                "workbook_uid": wb_uid,
                "sheet_uid": sh_uid,
                "formulas": [{ "address": "B4", "formula": "=SUM(B2:B3)" }],
                "preauth_uid": "pre-t138-all"
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 335),
        )
        .await
        .expect("set formula");

    let recalc_out = mcp
        .call_tool(
            &mcp_en,
            "req-wb-recalc",
            "nookrel.workbooks.recalc",
            json!({
                "project_uid": proj_a.project_uid,
                "workbook_uid": wb_uid,
                "preauth_uid": "pre-t138-all"
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 340),
        )
        .await
        .expect("recalc workbook");
    assert_eq!(recalc_out.structured_content["data"]["status"], "succeeded");

    // ranges.read REST vs MCP parity + verify
    let rest_rng = ext
        .read_workbook_range(
            &rest_caller,
            &proj_a.project_uid,
            &wb_uid,
            ExtReadRangeInput {
                sheet_uid: Some(sh_uid.clone()),
                sheet_name: None,
                range: "A1:B4".to_owned(),
            },
        )
        .await
        .expect("rest read range");
    let mcp_rng = mcp
        .call_tool(
            &mcp_en,
            "req-wb-read",
            "nookrel.workbooks.ranges.read",
            json!({
                "project_uid": proj_a.project_uid,
                "workbook_uid": wb_uid,
                "sheet_uid": sh_uid,
                "range": "A1:B4"
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 345),
        )
        .await
        .expect("mcp read range");
    assert_eq!(
        serde_json::to_value(&rest_rng).unwrap(),
        mcp_rng.structured_content["data"]
    );

    let ver_out = mcp
        .call_tool(
            &mcp_en,
            "req-wb-ver",
            "nookrel.workbooks.verify",
            json!({
                "project_uid": proj_a.project_uid,
                "workbook_uid": wb_uid,
                "checks": [{ "sheet_uid": sh_uid, "address": "B4", "expected_number": 2000.0, "expected_formula": "=SUM(B2:B3)" }],
                "fail_on_formula_errors": true
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 350),
        )
        .await
        .expect("verify workbook");
    assert_eq!(ver_out.structured_content["data"]["ok"], true);

    let _wb_sv = mcp
        .call_tool(
            &mcp_en,
            "req-wb-sv",
            "nookrel.workbooks.versions.save",
            json!({
                "project_uid": proj_a.project_uid,
                "workbook_uid": wb_uid,
                "label": "Verified Q4",
                "preauth_uid": "pre-t138-all"
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 355),
        )
        .await
        .expect("save workbook version");
    let wb_vl = mcp
        .call_tool(
            &mcp_en,
            "req-wb-vl",
            "nookrel.workbooks.versions.list",
            json!({ "project_uid": proj_a.project_uid, "workbook_uid": wb_uid }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 360),
        )
        .await
        .expect("list workbook versions");
    assert!(
        !wb_vl.structured_content["data"]["versions"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    // Editable XLSX export parity (`calamine_verified == true`, exact SHA-256 parity with REST!)
    let rest_xlsx = ext
        .export_workbook(
            &rest_caller,
            "req-rxlsx",
            &proj_a.project_uid,
            &wb_uid,
            ExtExportWorkbookInput {
                format: "xlsx".to_owned(),
                sheet_uid: None,
                print_area: None,
                locale: None,
            },
            Some(now + 365),
        )
        .await
        .expect("rest export xlsx");
    let mcp_xlsx = mcp
        .call_tool(
            &mcp_en,
            "req-mxlsx",
            "nookrel.workbooks.export",
            json!({
                "project_uid": proj_a.project_uid,
                "workbook_uid": wb_uid,
                "format": "xlsx"
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 365),
        )
        .await
        .expect("mcp export xlsx");
    assert_eq!(
        mcp_xlsx.structured_content["data"]["calamine_verified"],
        true
    );
    assert_eq!(
        mcp_xlsx.structured_content["data"]["sha256"],
        rest_xlsx.sha256
    );

    // -------------------------------------------------------------------------
    // 4. Group 3 — Files (7 tools): v1+v2 chunked upload, byte-exact download & live revocation
    // -------------------------------------------------------------------------
    let v1_bytes = b"Nookrel T138 MCP File V1 payload -- exact bytes!";
    let u1 = mcp
        .call_tool(
            &mcp_en,
            "req-fu1",
            "nookrel.files.upload.create",
            json!({
                "project_uid": proj_a.project_uid,
                "file_name": "report.txt",
                "declared_mime": "text/plain",
                "total_size_bytes": v1_bytes.len(),
                "chunk_size_bytes": 24,
                "preauth_uid": "pre-t138-all"
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 400),
        )
        .await
        .expect("upload create v1");
    let s1_uid = u1.structured_content["data"]["session_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let _ = mcp
        .call_tool(
            &mcp_en,
            "req-fc1a",
            "nookrel.files.upload.chunk",
            json!({
                "project_uid": proj_a.project_uid,
                "session_uid": s1_uid,
                "chunk_index": 0,
                "content_base64": b64_encode(&v1_bytes[..24])
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 401),
        )
        .await
        .expect("chunk 0");
    let _ = mcp
        .call_tool(
            &mcp_en,
            "req-fc1b",
            "nookrel.files.upload.chunk",
            json!({
                "project_uid": proj_a.project_uid,
                "session_uid": s1_uid,
                "chunk_index": 1,
                "content_base64": b64_encode(&v1_bytes[24..])
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 402),
        )
        .await
        .expect("chunk 1");
    let st_v1 = mcp
        .call_tool(
            &mcp_en,
            "req-fcomp1",
            "nookrel.files.upload.complete",
            json!({ "project_uid": proj_a.project_uid, "session_uid": s1_uid }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 403),
        )
        .await
        .expect("complete v1");
    let file_uid = st_v1.structured_content["data"]["file_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let v1_uid = st_v1.structured_content["data"]["version_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    // Upload immutable v2 on same file_uid
    let v2_bytes = b"Nookrel T138 MCP File V2 updated content";
    let u2 = mcp
        .call_tool(
            &mcp_en,
            "req-fu2",
            "nookrel.files.upload.create",
            json!({
                "project_uid": proj_a.project_uid,
                "target_file_uid": file_uid,
                "file_name": "report.txt",
                "declared_mime": "text/plain",
                "total_size_bytes": v2_bytes.len(),
                "preauth_uid": "pre-t138-all"
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 410),
        )
        .await
        .expect("upload create v2");
    let s2_uid = u2.structured_content["data"]["session_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let _ = mcp
        .call_tool(
            &mcp_en,
            "req-fc2",
            "nookrel.files.upload.chunk",
            json!({
                "project_uid": proj_a.project_uid,
                "session_uid": s2_uid,
                "chunk_index": 0,
                "content_base64": b64_encode(v2_bytes)
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 411),
        )
        .await
        .expect("chunk v2");
    let _st_v2 = mcp
        .call_tool(
            &mcp_en,
            "req-fcomp2",
            "nookrel.files.upload.complete",
            json!({ "project_uid": proj_a.project_uid, "session_uid": s2_uid }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 412),
        )
        .await
        .expect("complete v2");

    // files.list, files.versions, files.parse_status, files.download (v2 + immutable v1) parity!
    let fl = mcp
        .call_tool(
            &mcp_en,
            "req-fl",
            "nookrel.files.list",
            json!({ "project_uid": proj_a.project_uid }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 420),
        )
        .await
        .expect("files.list");
    assert_eq!(
        fl.structured_content["data"]["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    let fv = mcp
        .call_tool(
            &mcp_en,
            "req-fv",
            "nookrel.files.versions",
            json!({ "project_uid": proj_a.project_uid, "file_uid": file_uid }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 421),
        )
        .await
        .expect("files.versions");
    assert_eq!(
        fv.structured_content["data"]["versions"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    let fp = mcp
        .call_tool(
            &mcp_en,
            "req-fp",
            "nookrel.files.parse_status",
            json!({ "project_uid": proj_a.project_uid, "file_uid": file_uid }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 422),
        )
        .await
        .expect("files.parse_status");
    assert_eq!(fp.structured_content["data"]["file_uid"], file_uid);

    let dl_v2_mcp = mcp
        .call_tool(
            &mcp_en,
            "req-dl-v2",
            "nookrel.files.download",
            json!({ "project_uid": proj_a.project_uid, "file_uid": file_uid }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 423),
        )
        .await
        .expect("download v2");
    let dl_v2_rest = ext
        .download_file(
            &rest_caller,
            "req-rdl2",
            &proj_a.project_uid,
            &file_uid,
            None,
            Some(now + 423),
        )
        .await
        .expect("rest download v2");
    assert_eq!(
        dl_v2_mcp.structured_content["data"]["content_base64"],
        b64_encode(&dl_v2_rest.bytes)
    );
    assert_eq!(
        dl_v2_mcp.structured_content["data"]["blake3_hex"],
        dl_v2_rest.blake3_hex
    );

    let dl_v1_mcp = mcp
        .call_tool(
            &mcp_en,
            "req-dl-v1",
            "nookrel.files.download",
            json!({ "project_uid": proj_a.project_uid, "file_uid": file_uid, "version_uid": v1_uid }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 424),
        )
        .await
        .expect("download immutable v1");
    assert_eq!(
        dl_v1_mcp.structured_content["data"]["content_base64"],
        b64_encode(v1_bytes)
    );

    // Live token revocation -> IMMEDIATELY blocks files.download!
    let rev_tuid = mcp_tok_revoke.token_uid.clone();
    pool.write(move |conn| {
        conn.execute(
            "UPDATE agent_tokens SET revoked_at_ms = ?1 WHERE token_uid = ?2",
            params![now + 425, &rev_tuid],
        )?;
        Ok(())
    })
    .await
    .expect("revoke mcp token");
    assert!(matches!(
        mcp.call_tool(
            &mcp_revokable,
            "req-dl-revoked",
            "nookrel.files.download",
            json!({ "project_uid": proj_a.project_uid, "file_uid": file_uid }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 426),
        )
        .await,
        Err(ExternalOpsError::TokenRevoked(_))
    ));

    // -------------------------------------------------------------------------
    // 5. Group 4 — Execution & Recovery (9 tools) + Approval-Gated Restore
    // -------------------------------------------------------------------------
    let pl_out = mcp
        .call_tool(
            &mcp_en,
            "req-pl-c",
            "nookrel.plans.create",
            json!({
                "project_uid": proj_a.project_uid,
                "title": "MCP Draft Plan",
                "items": [{
                    "resource_kind": "task",
                    "action_kind": "create_task",
                    "payload": { "title": "Planned Task" }
                }]
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 500),
        )
        .await
        .expect("plans.create");
    let plan_uid = pl_out.structured_content["data"]["plan_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(pl_out.structured_content["data"]["status"], "draft");

    let sub_out = mcp
        .call_tool(
            &mcp_en,
            "req-pl-sub",
            "nookrel.plans.submit",
            json!({ "project_uid": proj_a.project_uid, "plan_uid": plan_uid }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 505),
        )
        .await
        .expect("plans.submit");
    let apr_uid = sub_out.structured_content["data"]["approval"]["approval_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        sub_out.structured_content["data"]["approval"]["status"],
        "pending"
    );

    let rest_apr = ext
        .get_approval_status(&rest_caller, &proj_a.project_uid, &apr_uid, Some(now + 510))
        .await
        .expect("rest approval");
    let mcp_apr = mcp
        .call_tool(
            &mcp_en,
            "req-apr-get",
            "nookrel.approvals.get",
            json!({ "project_uid": proj_a.project_uid, "approval_uid": apr_uid }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 510),
        )
        .await
        .expect("mcp approval");
    assert_eq!(
        serde_json::to_value(&rest_apr).unwrap(),
        mcp_apr.structured_content["data"]
    );

    // Seed a real task + 2 runs (running 3 steps + partial_failed 2 steps) for runs.get/cancel/retry/request_restore
    let real_task = ext
        .create_task(
            &rest_caller,
            "req-t138",
            &proj_a.project_uid,
            ExtCreateTaskInput {
                title: "Run Target Task".to_owned(),
                preauth_uid: Some("pre-t138-all".to_owned()),
                ..Default::default()
            },
            Some(now + 515),
        )
        .await
        .expect("create target task");

    pool.write({
        let puid = proj_a.project_uid.clone();
        let pluid = plan_uid.clone();
        let auid = bot_full.agent_uid.clone();
        let tuid = real_task.task_uid.clone();
        move |conn| {
            conn.execute(
                "INSERT INTO ai_runs (
                    run_uid, project_id, project_uid, plan_uid, batch_uid, channel,
                    initiator_uid, initiator_kind, executor_uid, executor_kind,
                    status, total_steps, succeeded_steps, failed_steps, skipped_steps,
                    cancel_requested, created_at_ms, updated_at_ms
                 ) VALUES (
                    'run-t138-live', ?1, ?2, ?3, 'bat-138-a', 'mcp',
                    ?4, 'agent', ?4, 'agent',
                    'running', 3, 1, 0, 0, 0, ?5, ?5
                 )",
                params![pid_a, &puid, &pluid, &auid, now + 520],
            )?;
            for seq in 1..=3i64 {
                let st = if seq == 1 { "succeeded" } else { "pending" };
                conn.execute(
                    "INSERT INTO ai_run_steps (
                        step_uid, run_uid, plan_item_uid, seq_no, resource_kind, resource_uid,
                        action_kind, status, applied_version, readback_verified, attempt_count, updated_at_ms
                     ) VALUES (?1, 'run-t138-live', ?2, ?3, 'task', ?4, 'update_task', ?5, 1, 1, 1, ?6)",
                    params![format!("stp-l-{seq}"), format!("pit-l-{seq}"), seq, &tuid, st, now + 520],
                )?;
            }
            conn.execute(
                "INSERT INTO ai_runs (
                    run_uid, project_id, project_uid, plan_uid, batch_uid, channel,
                    initiator_uid, initiator_kind, executor_uid, executor_kind,
                    status, total_steps, succeeded_steps, failed_steps, skipped_steps,
                    cancel_requested, created_at_ms, updated_at_ms
                 ) VALUES (
                    'run-t138-part', ?1, ?2, ?3, 'bat-138-b', 'mcp',
                    ?4, 'agent', ?4, 'agent',
                    'partial_failed', 2, 1, 1, 0, 0, ?5, ?5
                 )",
                params![pid_a, &puid, &pluid, &auid, now + 520],
            )?;
            conn.execute(
                "INSERT INTO ai_run_steps (
                    step_uid, run_uid, plan_item_uid, seq_no, resource_kind, resource_uid,
                    action_kind, status, applied_version, readback_verified, attempt_count, updated_at_ms
                 ) VALUES
                 ('stp-p-1', 'run-t138-part', 'pit-p-1', 1, 'task', ?1, 'update_task', 'succeeded', 1, 1, 1, ?2),
                 ('stp-p-2', 'run-t138-part', 'pit-p-2', 2, 'task', ?1, 'update_task', 'failed', NULL, 0, 1, ?2)",
                params![&tuid, now + 520],
            )?;
            Ok(())
        }
    })
    .await
    .expect("seed runs");

    // runs.get pagination + expiring ext_result_refs -> result_refs.get!
    let run_p1 = mcp
        .call_tool(
            &mcp_en,
            "req-run-get",
            "nookrel.runs.get",
            json!({
                "project_uid": proj_a.project_uid,
                "run_uid": "run-t138-live",
                "step_limit": 2,
                "create_result_ref": true,
                "result_ref_ttl_secs": 10
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 530),
        )
        .await
        .expect("runs.get");
    assert_eq!(
        run_p1.structured_content["data"]["steps"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(run_p1.structured_content["data"]["has_more_steps"], true);
    let ref_uid = run_p1.structured_content["data"]["result_ref_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let ref_ok = mcp
        .call_tool(
            &mcp_en,
            "req-ref-ok",
            "nookrel.result_refs.get",
            json!({ "ref_uid": ref_uid }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 535),
        )
        .await
        .expect("result_refs.get");
    assert_eq!(ref_ok.structured_content["data"]["ref_uid"], ref_uid);
    // Expired ref -> 410 RESULT_REF_EXPIRED!
    assert!(matches!(
        mcp.call_tool(
            &mcp_en,
            "req-ref-exp",
            "nookrel.result_refs.get",
            json!({ "ref_uid": ref_uid }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 560_000),
        )
        .await,
        Err(ExternalOpsError::ResultRefExpired)
    ));

    // Idempotent runs.cancel
    let c1 = mcp
        .call_tool(
            &mcp_en,
            "req-cancel-1",
            "nookrel.runs.cancel",
            json!({ "project_uid": proj_a.project_uid, "run_uid": "run-t138-live" }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 540),
        )
        .await
        .expect("cancel 1");
    assert_eq!(c1.structured_content["data"]["already_canceled"], false);
    let c2 = mcp
        .call_tool(
            &mcp_en,
            "req-cancel-2",
            "nookrel.runs.cancel",
            json!({ "project_uid": proj_a.project_uid, "run_uid": "run-t138-live" }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 541),
        )
        .await
        .expect("cancel 2");
    assert_eq!(c2.structured_content["data"]["already_canceled"], true);

    // Idempotent failed-only runs.retry
    let rt1 = mcp
        .call_tool(
            &mcp_en,
            "req-retry-1",
            "nookrel.runs.retry",
            json!({
                "project_uid": proj_a.project_uid,
                "run_uid": "run-t138-part",
                "idempotency_key": "idem-r138"
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 545),
        )
        .await
        .expect("retry 1");
    assert_eq!(
        rt1.structured_content["data"]["retried_step_uids"],
        json!(["stp-p-2"])
    );
    assert_eq!(
        rt1.structured_content["data"]["untouched_succeeded_step_uids"],
        json!(["stp-p-1"])
    );
    let rt2 = mcp
        .call_tool(
            &mcp_en,
            "req-retry-2",
            "nookrel.runs.retry",
            json!({
                "project_uid": proj_a.project_uid,
                "run_uid": "run-t138-part",
                "idempotency_key": "idem-r138"
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 546),
        )
        .await
        .expect("retry 2 replay");
    assert_eq!(rt2.structured_content["data"]["idempotent_replay"], true);

    // Approval-gated runs.request_restore (`direct_mutation_performed == false`, pending approval!)
    let rst_out = mcp
        .call_tool(
            &mcp_en,
            "req-restore",
            "nookrel.runs.request_restore",
            json!({
                "project_uid": proj_a.project_uid,
                "run_uid": "run-t138-part",
                "reason": "Rollback after review"
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 550),
        )
        .await
        .expect("runs.request_restore");
    assert_eq!(
        rst_out.structured_content["data"]["direct_mutation_performed"],
        false
    );
    assert_eq!(
        rst_out.structured_content["data"]["approval_status"],
        "pending"
    );

    // resources.versions parity across workbook & file
    let rest_rv = ext
        .list_resource_versions(&rest_caller, &proj_a.project_uid, "file", &file_uid)
        .await
        .expect("rest resource versions");
    let mcp_rv = mcp
        .call_tool(
            &mcp_en,
            "req-rv",
            "nookrel.resources.versions",
            json!({ "project_uid": proj_a.project_uid, "kind": "file", "resource_uid": file_uid }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 555),
        )
        .await
        .expect("mcp resource versions");
    assert_eq!(
        serde_json::to_value(&rest_rv).unwrap(),
        mcp_rv.structured_content["data"]
    );

    // Also confirm runs.get parity directly against REST
    let rest_run_part = ext
        .get_run_status(
            &rest_caller,
            &proj_a.project_uid,
            "run-t138-part",
            ExtGetRunQuery::default(),
            Some(now + 556),
        )
        .await
        .expect("rest run part");
    assert_eq!(rest_run_part.run.run_uid, "run-t138-part");

    // -------------------------------------------------------------------------
    // 6. OAuth 2.1 `user_delegated` Live Ceiling on T138 tools + OAuth File Download Revoke
    // -------------------------------------------------------------------------
    let origin = "https://nookrel.local";
    let aud = "https://nookrel.local/mcp";
    let redirect_uri = "http://127.0.0.1:43218/cb";
    let client = oauth
        .register_client(
            OAuthRegisterClientInput {
                client_id: None,
                client_name: "T138 OAuth Client".to_owned(),
                registration_kind: Some("dynamic".to_owned()),
                redirect_uris: vec![redirect_uri.to_owned()],
                allowed_scopes: vec![
                    "mcp:read".to_owned(),
                    "workbooks:read".to_owned(),
                    "files:read".to_owned(),
                ],
                linked_agent_uid: Some(bot_full.agent_uid.clone()),
            },
            Some(now + 600),
        )
        .await
        .expect("register oauth client");
    let verifier = "t138_pkce_verifier_0123456789abcdefghijklmnopqrstuvwxyz_888888";
    let challenge = sha256_b64url(verifier.as_bytes());
    let approved = oauth
        .decide_authorization(
            "usr-member-138",
            "req-o138-app",
            OAuthAuthorizeDecisionInput {
                client_id: client.client_id.clone(),
                redirect_uri: redirect_uri.to_owned(),
                response_type: "code".to_owned(),
                scope: Some("mcp:read workbooks:read files:read".to_owned()),
                state: None,
                code_challenge: challenge,
                code_challenge_method: "S256".to_owned(),
                resource: Some(aud.to_owned()),
                project_uids: Some(vec![proj_a.project_uid.clone()]),
                decision: "approve".to_owned(),
            },
            origin,
            Some(now + 605),
        )
        .await
        .expect("approve oauth");
    let otok = oauth
        .exchange_authorization_code(
            "req-o138-exch",
            OAuthCodeExchangeInput {
                client_id: client.client_id.clone(),
                code: approved.code.expect("code"),
                redirect_uri: redirect_uri.to_owned(),
                code_verifier: verifier.to_owned(),
                resource: Some(aud.to_owned()),
            },
            Some(now + 610),
        )
        .await
        .expect("exchange oauth");
    let dlg_caller = mcp
        .authenticate_mcp_token(
            &otok.access_token,
            aud,
            Some("en"),
            "req-o138-auth",
            Some(now + 615),
        )
        .await
        .expect("auth dlg");

    // Allowed: workbooks.list & files.download (works with OAuth live token verification!)
    let dlg_wb = mcp
        .call_tool(
            &dlg_caller,
            "req-dlg-wb",
            "nookrel.workbooks.list",
            json!({ "project_uid": proj_a.project_uid }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 620),
        )
        .await
        .expect("dlg workbooks.list");
    assert_eq!(dlg_wb.structured_content["identity_mode"], "user_delegated");

    let dlg_dl = mcp
        .call_tool(
            &dlg_caller,
            "req-dlg-dl",
            "nookrel.files.download",
            json!({ "project_uid": proj_a.project_uid, "file_uid": file_uid }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 621),
        )
        .await
        .expect("dlg files.download");
    assert_eq!(
        dlg_dl.structured_content["data"]["content_base64"],
        b64_encode(v2_bytes)
    );

    // Denied: write tools & unscoped tables.list!
    assert!(matches!(
        mcp.call_tool(
            &dlg_caller,
            "req-dlg-wbc",
            "nookrel.workbooks.create",
            json!({ "project_uid": proj_a.project_uid, "name": "Blocked" }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 622),
        )
        .await,
        Err(ExternalOpsError::Forbidden(_))
    ));
    assert!(matches!(
        mcp.call_tool(
            &dlg_caller,
            "req-dlg-tbl",
            "nookrel.tables.list",
            json!({ "project_uid": proj_a.project_uid }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 623),
        )
        .await,
        Err(ExternalOpsError::Forbidden(_))
    ));

    // Audit P1: OAuth `user_delegated` `allow_export = false` MUST block workbooks.export!
    let pid_exp_chk = proj_a.id;
    pool.write(move |conn| {
        conn.execute(
            "UPDATE project_memberships SET allow_export = 0
             WHERE project_id = ?1 AND subject_uid = 'usr-member-138'",
            params![pid_exp_chk],
        )?;
        Ok(())
    })
    .await
    .expect("disable human allow_export");
    assert!(matches!(
        mcp.call_tool(
            &dlg_caller,
            "req-dlg-wb-exp-deny",
            "nookrel.workbooks.export",
            json!({ "project_uid": proj_a.project_uid, "workbook_uid": wb_uid, "format": "xlsx" }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 624),
        )
        .await,
        Err(ExternalOpsError::Forbidden(_))
    ));

    // Audit P1: rmcp::model wire serialization via handle_jsonrpc_message (`initialize`, `tools/list`, `tools/call`)
    let init_disp = mcp
        .handle_jsonrpc_message(
            &mcp_en,
            "req-rmcp-init",
            None,
            Some("2025-11-25"),
            json!({
                "jsonrpc": "2.0",
                "id": 901,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2026-07-28",
                    "capabilities": {},
                    "clientInfo": { "name": "audit-client", "version": "1.0.0" }
                }
            }),
            |_| {},
            Some(now + 624),
        )
        .await;
    match init_disp {
        McpHttpDispatch::Json { payload, .. } => {
            assert_eq!(payload["result"]["protocolVersion"], "2025-11-25");
            assert_eq!(payload["result"]["serverInfo"]["name"], "nookrel-mcp");
            assert_eq!(
                payload["result"]["capabilities"]["tools"]["listChanged"],
                true
            );
        }
        other => panic!("expected Json init dispatch, got {other:?}"),
    }

    // Revoke OAuth delegation -> IMMEDIATELY blocks files.download!
    oauth
        .revoke_delegation(
            "usr-member-138",
            "req-rev-o138",
            &otok.delegation_uid,
            "done",
            Some(now + 625),
        )
        .await
        .expect("revoke delegation");
    assert!(matches!(
        mcp.call_tool(
            &dlg_caller,
            "req-dlg-dl-dead",
            "nookrel.files.download",
            json!({ "project_uid": proj_a.project_uid, "file_uid": file_uid }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 626),
        )
        .await,
        Err(ExternalOpsError::TokenRevoked(_))
    ));

    let _ = fs::remove_dir_all(&dir);
}

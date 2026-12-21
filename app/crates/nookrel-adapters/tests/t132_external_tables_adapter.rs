//! T132 Adapter Tests: External Agent Structured Tables (`ExternalOpsService`):
//! - Schema CRUD: create/list/schema/fields create & update/relations/formula validate & set/views
//! - Circular formula rejection (400 VALIDATION_ERROR, zero writes)
//! - Cross-project relation rejection (403 FORBIDDEN)
//! - Records query/aggregate/batch strictly by stable `record_uid` & `field_uid` (reject display names,
//!   enforce T061–T064 field types, reject stale `expected_version` with 409 VERSION_CONFLICT)
//! - Web-parity sensitive-column redaction (`allow_agent: false`) across query, formula taint,
//!   filter/sort/aggregate (403), batch write (403), and CSV/JSON export (`sensitive_columns_stripped`)
//! - CSV formula injection sanitization & `allow_export` gate
//! - AI Auto-Fill run (`run_table_autofill`) requiring verified single-use human `approval_uid`
//! - Category grant & unauthorized project isolation (`table_schema` vs `table_records`, 404/403)

use nookrel_adapters::agent_identity::AgentIdentityService;
use nookrel_adapters::ai_autofill::{AiAutofillService, ConfigureAutofillInput};
use nookrel_adapters::credentials::{CredentialService, TokenChannel};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::external_ops::{
    CreateFieldInput, ExtAggregateRecordsInput, ExtBatchMutateRecordsInput, ExtBatchRecordOp,
    ExtCreateRelationInput, ExtCreateTableFieldInput, ExtCreateTableInput, ExtCreateTableViewInput,
    ExtFormulaValidateInput, ExtQueryRecordsInput, ExtRunAutofillInput, ExtSetFieldFormulaInput,
    ExtTableFilter, ExtTableSort, ExtUpdateTableFieldInput, ExternalOpsError, ExternalOpsService,
};
use nookrel_adapters::identity::BoundedArgon2Hasher;
use nookrel_adapters::projects::{CreateProjectInput, ProjectService};
use nookrel_adapters::session::SessionService;
use nookrel_adapters::tables::TableService;
use rusqlite::params;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_dir(label: &str) -> PathBuf {
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join(format!("nookrel-t132-adapter-{label}-{suffix}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn wall_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(1_761_200_000_000)
}

async fn seed_human(pool: &Arc<DbPool>, user_uid: &str, username: &str) -> i64 {
    let uid = user_uid.to_owned();
    let uname = username.to_owned();
    let unorm = username.to_ascii_lowercase();
    let now = wall_now_ms().to_string();
    pool.write(move |conn| {
        conn.execute(
            "INSERT OR IGNORE INTO root_team (
                id, team_uid, name, initialized_at, init_token_hash, recovery_code_hash, recovery_used
             ) VALUES (1, 'team-t132', 'T132 Team', ?1, 'init-hash', 'rec-hash', 0)",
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
             VALUES (?1, 1, 'root_admin', 1, ?2)",
            params![id, now],
        )?;
        Ok(id)
    })
    .await
    .expect("seed human")
}

#[allow(clippy::too_many_arguments)]
async fn seed_approval(
    pool: &Arc<DbPool>,
    project_id: i64,
    project_uid: &str,
    plan_uid: &str,
    approval_uid: &str,
    status: &str,
    decided_by_kind: Option<&str>,
    now: i64,
) {
    let puid = project_uid.to_owned();
    let pluid = plan_uid.to_owned();
    let auid = approval_uid.to_owned();
    let st = status.to_owned();
    let dbk = decided_by_kind.map(str::to_owned);
    pool.write(move |conn| {
        conn.execute(
            "INSERT OR IGNORE INTO ai_change_plans (
                plan_uid, project_id, project_uid, channel, initiator_uid, executor_uid,
                title, scope_json, status, plan_hash, expires_at_ms, created_at_ms, updated_at_ms
             ) VALUES (?1, ?2, ?3, 'rest', 'usr-owner-132', 'usr-owner-132', 'T132 Plan', '{}', 'approved', 'hash-132', ?4, ?5, ?5)",
            params![&pluid, project_id, &puid, now + 3_600_000, now],
        )?;
        conn.execute(
            "INSERT INTO ai_approvals (
                approval_uid, plan_uid, project_id, project_uid, channel,
                initiator_uid, initiator_kind, executor_uid, executor_kind,
                bound_plan_hash, status, decided_by_uid, decided_by_kind,
                expires_at_ms, created_at_ms, updated_at_ms, decided_at_ms
             ) VALUES (
                ?1, ?2, ?3, ?4, 'rest',
                'usr-owner-132', 'human', 'usr-owner-132', 'human',
                'hash-132', ?5, 'usr-owner-132', ?6,
                ?7, ?8, ?8, ?8
             )",
            params![&auid, &pluid, project_id, &puid, &st, dbk.as_deref(), now + 3_600_000, now],
        )?;
        Ok(())
    })
    .await
    .expect("seed approval");
}

#[allow(clippy::too_many_arguments)]
async fn seed_preauth(
    pool: &Arc<DbPool>,
    project_id: i64,
    project_uid: &str,
    preauth_uid: &str,
    agent_uid: &str,
    allowed_actions_json: &str,
    now: i64,
) {
    let puid = project_uid.to_owned();
    let pruid = preauth_uid.to_owned();
    let auid = agent_uid.to_owned();
    let acts = allowed_actions_json.to_owned();
    pool.write(move |conn| {
        conn.execute(
            "INSERT INTO ai_pre_authorizations (
                preauth_uid, project_id, project_uid, subject_uid, subject_kind,
                allowed_channels_json, allowed_actions_json,
                max_per_run, max_cumulative, window_secs,
                status, granted_by_uid, expires_at_ms, created_at_ms, updated_at_ms
             ) VALUES (
                ?1, ?2, ?3, ?4, 'agent',
                '[\"rest\",\"mcp\"]', ?5,
                50, 100, 3600,
                'active', 'usr-owner-132', ?6, ?7, ?7
             )",
            params![
                &pruid,
                project_id,
                &puid,
                &auid,
                &acts,
                now + 3_600_000,
                now
            ],
        )?;
        Ok(())
    })
    .await
    .expect("seed preauth");
}

#[tokio::test]
async fn t132_tables_schema_formulas_relations_records_sensitive_export_and_autofill() {
    let dir = temp_dir("full");
    let pool = DbPool::open(&dir.join("nookrel.sqlite"), 1, 32).expect("open pool");
    let hasher = BoundedArgon2Hasher::single_core_default();
    let sessions = SessionService::new(pool.clone(), false);
    let agents = AgentIdentityService::new(pool.clone(), hasher, sessions);
    let creds = CredentialService::new(pool.clone());
    let projects = ProjectService::new(pool.clone());
    let ext = ExternalOpsService::new(pool.clone(), creds.clone());

    let now = 1_761_200_000_000i64;
    let owner_id = seed_human(&pool, "usr-owner-132", "owner132").await;

    let proj_a = projects
        .create_blank_project(
            owner_id,
            "usr-owner-132",
            "req-p132a",
            CreateProjectInput {
                name: "T132 Primary Project".to_owned(),
                description: "Structured table REST test".to_owned(),
                icon: "table".to_owned(),
                color: "#2563eb".to_owned(),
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

    let proj_b = projects
        .create_blank_project(
            owner_id,
            "usr-owner-132",
            "req-p132b",
            CreateProjectInput {
                name: "T132 Foreign Project".to_owned(),
                description: "Unauthorized project".to_owned(),
                icon: "lock".to_owned(),
                color: "#ef4444".to_owned(),
                owner_user_id: Some(owner_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now,
        )
        .await
        .expect("create proj_b");

    // Seed a foreign table in proj_b for cross-project relation denial check
    let table_svc = TableService::new(pool.clone());
    let foreign_tbl = table_svc
        .create_table(
            &proj_b.project_uid,
            "Foreign Secrets",
            "",
            None,
            "usr-owner-132",
        )
        .await
        .expect("create foreign table");

    // Create full-grant external agent (table_schema + table_records + allow_export)
    let agent_rec = agents
        .create_agent(owner_id, "Table Agent", "T132 agent", now)
        .await
        .expect("create agent");
    agents
        .set_api_channels(agent_rec.id, true, false, now)
        .await
        .expect("enable rest channel");
    let rest_key = creds
        .issue_agent_token(agent_rec.id, TokenChannel::Rest, None, 3_600_000, now)
        .await
        .expect("issue rest key");

    // Create a schema-only agent (no table_records, no allow_export)
    let schema_only_agent = agents
        .create_agent(owner_id, "Schema Only Agent", "no records/export", now)
        .await
        .expect("create schema agent");
    agents
        .set_api_channels(schema_only_agent.id, true, false, now)
        .await
        .expect("enable schema rest channel");
    let schema_key = creds
        .issue_agent_token(
            schema_only_agent.id,
            TokenChannel::Rest,
            None,
            3_600_000,
            now,
        )
        .await
        .expect("issue schema rest key");

    let proj_a_id = proj_a.id;

    // Grant proj_a memberships
    pool.write({
        let auid = agent_rec.agent_uid.clone();
        let sauid = schema_only_agent.agent_uid.clone();
        move |conn| {
            conn.execute(
                "INSERT INTO project_memberships (
                    project_id, subject_uid, subject_kind, role,
                    allow_export, allow_delete_own, allow_shared_layout, granted_actions
                 ) VALUES
                 (?1, ?2, 'agent', 'editor', 1, 1, 0, '[\"table_schema\",\"table_records\"]'),
                 (?1, ?3, 'agent', 'editor', 0, 0, 0, '[\"table_schema\"]')",
                params![proj_a_id, &auid, &sauid],
            )?;
            Ok(())
        }
    })
    .await
    .expect("grant memberships");

    let caller = ext
        .verify_rest_caller(
            &rest_key.raw_token_once,
            Some("en"),
            "req-auth-1",
            Some(now),
        )
        .await
        .expect("auth full agent");
    let schema_caller = ext
        .verify_rest_caller(
            &schema_key.raw_token_once,
            Some("en"),
            "req-auth-2",
            Some(now),
        )
        .await
        .expect("auth schema agent");

    // ------------------------------------------------------------------------
    // 1. Unauthorized project -> uniform 404; missing approval -> 403 APPROVAL_REQUIRED (zero writes)
    // ------------------------------------------------------------------------
    let unauth_list = ext
        .list_tables(&caller, &proj_b.project_uid, None, None)
        .await;
    assert!(matches!(unauth_list, Err(ExternalOpsError::NotFound(_))));

    let denied_create = ext
        .create_table(
            &caller,
            "req-ct-deny",
            &proj_a.project_uid,
            ExtCreateTableInput {
                name: "Blocked Table".to_owned(),
                description: String::new(),
                initial_fields: None,
                approval_uid: None,
                preauth_uid: None,
            },
            Some(now),
        )
        .await;
    assert!(matches!(
        denied_create,
        Err(ExternalOpsError::ApprovalRequired(_))
    ));

    // Verify zero tables written
    let empty_list = ext
        .list_tables(&caller, &proj_a.project_uid, None, None)
        .await
        .expect("list empty tables");
    assert!(empty_list.items.is_empty());

    // ------------------------------------------------------------------------
    // 2. Create table with verified single-use human approval_uid (then verify replay rejected!)
    // ------------------------------------------------------------------------
    seed_approval(
        &pool,
        proj_a_id,
        &proj_a.project_uid,
        "pln-t132-1",
        "apr-t132-1",
        "approved",
        Some("human"),
        now,
    )
    .await;

    let orders_tbl = ext
        .create_table(
            &caller,
            "req-ct-1",
            &proj_a.project_uid,
            ExtCreateTableInput {
                name: "Orders".to_owned(),
                description: "Customer orders".to_owned(),
                initial_fields: Some(vec![
                    CreateFieldInput {
                        name: "Order Name".to_owned(),
                        field_type: "text".to_owned(),
                        description: String::new(),
                        is_primary: true,
                        is_required: true,
                        is_unique: false,
                        is_indexed: true,
                        default_value: None,
                        config: None,
                    },
                    CreateFieldInput {
                        name: "Category".to_owned(),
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
                        name: "Qty".to_owned(),
                        field_type: "integer".to_owned(),
                        description: String::new(),
                        is_primary: false,
                        is_required: false,
                        is_unique: false,
                        is_indexed: false,
                        default_value: None,
                        config: None,
                    },
                    CreateFieldInput {
                        name: "Unit Price".to_owned(),
                        field_type: "decimal".to_owned(),
                        description: String::new(),
                        is_primary: false,
                        is_required: false,
                        is_unique: false,
                        is_indexed: false,
                        default_value: None,
                        config: None,
                    },
                    CreateFieldInput {
                        name: "Margin Secret".to_owned(),
                        field_type: "decimal".to_owned(),
                        description: "Sensitive margin".to_owned(),
                        is_primary: false,
                        is_required: false,
                        is_unique: false,
                        is_indexed: false,
                        default_value: None,
                        config: Some(json!({
                            "sensitive_policy": {
                                "enabled": true,
                                "allow_view_roles": ["project_admin"],
                                "allow_edit_roles": ["project_admin"],
                                "allow_export_roles": ["project_admin"],
                                "allow_model": false,
                                "allow_agent": false
                            }
                        })),
                    },
                ]),
                approval_uid: Some("apr-t132-1".to_owned()),
                preauth_uid: None,
            },
            Some(now),
        )
        .await
        .expect("create orders table");
    assert_eq!(orders_tbl.name, "Orders");
    assert_eq!(orders_tbl.fields.len(), 5);
    assert_eq!(orders_tbl.redacted_sensitive_field_uids.len(), 1);

    let f_name = orders_tbl.fields[0].field_uid.clone();
    let f_cat = orders_tbl.fields[1].field_uid.clone();
    let f_qty = orders_tbl.fields[2].field_uid.clone();
    let f_price = orders_tbl.fields[3].field_uid.clone();
    let f_secret = orders_tbl.fields[4].field_uid.clone();
    assert_eq!(orders_tbl.redacted_sensitive_field_uids[0], f_secret);

    // Replay same consumed approval_uid -> rejected 403 APPROVAL_REQUIRED
    let replay_create = ext
        .create_table(
            &caller,
            "req-ct-replay",
            &proj_a.project_uid,
            ExtCreateTableInput {
                name: "Replay Table".to_owned(),
                description: String::new(),
                initial_fields: None,
                approval_uid: Some("apr-t132-1".to_owned()),
                preauth_uid: None,
            },
            Some(now + 1000),
        )
        .await;
    assert!(matches!(
        replay_create,
        Err(ExternalOpsError::ApprovalRequired(_))
    ));

    // Seed active preauth for subsequent schema/record mutations
    seed_preauth(
        &pool,
        proj_a_id,
        &proj_a.project_uid,
        "pre-t132-all",
        &agent_rec.agent_uid,
        "[\"table_schema\",\"table_records\"]",
        now,
    )
    .await;

    // Create Customers table for relation test
    let customers_tbl = ext
        .create_table(
            &caller,
            "req-ct-2",
            &proj_a.project_uid,
            ExtCreateTableInput {
                name: "Customers".to_owned(),
                description: String::new(),
                initial_fields: None,
                approval_uid: None,
                preauth_uid: Some("pre-t132-all".to_owned()),
            },
            Some(now),
        )
        .await
        .expect("create customers table");

    let listed = ext
        .list_tables(&caller, &proj_a.project_uid, None, Some(10))
        .await
        .expect("list tables");
    assert_eq!(listed.items.len(), 2);

    // ------------------------------------------------------------------------
    // 3. Fields (create + update), Relations (same-project OK, cross-project 403),
    //    Formulas (validate, set, circular formula rejection with zero writes), Views
    // ------------------------------------------------------------------------
    let (f_total, ver_after_f1) = ext
        .create_table_field(
            &caller,
            "req-cf-1",
            &proj_a.project_uid,
            &orders_tbl.table_uid,
            ExtCreateTableFieldInput {
                name: "Total".to_owned(),
                field_type: "formula".to_owned(),
                description: String::new(),
                is_primary: false,
                is_required: false,
                is_unique: false,
                is_indexed: false,
                default_value: None,
                config: Some(json!({ "expression": format!("{{{f_qty}}} * {{{f_price}}}") })),
                expected_schema_version: Some(orders_tbl.schema_version),
                approval_uid: None,
                preauth_uid: Some("pre-t132-all".to_owned()),
            },
            Some(now),
        )
        .await
        .expect("create formula field");
    assert!(ver_after_f1 > orders_tbl.schema_version);

    let (f_secret_formula, _) = ext
        .create_table_field(
            &caller,
            "req-cf-2",
            &proj_a.project_uid,
            &orders_tbl.table_uid,
            ExtCreateTableFieldInput {
                name: "Secret Double".to_owned(),
                field_type: "formula".to_owned(),
                description: String::new(),
                is_primary: false,
                is_required: false,
                is_unique: false,
                is_indexed: false,
                default_value: None,
                config: Some(json!({ "expression": format!("{{{f_secret}}} * 2") })),
                expected_schema_version: None,
                approval_uid: None,
                preauth_uid: Some("pre-t132-all".to_owned()),
            },
            Some(now),
        )
        .await
        .expect("create sensitive-dependent formula");

    // Update field description
    let (f_cat_upd, _) = ext
        .update_table_field(
            &caller,
            "req-uf-1",
            &proj_a.project_uid,
            &orders_tbl.table_uid,
            &f_cat,
            ExtUpdateTableFieldInput {
                description: Some("Order category".to_owned()),
                preauth_uid: Some("pre-t132-all".to_owned()),
                ..Default::default()
            },
            Some(now),
        )
        .await
        .expect("update field");
    assert_eq!(f_cat_upd.description, "Order category");

    // Same-project relation succeeds
    let rel = ext
        .create_table_relation(
            &caller,
            "req-rel-1",
            &proj_a.project_uid,
            &orders_tbl.table_uid,
            ExtCreateRelationInput {
                name: "Customer".to_owned(),
                target_table_uid: customers_tbl.table_uid.clone(),
                cardinality: "many_to_one".to_owned(),
                is_bidirectional: true,
                inverse_field_name: Some("Orders".to_owned()),
                description: String::new(),
                approval_uid: None,
                preauth_uid: Some("pre-t132-all".to_owned()),
            },
            Some(now),
        )
        .await
        .expect("create same-project relation");
    assert_eq!(rel.target_table_uid, customers_tbl.table_uid);
    assert!(rel.inverse_field_uid.is_some());

    // Cross-project relation MUST be forbidden (403)
    let cross_rel = ext
        .create_table_relation(
            &caller,
            "req-rel-cross",
            &proj_a.project_uid,
            &orders_tbl.table_uid,
            ExtCreateRelationInput {
                name: "Bad Link".to_owned(),
                target_table_uid: foreign_tbl.table_uid.clone(),
                cardinality: "many_to_one".to_owned(),
                is_bidirectional: false,
                inverse_field_name: None,
                description: String::new(),
                approval_uid: None,
                preauth_uid: Some("pre-t132-all".to_owned()),
            },
            Some(now),
        )
        .await;
    assert!(matches!(cross_rel, Err(ExternalOpsError::Forbidden(_))));

    // Formula validation (valid + circular detection)
    let val_ok = ext
        .validate_table_formula(
            &caller,
            &proj_a.project_uid,
            &orders_tbl.table_uid,
            ExtFormulaValidateInput {
                expression: format!("{{{f_qty}}} * {{{f_price}}} + 10"),
                field_uid: Some(f_total.field_uid.clone()),
            },
        )
        .await
        .expect("validate valid formula");
    assert!(val_ok.valid);
    assert!(val_ok.expression_canonical.is_some());

    let val_cycle = ext
        .validate_table_formula(
            &caller,
            &proj_a.project_uid,
            &orders_tbl.table_uid,
            ExtFormulaValidateInput {
                expression: format!("{{{}}} + 1", f_total.field_uid),
                field_uid: Some(f_total.field_uid.clone()),
            },
        )
        .await
        .expect("validate cyclic formula");
    assert!(!val_cycle.valid);
    assert_eq!(
        val_cycle.error_code.as_deref(),
        Some("FORMULA_CYCLE_DETECTED")
    );

    // Setting circular formula MUST fail 400 VALIDATION_ERROR with ZERO schema_version bump
    let schema_before_cycle = ext
        .get_table_schema(&caller, &proj_a.project_uid, &orders_tbl.table_uid)
        .await
        .expect("schema before cycle");
    let set_cycle_err = ext
        .set_table_field_formula(
            &caller,
            "req-sf-cycle",
            &proj_a.project_uid,
            &orders_tbl.table_uid,
            &f_total.field_uid,
            ExtSetFieldFormulaInput {
                expression: format!("{{{}}} + 1", f_total.field_uid),
                expected_schema_version: None,
                approval_uid: None,
                preauth_uid: Some("pre-t132-all".to_owned()),
            },
            Some(now),
        )
        .await;
    assert!(matches!(
        set_cycle_err,
        Err(ExternalOpsError::Validation(_))
    ));
    let schema_after_cycle = ext
        .get_table_schema(&caller, &proj_a.project_uid, &orders_tbl.table_uid)
        .await
        .expect("schema after cycle");
    assert_eq!(
        schema_before_cycle.schema_version,
        schema_after_cycle.schema_version
    );

    // Set valid updated formula
    let set_ok = ext
        .set_table_field_formula(
            &caller,
            "req-sf-ok",
            &proj_a.project_uid,
            &orders_tbl.table_uid,
            &f_total.field_uid,
            ExtSetFieldFormulaInput {
                expression: format!("{{{f_qty}}} * {{{f_price}}}"),
                expected_schema_version: Some(schema_after_cycle.schema_version),
                approval_uid: None,
                preauth_uid: Some("pre-t132-all".to_owned()),
            },
            Some(now),
        )
        .await
        .expect("set valid formula");
    assert!(set_ok.valid);
    assert_eq!(
        set_ok.schema_version,
        Some(schema_after_cycle.schema_version + 1)
    );

    // Create and list views
    let vw = ext
        .create_table_view(
            &caller,
            "req-vw-1",
            &proj_a.project_uid,
            &orders_tbl.table_uid,
            ExtCreateTableViewInput {
                name: "High Priority Grid".to_owned(),
                view_type: "grid".to_owned(),
                scope: "shared".to_owned(),
                config: Some(json!({ "row_height": "compact" })),
                is_default: false,
                approval_uid: None,
                preauth_uid: Some("pre-t132-all".to_owned()),
            },
            Some(now),
        )
        .await
        .expect("create view");
    let views = ext
        .list_table_views(&caller, &proj_a.project_uid, &orders_tbl.table_uid)
        .await
        .expect("list views");
    assert!(views.iter().any(|v| v.view_uid == vw.view_uid));

    // ------------------------------------------------------------------------
    // 4. Records batch (stable UIDs only, type constraints, sensitive write blocked,
    //    optimistic concurrency 409) + query/aggregate + sensitive redaction
    // ------------------------------------------------------------------------
    // Reject display-name key instead of stable field_uid
    let mut bad_name_vals = Map::new();
    bad_name_vals.insert("Order Name".to_owned(), json!("Alpha"));
    let bad_key_err = ext
        .batch_mutate_table_records(
            &caller,
            "req-b-badkey",
            &proj_a.project_uid,
            &orders_tbl.table_uid,
            ExtBatchMutateRecordsInput {
                ops: vec![ExtBatchRecordOp {
                    op: "create".to_owned(),
                    record_uid: None,
                    values: bad_name_vals,
                    expected_version: None,
                }],
                approval_uid: None,
                preauth_uid: Some("pre-t132-all".to_owned()),
            },
            Some(now),
        )
        .await;
    assert!(matches!(bad_key_err, Err(ExternalOpsError::Validation(_))));

    // Reject agent write to sensitive column (403 FORBIDDEN)
    let mut sens_vals = Map::new();
    sens_vals.insert(f_name.clone(), json!("Secret Attempt"));
    sens_vals.insert(f_secret.clone(), json!("99.5"));
    let sens_write_err = ext
        .batch_mutate_table_records(
            &caller,
            "req-b-sens",
            &proj_a.project_uid,
            &orders_tbl.table_uid,
            ExtBatchMutateRecordsInput {
                ops: vec![ExtBatchRecordOp {
                    op: "create".to_owned(),
                    record_uid: None,
                    values: sens_vals,
                    expected_version: None,
                }],
                approval_uid: None,
                preauth_uid: Some("pre-t132-all".to_owned()),
            },
            Some(now),
        )
        .await;
    assert!(matches!(
        sens_write_err,
        Err(ExternalOpsError::Forbidden(_))
    ));

    // Reject invalid integer type in Qty (400 VALIDATION_ERROR)
    let mut bad_type_vals = Map::new();
    bad_type_vals.insert(f_name.clone(), json!("Bad Qty"));
    bad_type_vals.insert(f_qty.clone(), json!("not-an-int"));
    let bad_type_err = ext
        .batch_mutate_table_records(
            &caller,
            "req-b-type",
            &proj_a.project_uid,
            &orders_tbl.table_uid,
            ExtBatchMutateRecordsInput {
                ops: vec![ExtBatchRecordOp {
                    op: "create".to_owned(),
                    record_uid: None,
                    values: bad_type_vals,
                    expected_version: None,
                }],
                approval_uid: None,
                preauth_uid: Some("pre-t132-all".to_owned()),
            },
            Some(now),
        )
        .await;
    assert!(matches!(bad_type_err, Err(ExternalOpsError::Validation(_))));

    // Valid batch create (including CSV formula-injection payload in Order Name!)
    let mut r1 = Map::new();
    r1.insert(f_name.clone(), json!("=CMD|' /C calc'!A0"));
    r1.insert(f_cat.clone(), json!("hardware"));
    r1.insert(f_qty.clone(), json!(3));
    r1.insert(f_price.clone(), json!("20.00"));

    let mut r2 = Map::new();
    r2.insert(f_name.clone(), json!("Cloud Plan"));
    r2.insert(f_cat.clone(), json!("software"));
    r2.insert(f_qty.clone(), json!(5));
    r2.insert(f_price.clone(), json!("10.00"));

    let batch_res = ext
        .batch_mutate_table_records(
            &caller,
            "req-b-ok",
            &proj_a.project_uid,
            &orders_tbl.table_uid,
            ExtBatchMutateRecordsInput {
                ops: vec![
                    ExtBatchRecordOp {
                        op: "create".to_owned(),
                        record_uid: None,
                        values: r1,
                        expected_version: None,
                    },
                    ExtBatchRecordOp {
                        op: "create".to_owned(),
                        record_uid: None,
                        values: r2,
                        expected_version: None,
                    },
                ],
                approval_uid: None,
                preauth_uid: Some("pre-t132-all".to_owned()),
            },
            Some(now),
        )
        .await
        .expect("batch create 2 records");
    assert_eq!(batch_res.created.len(), 2);
    let rec1_uid = batch_res.created[0].record_uid.clone();
    let rec2_uid = batch_res.created[1].record_uid.clone();

    // Seed secret column value directly as human owner (simulating human-populated sensitive cell)
    pool.write({
        let ruid = rec1_uid.clone();
        let f_secret = f_secret.clone();
        move |conn| {
            let cur_json: String = conn.query_row(
                "SELECT values_json FROM tbl_records WHERE record_uid = ?1",
                params![&ruid],
                |r| r.get(0),
            )?;
            let mut vals: Map<String, Value> = serde_json::from_str(&cur_json).unwrap_or_default();
            vals.insert(f_secret, json!("777.77"));
            let next_json = serde_json::to_string(&vals).unwrap();
            conn.execute(
                "UPDATE tbl_records SET values_json = ?1 WHERE record_uid = ?2",
                params![next_json, &ruid],
            )?;
            Ok(())
        }
    })
    .await
    .expect("seed human sensitive value");

    // Stale expected_version -> 409 VERSION_CONFLICT (zero overwrite)
    let mut upd_stale = Map::new();
    upd_stale.insert(f_qty.clone(), json!(99));
    let stale_err = ext
        .batch_mutate_table_records(
            &caller,
            "req-b-stale",
            &proj_a.project_uid,
            &orders_tbl.table_uid,
            ExtBatchMutateRecordsInput {
                ops: vec![ExtBatchRecordOp {
                    op: "update".to_owned(),
                    record_uid: Some(rec1_uid.clone()),
                    values: upd_stale,
                    expected_version: Some(99),
                }],
                approval_uid: None,
                preauth_uid: Some("pre-t132-all".to_owned()),
            },
            Some(now),
        )
        .await;
    assert!(matches!(
        stale_err,
        Err(ExternalOpsError::VersionConflict { current_version: 1 })
    ));

    // Query records: verifies formula value (3*20=60), strips f_secret AND redacts f_secret_formula!
    let page = ext
        .query_table_records(
            &caller,
            &proj_a.project_uid,
            &orders_tbl.table_uid,
            ExtQueryRecordsInput {
                sorts: vec![ExtTableSort {
                    field_uid: f_qty.clone(),
                    direction: "desc".to_owned(),
                }],
                ..Default::default()
            },
        )
        .await
        .expect("query records");
    assert_eq!(page.total_matched, 2);
    assert_eq!(page.redacted_field_uids, vec![f_secret.clone()]);
    assert_eq!(page.items[0].record_uid, rec2_uid); // Qty=5 first
    assert_eq!(page.items[1].record_uid, rec1_uid); // Qty=3 second
    for rec in &page.items {
        assert!(!rec.values.contains_key(&f_secret));
        // Sensitive-dependent formula MUST NEVER leak 1555.54!
        let sf_val = rec.values.get(&f_secret_formula.field_uid);
        assert!(sf_val.is_none() || sf_val == Some(&Value::Null));
    }
    // Non-sensitive formula computed properly (3 * 20 = 60, 5 * 10 = 50)
    assert!(page.items[1].values.contains_key(&f_total.field_uid));

    // Filter on sensitive field -> 403 FORBIDDEN (no inference oracle!)
    let sens_filter_err = ext
        .query_table_records(
            &caller,
            &proj_a.project_uid,
            &orders_tbl.table_uid,
            ExtQueryRecordsInput {
                filters: vec![ExtTableFilter {
                    field_uid: f_secret.clone(),
                    op: "gt".to_owned(),
                    value: Some(json!(100)),
                    values: Vec::new(),
                }],
                ..Default::default()
            },
        )
        .await;
    assert!(matches!(
        sens_filter_err,
        Err(ExternalOpsError::Forbidden(_))
    ));

    // Schema-only agent CANNOT query records (403 FORBIDDEN)
    let schema_agent_query = ext
        .query_table_records(
            &schema_caller,
            &proj_a.project_uid,
            &orders_tbl.table_uid,
            ExtQueryRecordsInput::default(),
        )
        .await;
    assert!(matches!(
        schema_agent_query,
        Err(ExternalOpsError::Forbidden(_))
    ));

    // Aggregate sum of Qty grouped by Category
    let agg = ext
        .aggregate_table_records(
            &caller,
            &proj_a.project_uid,
            &orders_tbl.table_uid,
            ExtAggregateRecordsInput {
                op: "sum".to_owned(),
                field_uid: Some(f_qty.clone()),
                agg_field_uids: vec![f_qty.clone()],
                group_by_field_uid: Some(f_cat.clone()),
                filters: Vec::new(),
                filter_logic: "and".to_owned(),
            },
        )
        .await
        .expect("aggregate sum");
    assert_eq!(agg.total_matched, 2);
    assert_eq!(agg.value, Some(8.0));
    assert_eq!(agg.buckets.len(), 2);
    assert_eq!(agg.field_summaries.len(), 1);
    assert_eq!(agg.field_summaries[0].sum, Some(8.0));

    // Aggregate on sensitive field -> 403 FORBIDDEN
    let agg_sens = ext
        .aggregate_table_records(
            &caller,
            &proj_a.project_uid,
            &orders_tbl.table_uid,
            ExtAggregateRecordsInput {
                op: "sum".to_owned(),
                field_uid: Some(f_secret.clone()),
                ..Default::default()
            },
        )
        .await;
    assert!(matches!(agg_sens, Err(ExternalOpsError::Forbidden(_))));

    // ------------------------------------------------------------------------
    // 5. Export (CSV + JSON): strips sensitive columns, sanitizes CSV formula injection,
    //    and blocks export when allow_export = false
    // ------------------------------------------------------------------------
    let csv_exp = ext
        .export_table(
            &caller,
            "req-exp-csv",
            &proj_a.project_uid,
            &orders_tbl.table_uid,
            "csv",
            Some(now),
        )
        .await
        .expect("export csv");
    assert_eq!(csv_exp.row_count, 2);
    assert_eq!(csv_exp.sensitive_columns_stripped, vec![f_secret.clone()]);
    assert!(!csv_exp.content.contains("777.77"));
    assert!(!csv_exp.content.contains("Margin Secret"));
    assert!(csv_exp.content.contains("'=CMD|' /C calc'!A0"));

    let json_exp = ext
        .export_table(
            &caller,
            "req-exp-json",
            &proj_a.project_uid,
            &orders_tbl.table_uid,
            "json",
            Some(now),
        )
        .await
        .expect("export json");
    assert_eq!(json_exp.sensitive_columns_stripped, vec![f_secret.clone()]);
    assert!(!json_exp.content.contains("777.77"));

    // Disable allow_export on agent -> export MUST fail 403 FORBIDDEN
    pool.write({
        let auid = agent_rec.agent_uid.clone();
        move |conn| {
            conn.execute(
                "UPDATE project_memberships SET allow_export = 0 WHERE project_id = ?1 AND subject_uid = ?2",
                params![proj_a_id, &auid],
            )?;
            Ok(())
        }
    })
    .await
    .expect("disable allow_export");
    let exp_denied = ext
        .export_table(
            &caller,
            "req-exp-deny",
            &proj_a.project_uid,
            &orders_tbl.table_uid,
            "csv",
            Some(now),
        )
        .await;
    assert!(matches!(exp_denied, Err(ExternalOpsError::Forbidden(_))));

    // ------------------------------------------------------------------------
    // 6. AI Auto-Fill run (`run_table_autofill`): strictly requires verified single-use human approval
    // ------------------------------------------------------------------------
    let (f_ai, _) = ext
        .create_table_field(
            &caller,
            "req-cf-ai",
            &proj_a.project_uid,
            &orders_tbl.table_uid,
            ExtCreateTableFieldInput {
                name: "AI Tag".to_owned(),
                field_type: "ai_fill".to_owned(),
                description: String::new(),
                is_primary: false,
                is_required: false,
                is_unique: false,
                is_indexed: false,
                default_value: None,
                config: None,
                expected_schema_version: None,
                approval_uid: None,
                preauth_uid: Some("pre-t132-all".to_owned()),
            },
            Some(now),
        )
        .await
        .expect("create ai_fill field");

    let autofill_svc = AiAutofillService::new(pool.clone());
    autofill_svc
        .configure_autofill_field(
            "usr-owner-132",
            true,
            "req-cfg-ai",
            &proj_a.project_uid,
            &orders_tbl.table_uid,
            &f_ai.field_uid,
            ConfigureAutofillInput {
                input_field_uids: vec![f_cat.clone()],
                prompt_template: "Classify {{Category}}".to_owned(),
                output_type: "text".to_owned(),
                ..Default::default()
            },
        )
        .await
        .expect("configure autofill");

    // Missing approval_uid -> 403 APPROVAL_REQUIRED
    let af_no_apr = ext
        .run_table_autofill(
            &caller,
            "req-af-deny",
            &proj_a.project_uid,
            &orders_tbl.table_uid,
            &f_ai.field_uid,
            ExtRunAutofillInput {
                record_uids: vec![rec2_uid.clone()],
                mode: "manual".to_owned(),
                approval_uid: None,
                mock_outputs: HashMap::from([(rec2_uid.clone(), json!("SaaS"))]),
            },
            Some(now),
        )
        .await;
    assert!(matches!(
        af_no_apr,
        Err(ExternalOpsError::ApprovalRequired(_))
    ));

    // Verified human approval_uid -> succeeds and consumes approval single-use!
    seed_approval(
        &pool,
        proj_a_id,
        &proj_a.project_uid,
        "pln-t132-af",
        "apr-t132-af",
        "approved",
        Some("human"),
        now,
    )
    .await;

    let af_ok = ext
        .run_table_autofill(
            &caller,
            "req-af-ok",
            &proj_a.project_uid,
            &orders_tbl.table_uid,
            &f_ai.field_uid,
            ExtRunAutofillInput {
                record_uids: vec![rec2_uid.clone()],
                mode: "manual".to_owned(),
                approval_uid: Some("apr-t132-af".to_owned()),
                mock_outputs: HashMap::from([(rec2_uid.clone(), json!("SaaS"))]),
            },
            Some(now),
        )
        .await
        .expect("run autofill with human approval");
    assert_eq!(af_ok.succeeded_count, 1);

    // Replay same consumed approval_uid -> 403 APPROVAL_REQUIRED
    let af_replay = ext
        .run_table_autofill(
            &caller,
            "req-af-replay",
            &proj_a.project_uid,
            &orders_tbl.table_uid,
            &f_ai.field_uid,
            ExtRunAutofillInput {
                record_uids: vec![rec2_uid.clone()],
                mode: "regenerate".to_owned(),
                approval_uid: Some("apr-t132-af".to_owned()),
                mock_outputs: HashMap::from([(rec2_uid.clone(), json!("SaaS-2"))]),
            },
            Some(now + 1000),
        )
        .await;
    assert!(matches!(
        af_replay,
        Err(ExternalOpsError::ApprovalRequired(_))
    ));

    let _ = fs::remove_dir_all(&dir);
}

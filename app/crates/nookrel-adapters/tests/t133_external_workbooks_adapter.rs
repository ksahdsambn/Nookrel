//! T133 Adapter Tests: External Agent Headless Workbooks (`ExternalOpsService`):
//! - 100% headless with ZERO browser/web sessions
//! - Category grant (`workbooks`), unauthorized project (404), unapproved write (403 APPROVAL_REQUIRED, zero writes),
//!   single-use human `approval_uid` replay denial, active `ai_pre_authorizations`
//! - Full lifecycle: list/create workbooks, list/create sheets, read/write ranges, append rows,
//!   format range (preserving values), set formulas (including cross-sheet), optimistic `expected_version`
//!   409 VERSION_CONFLICT (zero overwrite), headless `WorkbookJobService` recalc, readback verification,
//!   save/list versions, editable XLSX export (`calamine_verified` + formulas preserved) & PDF export,
//!   and `allow_export` deny check.

use nookrel_adapters::agent_identity::AgentIdentityService;
use nookrel_adapters::credentials::{CredentialService, TokenChannel};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::external_ops::{
    ExtAppendRowsInput, ExtCreateSheetInput, ExtCreateWorkbookInput, ExtExportWorkbookInput,
    ExtFormatRangeInput, ExtFormulaCellInput, ExtReadRangeInput, ExtRecalcWorkbookInput,
    ExtSaveVersionInput, ExtSetFormulasInput, ExtVerifyWorkbookInput, ExtWorkbookReadbackCheck,
    ExtWriteRangeInput, ExternalOpsError, ExternalOpsService,
};
use nookrel_adapters::identity::BoundedArgon2Hasher;
use nookrel_adapters::projects::{CreateProjectInput, ProjectService};
use nookrel_adapters::session::SessionService;
use rusqlite::params;
use serde_json::json;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_dir(label: &str) -> PathBuf {
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join(format!("nookrel-t133-adapter-{label}-{suffix}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn wall_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(1_761_300_000_000)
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
             ) VALUES (1, 'team-t133', 'T133 Team', ?1, 'init-hash', 'rec-hash', 0)",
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
             ) VALUES (?1, ?2, ?3, 'rest', 'usr-owner-133', 'usr-owner-133', 'T133 Plan', '{}', 'approved', 'hash-133', ?4, ?5, ?5)",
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
                'usr-owner-133', 'human', 'usr-owner-133', 'human',
                'hash-133', ?5, 'usr-owner-133', ?6,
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
                'active', 'usr-owner-133', ?6, ?7, ?7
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
async fn t133_headless_workbooks_full_lifecycle_conflicts_recalc_verify_versions_and_export() {
    let dir = temp_dir("full");
    let pool = DbPool::open(&dir.join("nookrel.sqlite"), 1, 32).expect("open pool");
    let hasher = BoundedArgon2Hasher::single_core_default();
    let sessions = SessionService::new(pool.clone(), false);
    let agents = AgentIdentityService::new(pool.clone(), hasher, sessions);
    let creds = CredentialService::new(pool.clone());
    let projects = ProjectService::new(pool.clone());
    let ext = ExternalOpsService::new(pool.clone(), creds.clone());

    let now = 1_761_300_000_000i64;
    let owner_id = seed_human(&pool, "usr-owner-133", "owner133").await;

    let proj_a = projects
        .create_blank_project(
            owner_id,
            "usr-owner-133",
            "req-p133a",
            CreateProjectInput {
                name: "T133 Headless Workbooks".to_owned(),
                description: "Zero-web-session workbook ops".to_owned(),
                icon: "grid".to_owned(),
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
            "usr-owner-133",
            "req-p133b",
            CreateProjectInput {
                name: "T133 Unauthorized Project".to_owned(),
                description: "No agent membership".to_owned(),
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

    // Agent 1: workbooks editor + allow_export
    let wb_agent = agents
        .create_agent(owner_id, "Workbook Bot", "Headless workbook agent", now)
        .await
        .expect("create wb agent");
    agents
        .set_api_channels(wb_agent.id, true, false, now)
        .await
        .expect("enable rest channel");
    let wb_tok = creds
        .issue_agent_token(wb_agent.id, TokenChannel::Rest, None, 3_600_000, now)
        .await
        .expect("issue wb token");

    // Agent 2: tasks-only agent (NO workbooks grant)
    let no_wb_agent = agents
        .create_agent(owner_id, "Tasks Only Bot", "No workbooks", now)
        .await
        .expect("create no-wb agent");
    agents
        .set_api_channels(no_wb_agent.id, true, false, now)
        .await
        .expect("enable rest channel 2");
    let no_wb_tok = creds
        .issue_agent_token(no_wb_agent.id, TokenChannel::Rest, None, 3_600_000, now)
        .await
        .expect("issue no-wb token");

    let proj_a_id = proj_a.id;
    pool.write({
        let a1 = wb_agent.agent_uid.clone();
        let a2 = no_wb_agent.agent_uid.clone();
        move |conn| {
            conn.execute(
                "INSERT INTO project_memberships (
                    project_id, subject_uid, subject_kind, role,
                    allow_export, allow_delete_own, allow_shared_layout, granted_actions
                 ) VALUES
                 (?1, ?2, 'agent', 'editor', 1, 1, 0, '[\"workbooks\"]'),
                 (?1, ?3, 'agent', 'editor', 0, 0, 0, '[\"tasks\"]')",
                params![proj_a_id, &a1, &a2],
            )?;
            Ok(())
        }
    })
    .await
    .expect("grant memberships");

    // Verify ZERO web sessions exist anywhere in SQLite!
    let session_count: i64 = pool
        .read(|conn| {
            conn.query_row("SELECT COUNT(*) FROM sessions", [], |r| r.get(0))
                .map_err(Into::into)
        })
        .await
        .expect("count sessions");
    assert_eq!(session_count, 0, "T133 must run with zero web sessions");

    let caller = ext
        .verify_rest_caller(&wb_tok.raw_token_once, Some("en"), "req-auth-1", Some(now))
        .await
        .expect("auth wb caller");
    let no_wb_caller = ext
        .verify_rest_caller(
            &no_wb_tok.raw_token_once,
            Some("en"),
            "req-auth-2",
            Some(now),
        )
        .await
        .expect("auth no-wb caller");

    // ------------------------------------------------------------------------
    // 1. Unauthorized project (404), missing grant (403), missing approval (403 APPROVAL_REQUIRED)
    // ------------------------------------------------------------------------
    let unauth = ext
        .list_workbooks(&caller, &proj_b.project_uid, None, None)
        .await;
    assert!(matches!(unauth, Err(ExternalOpsError::NotFound(_))));

    let no_grant = ext
        .list_workbooks(&no_wb_caller, &proj_a.project_uid, None, None)
        .await;
    assert!(matches!(no_grant, Err(ExternalOpsError::Forbidden(_))));

    let no_apr = ext
        .create_workbook(
            &caller,
            "req-wb-deny",
            &proj_a.project_uid,
            ExtCreateWorkbookInput {
                name: "Blocked Budget".to_owned(),
                date_system: None,
                approval_uid: None,
                preauth_uid: None,
            },
            Some(now),
        )
        .await;
    assert!(matches!(no_apr, Err(ExternalOpsError::ApprovalRequired(_))));

    let empty_list = ext
        .list_workbooks(&caller, &proj_a.project_uid, None, None)
        .await
        .expect("list empty workbooks");
    assert!(empty_list.items.is_empty());

    // ------------------------------------------------------------------------
    // 2. Create workbook with verified single-use human approval_uid (then verify replay rejected!)
    // ------------------------------------------------------------------------
    seed_approval(
        &pool,
        proj_a_id,
        &proj_a.project_uid,
        "pln-t133-1",
        "apr-t133-1",
        "approved",
        Some("human"),
        now,
    )
    .await;

    let wb = ext
        .create_workbook(
            &caller,
            "req-wb-create",
            &proj_a.project_uid,
            ExtCreateWorkbookInput {
                name: "Q4 Headless Budget".to_owned(),
                date_system: Some("1900".to_owned()),
                approval_uid: Some("apr-t133-1".to_owned()),
                preauth_uid: None,
            },
            Some(now),
        )
        .await
        .expect("create workbook");
    assert_eq!(wb.name, "Q4 Headless Budget");
    assert_eq!(wb.sheets.len(), 1);
    let sheet1_uid = wb.sheets[0].sheet_uid.clone();
    let sheet1_name = wb.sheets[0].name.clone();

    // Replaying consumed approval_uid -> 403 APPROVAL_REQUIRED
    let replay = ext
        .create_workbook(
            &caller,
            "req-wb-replay",
            &proj_a.project_uid,
            ExtCreateWorkbookInput {
                name: "Replay WB".to_owned(),
                date_system: None,
                approval_uid: Some("apr-t133-1".to_owned()),
                preauth_uid: None,
            },
            Some(now + 1000),
        )
        .await;
    assert!(matches!(replay, Err(ExternalOpsError::ApprovalRequired(_))));

    // Seed active preauth for remaining headless workbook ops
    seed_preauth(
        &pool,
        proj_a_id,
        &proj_a.project_uid,
        "pre-t133-wb",
        &wb_agent.agent_uid,
        "[\"workbooks\"]",
        now,
    )
    .await;

    // ------------------------------------------------------------------------
    // 3. Create sheet + list sheets
    // ------------------------------------------------------------------------
    let created_sheet = ext
        .create_workbook_sheet(
            &caller,
            "req-sh-1",
            &proj_a.project_uid,
            &wb.workbook_uid,
            ExtCreateSheetInput {
                name: Some("Summary".to_owned()),
                tab_color: Some("#16a34a".to_owned()),
                approval_uid: None,
                preauth_uid: Some("pre-t133-wb".to_owned()),
            },
            Some(now),
        )
        .await
        .expect("create Summary sheet");
    let summary_uid = created_sheet.sheet.sheet_uid.clone();

    let sheets = ext
        .list_workbook_sheets(&caller, &proj_a.project_uid, &wb.workbook_uid)
        .await
        .expect("list sheets");
    assert_eq!(sheets.sheets.len(), 2);
    let v_after_sheet = sheets.current_version;

    // ------------------------------------------------------------------------
    // 4. Write range + append rows + format range + set formulas + stale 409 conflict
    // ------------------------------------------------------------------------
    let m_write = ext
        .write_workbook_range(
            &caller,
            "req-wr-1",
            &proj_a.project_uid,
            &wb.workbook_uid,
            ExtWriteRangeInput {
                sheet_uid: Some(sheet1_uid.clone()),
                range: Some("A1:C3".to_owned()),
                values: Some(vec![
                    vec![json!("Item"), json!("Qty"), json!("Price")],
                    vec![json!("Server"), json!(2), json!(500)],
                    vec![json!("License"), json!(5), json!(100)],
                ]),
                expected_version: Some(v_after_sheet),
                preauth_uid: Some("pre-t133-wb".to_owned()),
                ..Default::default()
            },
            Some(now),
        )
        .await
        .expect("write initial matrix");
    assert!(m_write.version > v_after_sheet);

    // Stale expected_version -> 409 VERSION_CONFLICT (zero overwrite!)
    let stale_write = ext
        .write_workbook_range(
            &caller,
            "req-wr-stale",
            &proj_a.project_uid,
            &wb.workbook_uid,
            ExtWriteRangeInput {
                sheet_uid: Some(sheet1_uid.clone()),
                range: Some("B2".to_owned()),
                values: Some(vec![vec![json!(9999)]]),
                expected_version: Some(v_after_sheet),
                preauth_uid: Some("pre-t133-wb".to_owned()),
                ..Default::default()
            },
            Some(now),
        )
        .await;
    assert!(matches!(
        stale_write,
        Err(ExternalOpsError::VersionConflict { current_version }) if current_version == m_write.version
    ));

    // Append row 4 cleanly at A4:C4
    let m_append = ext
        .append_workbook_rows(
            &caller,
            "req-app-1",
            &proj_a.project_uid,
            &wb.workbook_uid,
            ExtAppendRowsInput {
                sheet_uid: Some(sheet1_uid.clone()),
                sheet_name: None,
                start_col: Some(0),
                rows: vec![vec![json!("Support"), json!(3), json!(200)]],
                expected_version: Some(m_write.version),
                label: Some("append support row".to_owned()),
                approval_uid: None,
                preauth_uid: Some("pre-t133-wb".to_owned()),
            },
            Some(now),
        )
        .await
        .expect("append row");
    assert_eq!(m_append.appended_range, "A4:C4");
    assert_eq!(m_append.start_row, 3);

    // Format range C2:C4 (number_format preserving values) & A1:C1 (bold style)
    let m_fmt = ext
        .format_workbook_range(
            &caller,
            "req-fmt-1",
            &proj_a.project_uid,
            &wb.workbook_uid,
            ExtFormatRangeInput {
                sheet_uid: Some(sheet1_uid.clone()),
                sheet_name: None,
                range: "C2:C4".to_owned(),
                number_format: Some("#,##0.00".to_owned()),
                style: Some(json!({ "bold": true })),
                expected_version: Some(m_append.version),
                label: None,
                approval_uid: None,
                preauth_uid: Some("pre-t133-wb".to_owned()),
            },
            Some(now),
        )
        .await
        .expect("format range");

    // Set formulas on Sheet1 (D2:D5) and cross-sheet formula on Summary!B2
    let m_f1 = ext
        .set_workbook_formulas(
            &caller,
            "req-f-1",
            &proj_a.project_uid,
            &wb.workbook_uid,
            ExtSetFormulasInput {
                sheet_uid: Some(sheet1_uid.clone()),
                sheet_name: None,
                formulas: vec![
                    ExtFormulaCellInput {
                        address: "D2".to_owned(),
                        formula: "=B2*C2".to_owned(),
                        number_format: Some("#,##0.00".to_owned()),
                    },
                    ExtFormulaCellInput {
                        address: "D3".to_owned(),
                        formula: "=B3*C3".to_owned(),
                        number_format: Some("#,##0.00".to_owned()),
                    },
                    ExtFormulaCellInput {
                        address: "D4".to_owned(),
                        formula: "=B4*C4".to_owned(),
                        number_format: Some("#,##0.00".to_owned()),
                    },
                    ExtFormulaCellInput {
                        address: "D5".to_owned(),
                        formula: "=SUM(D2:D4)".to_owned(),
                        number_format: Some("#,##0.00".to_owned()),
                    },
                ],
                expected_version: Some(m_fmt.version),
                label: Some("line totals".to_owned()),
                approval_uid: None,
                preauth_uid: Some("pre-t133-wb".to_owned()),
            },
            Some(now),
        )
        .await
        .expect("set sheet1 formulas");

    let m_f2 = ext
        .set_workbook_formulas(
            &caller,
            "req-f-2",
            &proj_a.project_uid,
            &wb.workbook_uid,
            ExtSetFormulasInput {
                sheet_uid: Some(summary_uid.clone()),
                sheet_name: None,
                formulas: vec![ExtFormulaCellInput {
                    address: "B2".to_owned(),
                    formula: format!("={sheet1_name}!D5"),
                    number_format: Some("#,##0.00".to_owned()),
                }],
                expected_version: Some(m_f1.version),
                label: Some("summary cross-sheet link".to_owned()),
                approval_uid: None,
                preauth_uid: Some("pre-t133-wb".to_owned()),
            },
            Some(now),
        )
        .await
        .expect("set summary formula");

    // ------------------------------------------------------------------------
    // 5. Headless WorkbookJobService recalc + Range read + Readback verification
    // ------------------------------------------------------------------------
    let recalc = ext
        .recalc_workbook(
            &caller,
            "req-recalc-1",
            &proj_a.project_uid,
            &wb.workbook_uid,
            ExtRecalcWorkbookInput {
                expected_version: Some(m_f2.version),
                idempotency_key: Some("t133-recalc-key-1".to_owned()),
                approval_uid: None,
                preauth_uid: Some("pre-t133-wb".to_owned()),
            },
            Some(now),
        )
        .await
        .expect("headless recalc");
    assert_eq!(recalc.status, "succeeded");
    let v_after_recalc = recalc.published_version.unwrap_or(m_f2.version);
    assert!(v_after_recalc >= m_f2.version);

    let read_res = ext
        .read_workbook_range(
            &caller,
            &proj_a.project_uid,
            &wb.workbook_uid,
            ExtReadRangeInput {
                sheet_uid: Some(sheet1_uid.clone()),
                sheet_name: None,
                range: "A1:D5".to_owned(),
            },
        )
        .await
        .expect("read A1:D5");
    assert_eq!(read_res.rows.len(), 5);
    // B2 was NOT overwritten by stale write (still 2)
    assert_eq!(read_res.rows[1][1], json!(2.0));
    // D5 = 2*500 + 5*100 + 3*200 = 2100
    assert_eq!(read_res.rows[4][3], json!(2100.0));

    let verify_res = ext
        .verify_workbook_readback(
            &caller,
            &proj_a.project_uid,
            &wb.workbook_uid,
            ExtVerifyWorkbookInput {
                checks: vec![
                    ExtWorkbookReadbackCheck {
                        sheet_uid: Some(sheet1_uid.clone()),
                        sheet_name: None,
                        address: "D5".to_owned(),
                        expected_display: None,
                        expected_number: Some(2100.0),
                        expected_formula: Some("=SUM(D2:D4)".to_owned()),
                        expected_number_format: Some("#,##0.00".to_owned()),
                    },
                    ExtWorkbookReadbackCheck {
                        sheet_uid: Some(summary_uid.clone()),
                        sheet_name: None,
                        address: "B2".to_owned(),
                        expected_display: None,
                        expected_number: Some(2100.0),
                        expected_formula: Some(format!("={sheet1_name}!D5")),
                        expected_number_format: None,
                    },
                    ExtWorkbookReadbackCheck {
                        sheet_uid: Some(sheet1_uid.clone()),
                        sheet_name: None,
                        address: "C2".to_owned(),
                        expected_display: None,
                        expected_number: Some(500.0),
                        expected_formula: None,
                        expected_number_format: Some("#,##0.00".to_owned()),
                    },
                ],
                fail_on_formula_errors: true,
            },
        )
        .await
        .expect("verify readback");
    assert!(verify_res.ok, "verify failed: {:?}", verify_res);
    assert_eq!(verify_res.passed_count, 3);
    assert_eq!(verify_res.failed_count, 0);
    assert!(verify_res.formula_error_cells.is_empty());

    // ------------------------------------------------------------------------
    // 6. Save version + list versions
    // ------------------------------------------------------------------------
    let saved_v = ext
        .save_workbook_version(
            &caller,
            "req-ver-1",
            &proj_a.project_uid,
            &wb.workbook_uid,
            ExtSaveVersionInput {
                label: Some("Q4 Final Snapshot".to_owned()),
                expected_version: Some(v_after_recalc),
                approval_uid: None,
                preauth_uid: Some("pre-t133-wb".to_owned()),
            },
            Some(now),
        )
        .await
        .expect("save version");
    assert_eq!(saved_v.version.version, v_after_recalc + 1);
    assert_eq!(saved_v.version.label.as_deref(), Some("Q4 Final Snapshot"));
    assert!(saved_v.version.is_full_snapshot);

    let versions = ext
        .list_workbook_versions(&caller, &proj_a.project_uid, &wb.workbook_uid)
        .await
        .expect("list versions");
    assert_eq!(versions.current_version, saved_v.version.version);
    assert!(
        versions
            .versions
            .iter()
            .any(|v| v.version == saved_v.version.version
                && v.label.as_deref() == Some("Q4 Final Snapshot"))
    );

    // ------------------------------------------------------------------------
    // 7. Export XLSX (calamine + OOXML verified editable!) & PDF + allow_export deny
    // ------------------------------------------------------------------------
    let xlsx_exp = ext
        .export_workbook(
            &caller,
            "req-exp-xlsx",
            &proj_a.project_uid,
            &wb.workbook_uid,
            ExtExportWorkbookInput {
                format: "xlsx".to_owned(),
                sheet_uid: None,
                print_area: None,
                locale: Some("en".to_owned()),
            },
            Some(now),
        )
        .await
        .expect("export xlsx");
    assert_eq!(xlsx_exp.format, "xlsx");
    assert_eq!(xlsx_exp.calamine_verified, Some(true));
    assert_eq!(xlsx_exp.sheet_count, Some(2));
    assert!(xlsx_exp.formula_count.unwrap_or(0) >= 5);
    assert!(xlsx_exp.size_bytes > 1000);
    assert!(xlsx_exp.content_base64.starts_with("UEsDB")); // PK\x03\x04 ZIP header

    let pdf_exp = ext
        .export_workbook(
            &caller,
            "req-exp-pdf",
            &proj_a.project_uid,
            &wb.workbook_uid,
            ExtExportWorkbookInput {
                format: "pdf".to_owned(),
                sheet_uid: Some(sheet1_uid.clone()),
                print_area: Some("A1:D5".to_owned()),
                locale: Some("zh-CN".to_owned()),
            },
            Some(now),
        )
        .await
        .expect("export pdf");
    assert_eq!(pdf_exp.format, "pdf");
    assert!(pdf_exp.page_count.unwrap_or(0) >= 1);
    assert!(pdf_exp.content_base64.starts_with("JVBERi0")); // %PDF- header

    // Revoke allow_export -> export MUST fail 403 FORBIDDEN
    pool.write({
        let a1 = wb_agent.agent_uid.clone();
        move |conn| {
            conn.execute(
                "UPDATE project_memberships SET allow_export = 0 WHERE project_id = ?1 AND subject_uid = ?2",
                params![proj_a_id, &a1],
            )?;
            Ok(())
        }
    })
    .await
    .expect("disable allow_export");

    let exp_denied = ext
        .export_workbook(
            &caller,
            "req-exp-deny",
            &proj_a.project_uid,
            &wb.workbook_uid,
            ExtExportWorkbookInput {
                format: "xlsx".to_owned(),
                sheet_uid: None,
                print_area: None,
                locale: None,
            },
            Some(now),
        )
        .await;
    assert!(matches!(exp_denied, Err(ExternalOpsError::Forbidden(_))));

    let _ = fs::remove_dir_all(&dir);
}

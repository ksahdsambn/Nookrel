//! T127 Adapter Tests: AI Workbook Operations (PRD §8.2) — Selection Range Edit,
//! Append Rows, Formula & Style Updates, Create Sheet, Zero-Write Preview,
//! Stale-Plan `VersionConflict` Rejection, Re-preview, Background Recalc,
//! Untouched-Cell Verbatim Preservation + Readback Verification, and Headless
//! XLSX/PDF Export with OOXML Readback Inspection.

use nookrel_adapters::ai_change_plans::AiChangePlanService;
use nookrel_adapters::ai_workbooks::{
    AiAppendCellSpec, AiCellEditSpec, AiFormulaCellSpec, AiWorkbookError, AiWorkbookOp,
    AiWorkbookService, CommitWorkbookOpsInput, ExportWorkbookAiInput, PreviewWorkbookOpsInput,
};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::edit_lock::EditLockService;
use nookrel_adapters::projects::{CreateProjectInput, ProjectService};
use nookrel_adapters::workbooks::{CellPatchInput, WorkbookService, workbook_resource_key};
use nookrel_domain::workbook_calc::DateSystem;
use rusqlite::params;
use serde_json::json;
use std::fs;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_dir(label: &str) -> crate::test_support::TempDirGuard {
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join(format!("nookrel-t127-adapter-{label}-{suffix}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    crate::test_support::TempDirGuard::from_existing(dir)
}

fn wall_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(1_750_000_000_000)
}

async fn seed_user(pool: &Arc<DbPool>, user_uid: &str, username: &str, team_role: &str) -> i64 {
    let uid = user_uid.to_owned();
    let uname = username.to_owned();
    let unorm = username.to_ascii_lowercase();
    let tr = team_role.to_owned();
    let now = wall_now_ms().to_string();
    pool.write(move |conn| {
        conn.execute(
            "INSERT OR IGNORE INTO root_team (
                id, team_uid, name, initialized_at, init_token_hash, recovery_code_hash, recovery_used
             ) VALUES (1, 'team-t127', 'T127 Team', ?1, 'init-hash', 'rec-hash', 0)",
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
            params![id, tr, now],
        )?;
        Ok(id)
    })
    .await
    .expect("seed user")
}

#[tokio::test]
async fn t127_workbook_ai_ops_conflict_repreview_commit_recalc_and_xlsx_export() {
    let dir = temp_dir("core");
    let pool = DbPool::open(&dir.join("nookrel.sqlite"), 1, 32).expect("open pool");
    let projects = ProjectService::new(pool.clone());
    let edit_lock = EditLockService::new(pool.clone());
    let workbooks = WorkbookService::new(pool.clone());
    let change_plans = AiChangePlanService::new(pool.clone());
    let ai_wb = AiWorkbookService::new(
        pool.clone(),
        change_plans,
        edit_lock.clone(),
        dir.join("wb-artifacts"),
    );

    let alice_id = seed_user(&pool, "usr-alice-127", "alice127", "root_admin").await;
    let now = wall_now_ms();
    let proj = projects
        .create_blank_project(
            alice_id,
            "usr-alice-127",
            "req-p127",
            CreateProjectInput {
                name: "T127 AI Workbooks Project".to_owned(),
                description: "AI workbook ops & export".to_owned(),
                icon: "sheet".to_owned(),
                color: "#047857".to_owned(),
                owner_user_id: Some(alice_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now,
        )
        .await
        .expect("create project");
    let puid = proj.project_uid.clone();

    let wb = workbooks
        .create_workbook(
            puid.clone(),
            "Q4 Budget".to_owned(),
            DateSystem::Date1900,
            "usr-alice-127".to_owned(),
            now,
        )
        .await
        .expect("create workbook");
    let wb_uid = wb.workbook_uid.clone();
    let sheet_uid = wb.sheets[0].sheet_uid.clone();

    // Seed initial cells including E5 ("KEEP_UNTOUCHED") far outside the AI edit range.
    let res_key = workbook_resource_key(&wb_uid);
    let lease = edit_lock
        .acquire_lease(&res_key, "usr-alice-127", "human", 60_000, now)
        .await
        .expect("acquire lease");
    let seeded = workbooks
        .patch_cells(
            &edit_lock,
            puid.clone(),
            wb_uid.clone(),
            "usr-alice-127".to_owned(),
            Some(lease.lease_token.clone()),
            wb.current_version,
            vec![
                CellPatchInput {
                    sheet_uid: sheet_uid.clone(),
                    row: 0,
                    col: 0,
                    input: Some("Item".to_owned()),
                    number_format: None,
                    style: None,
                },
                CellPatchInput {
                    sheet_uid: sheet_uid.clone(),
                    row: 0,
                    col: 1,
                    input: Some("Cost".to_owned()),
                    number_format: None,
                    style: None,
                },
                CellPatchInput {
                    sheet_uid: sheet_uid.clone(),
                    row: 1,
                    col: 0,
                    input: Some("Server".to_owned()),
                    number_format: None,
                    style: None,
                },
                CellPatchInput {
                    sheet_uid: sheet_uid.clone(),
                    row: 1,
                    col: 1,
                    input: Some("100".to_owned()),
                    number_format: None,
                    style: None,
                },
                CellPatchInput {
                    sheet_uid: sheet_uid.clone(),
                    row: 4,
                    col: 4,
                    input: Some("KEEP_UNTOUCHED".to_owned()),
                    number_format: None,
                    style: Some(json!({ "italic": true })),
                },
            ],
            Some("seed".to_owned()),
            now + 10,
        )
        .await
        .expect("seed cells");
    edit_lock
        .release_lease(&res_key, &lease.lease_token)
        .await
        .expect("release seed lease");

    // -------------------------------------------------------------------------
    // 1. Out-of-range EditSelection MUST be rejected!
    // -------------------------------------------------------------------------
    let bad_range = ai_wb
        .preview_workbook_ops(
            "usr-alice-127",
            true,
            "req-bad-rng",
            &puid,
            &wb_uid,
            PreviewWorkbookOpsInput {
                title: Some("Bad Range".to_owned()),
                idempotency_key: None,
                ops: vec![AiWorkbookOp::EditSelection {
                    sheet_uid: sheet_uid.clone(),
                    range_a1: "A2:B2".to_owned(),
                    cells: vec![AiCellEditSpec {
                        cell_ref: "E5".to_owned(),
                        input: Some("OVERWRITE".to_owned()),
                        number_format: None,
                        style: None,
                    }],
                }],
            },
        )
        .await
        .expect_err("out-of-range edit must be rejected");
    assert!(matches!(bad_range, AiWorkbookError::InvalidInput(_)));

    // -------------------------------------------------------------------------
    // 2. Preview all §8.2 ops (edit_selection + append_rows + set_formulas + set_styles + create_sheet)
    //    STRICT ZERO workbook writes!
    // -------------------------------------------------------------------------
    let prev = ai_wb
        .preview_workbook_ops(
            "usr-alice-127",
            true,
            "req-wb-prev",
            &puid,
            &wb_uid,
            PreviewWorkbookOpsInput {
                title: Some("Q4 Budget AI Update".to_owned()),
                idempotency_key: Some("idem-wb-127".to_owned()),
                ops: vec![
                    AiWorkbookOp::EditSelection {
                        sheet_uid: sheet_uid.clone(),
                        range_a1: "A2:B2".to_owned(),
                        cells: vec![AiCellEditSpec {
                            cell_ref: "B2".to_owned(),
                            input: Some("150".to_owned()),
                            number_format: None,
                            style: None,
                        }],
                    },
                    AiWorkbookOp::AppendRows {
                        sheet_uid: sheet_uid.clone(),
                        rows: vec![vec![
                            AiAppendCellSpec {
                                col: Some(0),
                                input: Some("CDN".to_owned()),
                                number_format: None,
                                style: None,
                            },
                            AiAppendCellSpec {
                                col: Some(1),
                                input: Some("50".to_owned()),
                                number_format: None,
                                style: None,
                            },
                        ]],
                    },
                    AiWorkbookOp::SetFormulas {
                        sheet_uid: sheet_uid.clone(),
                        cells: vec![AiFormulaCellSpec {
                            cell_ref: "B7".to_owned(),
                            formula: "=SUM(B2,B6)".to_owned(),
                            number_format: Some("$#,##0.00".to_owned()),
                        }],
                    },
                    AiWorkbookOp::SetStyles {
                        sheet_uid: sheet_uid.clone(),
                        range_a1: "B2:B2".to_owned(),
                        style: json!({ "bold": true }),
                        number_format: Some("$#,##0.00".to_owned()),
                    },
                    AiWorkbookOp::CreateSheet {
                        name: "Summary".to_owned(),
                        tab_color: Some("#2563eb".to_owned()),
                    },
                ],
            },
        )
        .await
        .expect("preview workbook ops");
    assert_eq!(prev.op_plan.bound_version, seeded.version);
    assert!(!prev.op_plan.is_stale);

    let wb_after_prev = workbooks
        .get_workbook(puid.clone(), wb_uid.clone())
        .await
        .expect("get wb after preview");
    assert_eq!(
        wb_after_prev.current_version, seeded.version,
        "preview MUST NOT mutate workbook"
    );
    assert_eq!(wb_after_prev.sheets.len(), 1);

    // -------------------------------------------------------------------------
    // 3. Mutate a cell after preview -> old plan MUST fail with 409 VERSION_CONFLICT!
    // -------------------------------------------------------------------------
    let lease2 = edit_lock
        .acquire_lease(&res_key, "usr-alice-127", "human", 60_000, now + 50)
        .await
        .expect("lease2");
    let bumped = workbooks
        .patch_cells(
            &edit_lock,
            puid.clone(),
            wb_uid.clone(),
            "usr-alice-127".to_owned(),
            Some(lease2.lease_token.clone()),
            seeded.version,
            vec![CellPatchInput {
                sheet_uid: sheet_uid.clone(),
                row: 1,
                col: 0,
                input: Some("Server-Prod".to_owned()),
                number_format: None,
                style: None,
            }],
            Some("manual-concurrent-edit".to_owned()),
            now + 60,
        )
        .await
        .expect("manual concurrent edit");
    edit_lock
        .release_lease(&res_key, &lease2.lease_token)
        .await
        .expect("release lease2");

    let stale_view = ai_wb
        .get_op_plan(
            "usr-alice-127",
            true,
            &puid,
            &wb_uid,
            &prev.op_plan.op_plan_uid,
        )
        .await
        .expect("get stale plan");
    assert!(stale_view.is_stale);
    assert_eq!(stale_view.current_version, bumped.version);

    let conflict_err = ai_wb
        .commit_workbook_ops(
            "usr-alice-127",
            true,
            "req-stale-commit",
            &puid,
            &wb_uid,
            &prev.op_plan.op_plan_uid,
            CommitWorkbookOpsInput {
                confirmed: true,
                ..CommitWorkbookOpsInput::default()
            },
        )
        .await
        .expect_err("stale plan must be blocked with VersionConflict");
    assert!(matches!(
        conflict_err,
        AiWorkbookError::VersionConflict {
            bound_version,
            current_version,
            ..
        } if bound_version == seeded.version && current_version == bumped.version
    ));

    // -------------------------------------------------------------------------
    // 4. Re-preview -> Commit + Background Recalc + Readback & Untouched Verification
    // -------------------------------------------------------------------------
    let refreshed = ai_wb
        .repreview_workbook_ops(
            "usr-alice-127",
            true,
            "req-wb-reprev",
            &puid,
            &wb_uid,
            &prev.op_plan.op_plan_uid,
        )
        .await
        .expect("repreview");
    assert!(!refreshed.is_stale);
    assert_eq!(refreshed.bound_version, bumped.version);

    let committed = ai_wb
        .commit_workbook_ops(
            "usr-alice-127",
            true,
            "req-wb-commit",
            &puid,
            &wb_uid,
            &prev.op_plan.op_plan_uid,
            CommitWorkbookOpsInput {
                confirmed: true,
                run_recalc: true,
                ..CommitWorkbookOpsInput::default()
            },
        )
        .await
        .expect("commit refreshed plan");
    assert!(
        committed.untouched_verified,
        "untouched cells (incl. E5) MUST stay byte-identical!"
    );
    assert!(committed.readback_verified);
    let b7 = committed
        .readback_cells
        .iter()
        .find(|c| c.cell_ref == "B7")
        .expect("B7 readback");
    assert_eq!(b7.formula.as_deref(), Some("=SUM(B2,B6)"));
    assert!(
        b7.display_text.contains("200"),
        "expected B7 evaluated sum 200, got '{}'",
        b7.display_text
    );
    assert_eq!(b7.number_format.as_deref(), Some("$#,##0.00"));

    let b2 = committed
        .readback_cells
        .iter()
        .find(|c| c.cell_ref == "B2")
        .expect("B2 readback");
    assert_eq!(b2.style, Some(json!({ "bold": true })));

    // -------------------------------------------------------------------------
    // 5. Headless XLSX & PDF Export with OOXML Readback Inspection
    // -------------------------------------------------------------------------
    let xlsx_res = ai_wb
        .export_and_verify_workbook(
            "usr-alice-127",
            true,
            &puid,
            &wb_uid,
            ExportWorkbookAiInput {
                format: "xlsx".to_owned(),
                verify_readback: true,
            },
        )
        .await
        .expect("headless xlsx export");
    assert!(xlsx_res.readback_verified);
    assert_eq!(xlsx_res.inspected_sheet_count, 2);
    assert!(xlsx_res.inspected_formula_count >= 1);
    assert!(xlsx_res.byte_len > 0);
    assert!(!xlsx_res.base64_data.is_empty());

    let pdf_res = ai_wb
        .export_and_verify_workbook(
            "usr-alice-127",
            true,
            &puid,
            &wb_uid,
            ExportWorkbookAiInput {
                format: "pdf".to_owned(),
                verify_readback: true,
            },
        )
        .await
        .expect("headless pdf export");
    assert!(pdf_res.readback_verified);
    assert!(pdf_res.byte_len > 0);
}

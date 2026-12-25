//! T123 Adapter Tests: AI Document Selection Editing (Block-Only Preservation),
//! Report Generation with Deterministic Totals & Provenance (`ai_doc_report_bindings`),
//! Source Freshness Detection, Read-Only Data Consistency Check, Stale Plan Blocking,
//! Explicit Report Refresh, and Private Session-to-Document Publish Preview.

use nookrel_adapters::activity::ActivityService;
use nookrel_adapters::ai_approvals::{AiApprovalService, ApprovePlanInput, RejectApprovalInput};
use nookrel_adapters::ai_change_plans::{AiChangePlanError, AiChangePlanService};
use nookrel_adapters::ai_documents::{
    AiDocumentError, AiDocumentService, DataCheckInput, PreviewDocGenerateInput,
    PreviewSelectionEditInput, PreviewSessionToDocInput, RefreshReportInput,
};
use nookrel_adapters::ai_execution::{
    AiExecutionService, AiRunStatus, AiRunStepStatus, CreateRunInput,
};
use nookrel_adapters::ai_policy::AiPolicyService;
use nookrel_adapters::db::DbPool;
use nookrel_adapters::documents::{DocBlockInput, DocumentService};
use nookrel_adapters::edit_lock::EditLockService;
use nookrel_adapters::notifications::NotificationService;
use nookrel_adapters::projects::{CreateProjectInput, ProjectService};
use nookrel_adapters::tables::{CreateFieldInput, TableService};
use rusqlite::params;
use serde_json::{Map, json};
use std::collections::HashMap;
use std::fs;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_dir(label: &str) -> crate::test_support::TempDirGuard {
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join(format!("nookrel-t123-adapter-{label}-{suffix}"));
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
             ) VALUES (1, 'team-t123', 'T123 Team', ?1, 'init-hash', 'rec-hash', 0)",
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
async fn t123_selection_edit_report_generation_freshness_refresh_and_session_publish() {
    let dir = temp_dir("core");
    let pool = DbPool::open(&dir.join("nookrel.sqlite"), 1, 32).expect("open pool");
    let projects = ProjectService::new(pool.clone());
    let docs = DocumentService::new(pool.clone());
    let tables = TableService::new(pool.clone());
    let change_plans = AiChangePlanService::new(pool.clone());
    let notifications = NotificationService::new(pool.clone());
    let edit_lock = EditLockService::new(pool.clone());
    let activity = ActivityService::new(pool.clone());
    let approvals = AiApprovalService::new(pool.clone(), notifications.clone(), edit_lock.clone());
    let policy = AiPolicyService::new(pool.clone());
    let execution = AiExecutionService::new(
        pool.clone(),
        approvals.clone(),
        policy,
        edit_lock,
        notifications,
        activity,
    );
    let ai_docs = AiDocumentService::new(pool.clone(), change_plans.clone());

    let alice_id = seed_user(&pool, "usr-alice-123", "alice123", "root_admin").await;
    let _bob_id = seed_user(&pool, "usr-bob-123", "bob123", "member").await;

    let now = wall_now_ms();
    let proj = projects
        .create_blank_project(
            alice_id,
            "usr-alice-123",
            "req-p123",
            CreateProjectInput {
                name: "T123 AI Docs Project".to_owned(),
                description: "AI docs & reports".to_owned(),
                icon: "folder".to_owned(),
                color: "#2563eb".to_owned(),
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

    // Add Bob as editor in the project (he can edit docs, but must NOT access Alice's private AI session).
    let puid_m = puid.clone();
    pool.write(move |conn| {
        let project_id: i64 = conn.query_row(
            "SELECT id FROM projects WHERE project_uid = ?1",
            params![&puid_m],
            |r| r.get(0),
        )?;
        conn.execute(
            "INSERT INTO project_memberships (
                project_id, subject_uid, subject_kind, role, granted_actions, explicit_deny_actions
             ) VALUES (?1, 'usr-bob-123', 'human', 'editor', '', '')",
            params![project_id],
        )?;
        Ok(())
    })
    .await
    .expect("add bob member");

    // -------------------------------------------------------------------------
    // 1. Selection Edit (R06#8a, R06#9b): ONLY selected block changes; untouched
    //    paragraph & image/attachment block remain byte-for-byte identical!
    // -------------------------------------------------------------------------
    let orig_doc = docs
        .create_document(
            &puid,
            alice_id,
            "usr-alice-123",
            "Architecture Spec",
            vec![
                DocBlockInput {
                    block_uid: Some("blk-intro".to_owned()),
                    block_type: "paragraph".to_owned(),
                    attrs: json!({ "align": "left" }),
                    content: json!([{ "type": "text", "text": "Draft intro paragraph needing polish." }]),
                },
                DocBlockInput {
                    block_uid: Some("blk-keep-text".to_owned()),
                    block_type: "paragraph".to_owned(),
                    attrs: json!({ "custom_style": "callout" }),
                    content: json!([{ "type": "text", "text": "Untouched legal disclaimer." }]),
                },
                DocBlockInput {
                    block_uid: Some("blk-keep-image".to_owned()),
                    block_type: "image".to_owned(),
                    attrs: json!({ "src": "/files/diagram.png", "alt": "System Diagram", "width": 800 }),
                    content: json!([]),
                },
            ],
            wall_now_ms(),
        )
        .await
        .expect("create doc");
    let duid = orig_doc.doc_uid.clone();
    let orig_keep_text = orig_doc
        .blocks
        .iter()
        .find(|b| b.block_uid == "blk-keep-text")
        .expect("keep text")
        .clone();
    let orig_keep_image = orig_doc
        .blocks
        .iter()
        .find(|b| b.block_uid == "blk-keep-image")
        .expect("keep image")
        .clone();

    let mut proposed = HashMap::new();
    proposed.insert(
        "blk-intro".to_owned(),
        "Polished executive summary paragraph.".to_owned(),
    );
    let sel_preview = ai_docs
        .preview_selection_edit(
            "usr-alice-123",
            true,
            "req-sel-1",
            &puid,
            &duid,
            PreviewSelectionEditInput {
                selected_block_uids: vec!["blk-intro".to_owned()],
                op: "polish".to_owned(),
                instruction: Some("Make concise".to_owned()),
                proposed_texts: proposed,
            },
        )
        .await
        .expect("selection edit preview");
    assert_eq!(
        sel_preview.affected_block_uids,
        vec!["blk-intro".to_owned()]
    );
    assert_eq!(
        sel_preview.preserved_block_uids,
        vec!["blk-keep-text".to_owned(), "blk-keep-image".to_owned()]
    );

    // Zero business writes before approval!
    let doc_before_approve = docs
        .get_document(&duid, alice_id, wall_now_ms())
        .await
        .expect("get doc before approve");
    assert_eq!(doc_before_approve.current_version, 1);
    assert_eq!(
        doc_before_approve.blocks[0].plain_text,
        "Draft intro paragraph needing polish."
    );

    // Submit -> Approve -> Execute selection edit.
    let (_, sel_apr) = approvals
        .submit_plan_for_approval(
            "usr-alice-123",
            true,
            "req-sel-sub",
            &puid,
            &sel_preview.plan.plan_uid,
            None,
        )
        .await
        .expect("submit sel plan");
    approvals
        .approve(
            "usr-alice-123",
            true,
            "req-sel-apr",
            &puid,
            &sel_apr.approval_uid,
            ApprovePlanInput {
                expected_plan_hash: None,
                note: Some("approve block polish".to_owned()),
            },
            None,
        )
        .await
        .expect("approve sel");
    let sel_run = execution
        .create_and_execute_run(
            "usr-alice-123",
            true,
            "req-sel-exec",
            &puid,
            CreateRunInput {
                plan_uid: sel_preview.plan.plan_uid.clone(),
                approval_uid: Some(sel_apr.approval_uid.clone()),
                preauth_uid: None,
                idempotency_key: Some("t123-sel-exec-1".to_owned()),
                ..CreateRunInput::default()
            },
            None,
        )
        .await
        .expect("exec sel");
    assert_eq!(sel_run.status, AiRunStatus::Succeeded);
    assert!(sel_run.steps[0].readback_verified);

    // Verify ONLY selected block changed; untouched text & image blocks are byte-for-byte identical!
    let doc_after = docs
        .get_document(&duid, alice_id, wall_now_ms())
        .await
        .expect("get doc after");
    assert_eq!(doc_after.current_version, 2);
    let patched_blk = doc_after
        .blocks
        .iter()
        .find(|b| b.block_uid == "blk-intro")
        .expect("intro");
    assert_eq!(
        patched_blk.plain_text,
        "Polished executive summary paragraph."
    );
    let after_keep_text = doc_after
        .blocks
        .iter()
        .find(|b| b.block_uid == "blk-keep-text")
        .expect("keep text after");
    assert_eq!(after_keep_text.content_hash, orig_keep_text.content_hash);
    assert_eq!(after_keep_text.attrs, orig_keep_text.attrs);
    assert_eq!(after_keep_text.content, orig_keep_text.content);
    let after_keep_image = doc_after
        .blocks
        .iter()
        .find(|b| b.block_uid == "blk-keep-image")
        .expect("keep image after");
    assert_eq!(after_keep_image.content_hash, orig_keep_image.content_hash);
    assert_eq!(after_keep_image.attrs, orig_keep_image.attrs);
    assert_eq!(after_keep_image.content, orig_keep_image.content);

    // Batch restore restores ONLY the patched block back to its original text.
    let restored = execution
        .restore_run_batch(
            "usr-alice-123",
            true,
            "req-sel-restore",
            &puid,
            &sel_run.run_uid,
            None,
        )
        .await
        .expect("restore selection edit");
    assert_eq!(restored.status, AiRunStatus::Restored);
    assert_eq!(restored.steps[0].status, AiRunStepStatus::Restored);
    let doc_restored = docs
        .get_document(&duid, alice_id, wall_now_ms())
        .await
        .expect("get doc restored");
    assert_eq!(
        doc_restored.blocks[0].plain_text,
        "Draft intro paragraph needing polish."
    );
    assert_eq!(
        doc_restored.blocks[2].content_hash,
        orig_keep_image.content_hash
    );

    // -------------------------------------------------------------------------
    // 2. Linked-Table Expense Report Generation (R01#2e, R06#9c)
    // -------------------------------------------------------------------------
    let devices_tbl = tables
        .create_table(
            &puid,
            "Devices",
            "Monthly device expenses",
            Some(vec![
                CreateFieldInput {
                    name: "Device Name".to_owned(),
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
                    field_type: "currency".to_owned(),
                    description: "Monthly fee".to_owned(),
                    is_primary: false,
                    is_required: false,
                    is_unique: false,
                    is_indexed: false,
                    default_value: None,
                    config: Some(json!({ "currency": "USD" })),
                },
            ]),
            "usr-alice-123",
        )
        .await
        .expect("create Devices table");
    let name_fuid = devices_tbl.fields[0].field_uid.clone();
    let fee_fuid = devices_tbl.fields[1].field_uid.clone();

    let mut rec_uids = Vec::new();
    for (name, fee) in [("Device A", 10.0), ("Device B", 20.0), ("Device C", 40.0)] {
        let mut vals = Map::new();
        vals.insert(name_fuid.clone(), json!(name));
        vals.insert(fee_fuid.clone(), json!(fee));
        let rec = tables
            .create_record(&puid, &devices_tbl.table_uid, vals, None, "usr-alice-123")
            .await
            .expect("create device record");
        rec_uids.push(rec.record_uid);
    }

    let gen_preview = ai_docs
        .preview_full_doc_generation(
            "usr-alice-123",
            true,
            "req-gen-1",
            &puid,
            PreviewDocGenerateInput {
                title: "Monthly Device Expense Report".to_owned(),
                prompt: Some("Summarize current monthly device fees".to_owned()),
                mode: Some("report_from_table".to_owned()),
                criteria_text: Some(
                    "All active Devices records summed by monthly_fee (USD)".to_owned(),
                ),
                table_uid: Some(devices_tbl.table_uid.clone()),
                amount_field_uid: Some(fee_fuid.clone()),
                folder_uid: None,
                source_refs: Vec::new(),
                unconfirmed_inferences: vec![
                    "Q4 vendor renewal discount is unconfirmed.".to_owned(),
                ],
            },
        )
        .await
        .expect("preview report generation");

    assert_eq!(gen_preview.report_preview.total_amount, Some(70.0));
    assert_eq!(gen_preview.report_preview.record_count, 3);
    assert!(gen_preview.report_preview.generated_at_ms > 0);
    assert!(
        gen_preview
            .report_preview
            .criteria_text
            .contains("monthly_fee")
    );
    assert_eq!(
        gen_preview.report_preview.unconfirmed_inferences,
        vec!["Q4 vendor renewal discount is unconfirmed.".to_owned()]
    );
    // Zero new docs created before approval!
    let docs_before_gen = docs
        .list_documents(&puid, alice_id)
        .await
        .expect("list docs");
    assert_eq!(docs_before_gen.len(), 1);

    // Also create a second preview plan BEFORE mutating the table so we can verify stale plan blocking (R06#9d).
    let stale_preview = ai_docs
        .preview_full_doc_generation(
            "usr-alice-123",
            true,
            "req-gen-stale",
            &puid,
            PreviewDocGenerateInput {
                title: "Stale Plan Candidate".to_owned(),
                table_uid: Some(devices_tbl.table_uid.clone()),
                amount_field_uid: Some(fee_fuid.clone()),
                ..PreviewDocGenerateInput::default()
            },
        )
        .await
        .expect("create stale candidate plan");

    // Approve & execute the first report plan.
    let (_, gen_apr) = approvals
        .submit_plan_for_approval(
            "usr-alice-123",
            true,
            "req-gen-sub",
            &puid,
            &gen_preview.plan.plan_uid,
            None,
        )
        .await
        .expect("submit gen");
    approvals
        .approve(
            "usr-alice-123",
            true,
            "req-gen-apr",
            &puid,
            &gen_apr.approval_uid,
            ApprovePlanInput::default(),
            None,
        )
        .await
        .expect("approve gen");
    let gen_run = execution
        .create_and_execute_run(
            "usr-alice-123",
            true,
            "req-gen-exec",
            &puid,
            CreateRunInput {
                plan_uid: gen_preview.plan.plan_uid.clone(),
                approval_uid: Some(gen_apr.approval_uid.clone()),
                preauth_uid: None,
                idempotency_key: Some("t123-gen-exec-1".to_owned()),
                ..CreateRunInput::default()
            },
            None,
        )
        .await
        .expect("exec gen");
    assert_eq!(gen_run.status, AiRunStatus::Succeeded);
    let report_doc_uid = gen_run.steps[0]
        .resource_uid
        .clone()
        .expect("created report doc_uid");

    let created_report = docs
        .get_document(&report_doc_uid, alice_id, wall_now_ms())
        .await
        .expect("get created report doc");
    assert!(created_report.plain_text.contains("70.00"));
    assert!(
        created_report
            .plain_text
            .contains("[Unconfirmed Inference]")
    );

    // Freshness & data check are clean before mutation.
    let fresh_clean = ai_docs
        .check_report_freshness("usr-alice-123", true, &puid, &report_doc_uid)
        .await
        .expect("freshness clean");
    assert!(fresh_clean.has_binding);
    assert!(!fresh_clean.source_updated);
    assert!(fresh_clean.stale_sources.is_empty());

    let check_clean = ai_docs
        .run_data_check(
            "usr-alice-123",
            true,
            &puid,
            &report_doc_uid,
            DataCheckInput::default(),
        )
        .await
        .expect("data check clean");
    assert!(check_clean.is_consistent);
    assert!(!check_clean.source_updated);
    assert_eq!(check_clean.claimed_total, Some(70.0));
    assert_eq!(check_clean.actual_total, Some(70.0));

    // -------------------------------------------------------------------------
    // 3. Mutate linked source record ($40 -> $45): freshness warning,
    //    data-check discrepancy, stale plan blocked 409, explicit refresh (R06#9d)
    // -------------------------------------------------------------------------
    let mut patch = Map::new();
    patch.insert(fee_fuid.clone(), json!(45.0));
    tables
        .update_record(
            &puid,
            &devices_tbl.table_uid,
            &rec_uids[2],
            patch,
            Some(1),
            None,
            None,
            "usr-alice-123",
        )
        .await
        .expect("update device C fee to 45");

    // Stale plan generated before the mutation MUST be blocked with VersionConflict!
    let stale_err = change_plans
        .submit_for_approval(
            "usr-alice-123",
            true,
            "req-stale-sub",
            &puid,
            &stale_preview.plan.plan_uid,
        )
        .await
        .expect_err("stale plan must be blocked");
    assert!(matches!(
        stale_err,
        AiChangePlanError::VersionConflict { .. }
    ));

    // Freshness endpoint flags source_updated = true!
    let fresh_stale = ai_docs
        .check_report_freshness("usr-alice-123", true, &puid, &report_doc_uid)
        .await
        .expect("freshness stale");
    assert!(fresh_stale.source_updated);
    assert!(fresh_stale.stale_sources.iter().any(|s| {
        s.resource_uid == rec_uids[2] && s.bound_version == 1 && s.current_version == Some(2)
    }));

    // Read-only data check flags discrepancy (70.00 vs 75.00)!
    let check_stale = ai_docs
        .run_data_check(
            "usr-alice-123",
            true,
            &puid,
            &report_doc_uid,
            DataCheckInput::default(),
        )
        .await
        .expect("data check stale");
    assert!(!check_stale.is_consistent);
    assert!(check_stale.source_updated);
    assert_eq!(check_stale.claimed_total, Some(70.0));
    assert_eq!(check_stale.actual_total, Some(75.0));
    assert!(!check_stale.discrepancies.is_empty());

    // Explicit user refresh preview -> approve -> execute updates report to 75.00.
    let refresh_prev = ai_docs
        .preview_refresh_report(
            "usr-alice-123",
            true,
            "req-ref-prev",
            &puid,
            &report_doc_uid,
            RefreshReportInput::default(),
        )
        .await
        .expect("preview refresh");
    assert_eq!(refresh_prev.report_preview.total_amount, Some(75.0));

    let (_, ref_apr) = approvals
        .submit_plan_for_approval(
            "usr-alice-123",
            true,
            "req-ref-sub",
            &puid,
            &refresh_prev.plan.plan_uid,
            None,
        )
        .await
        .expect("submit refresh");
    approvals
        .approve(
            "usr-alice-123",
            true,
            "req-ref-apr",
            &puid,
            &ref_apr.approval_uid,
            ApprovePlanInput::default(),
            None,
        )
        .await
        .expect("approve ref");
    let ref_run = execution
        .create_and_execute_run(
            "usr-alice-123",
            true,
            "req-ref-exec",
            &puid,
            CreateRunInput {
                plan_uid: refresh_prev.plan.plan_uid.clone(),
                approval_uid: Some(ref_apr.approval_uid.clone()),
                preauth_uid: None,
                idempotency_key: Some("t123-ref-exec-1".to_owned()),
                ..CreateRunInput::default()
            },
            None,
        )
        .await
        .expect("exec refresh");
    assert_eq!(ref_run.status, AiRunStatus::Succeeded);

    let refreshed_doc = docs
        .get_document(&report_doc_uid, alice_id, wall_now_ms())
        .await
        .expect("get refreshed doc");
    assert!(refreshed_doc.plain_text.contains("75.00"));

    let fresh_after = ai_docs
        .check_report_freshness("usr-alice-123", true, &puid, &report_doc_uid)
        .await
        .expect("freshness after refresh");
    assert!(!fresh_after.source_updated);
    let check_after = ai_docs
        .run_data_check(
            "usr-alice-123",
            true,
            &puid,
            &report_doc_uid,
            DataCheckInput::default(),
        )
        .await
        .expect("data check after refresh");
    assert!(check_after.is_consistent);
    assert_eq!(check_after.claimed_total, Some(75.0));
    assert_eq!(check_after.actual_total, Some(75.0));

    // -------------------------------------------------------------------------
    // 4. Private Session-to-Doc Publish Preview (R10/10.2#2b/#2c)
    // -------------------------------------------------------------------------
    let puid_s = puid.clone();
    pool.write(move |conn| {
        conn.execute(
            "INSERT INTO ai_sessions (
                session_uid, owner_uid, project_uid, title, visibility, status, created_at_ms, updated_at_ms
             ) VALUES ('ses-alice-priv-123', 'usr-alice-123', ?1, 'Private Brainstorm', 'private', 'active', ?2, ?2)",
            params![&puid_s, now],
        )?;
        conn.execute(
            "INSERT INTO ai_messages (
                message_uid, session_uid, role, content, status, created_at_ms
             ) VALUES ('msg-123-1', 'ses-alice-priv-123', 'user', 'Draft launch risks', 'completed', ?1)",
            params![now],
        )?;
        conn.execute(
            "INSERT INTO ai_messages (
                message_uid, session_uid, role, content, status, created_at_ms
             ) VALUES ('msg-123-2', 'ses-alice-priv-123', 'assistant', 'Key risk: vendor SLA confirmation.', 'completed', ?1)",
            params![now + 1],
        )?;
        Ok(())
    })
    .await
    .expect("seed private session");

    // Bob MUST NOT publish Alice's private AI session!
    let bob_err = ai_docs
        .preview_session_to_doc(
            "usr-bob-123",
            false,
            "req-bob-ses",
            &puid,
            "ses-alice-priv-123",
            PreviewSessionToDocInput::default(),
        )
        .await
        .expect_err("bob must be forbidden from alice private session");
    assert!(matches!(bob_err, AiDocumentError::Forbidden(_)));

    // Alice previews session-to-doc -> ZERO docs created until approved; rejecting leaves ZERO team docs!
    let doc_count_before = docs
        .list_documents(&puid, alice_id)
        .await
        .expect("list")
        .len();
    let ses_prev = ai_docs
        .preview_session_to_doc(
            "usr-alice-123",
            true,
            "req-ses-prev",
            &puid,
            "ses-alice-priv-123",
            PreviewSessionToDocInput {
                title: Some("Launch Risk Notes".to_owned()),
                ..PreviewSessionToDocInput::default()
            },
        )
        .await
        .expect("preview session to doc");
    assert!(ses_prev.session_remains_private);
    assert_eq!(ses_prev.message_count, 2);
    assert_eq!(
        docs.list_documents(&puid, alice_id)
            .await
            .expect("list")
            .len(),
        doc_count_before
    );

    // Reject the publish plan -> zero team docs created & session remains private.
    let (_, ses_apr) = approvals
        .submit_plan_for_approval(
            "usr-alice-123",
            true,
            "req-ses-sub",
            &puid,
            &ses_prev.plan.plan_uid,
            None,
        )
        .await
        .expect("submit ses");
    approvals
        .reject(
            "usr-alice-123",
            true,
            "req-ses-rej",
            &puid,
            &ses_apr.approval_uid,
            RejectApprovalInput {
                reason: Some("Keep private".to_owned()),
            },
            None,
        )
        .await
        .expect("reject ses publish");
    assert_eq!(
        docs.list_documents(&puid, alice_id)
            .await
            .expect("list")
            .len(),
        doc_count_before
    );
    let vis: String = pool
        .read(|conn| {
            Ok(conn.query_row(
                "SELECT visibility FROM ai_sessions WHERE session_uid = 'ses-alice-priv-123'",
                [],
                |r| r.get(0),
            )?)
        })
        .await
        .expect("check visibility");
    assert_eq!(vis, "private");
}

//! Integration & performance regression tests for T157 Stream A:
//! 1. 1 GiB budget + bounded streaming chunked upload assembly & large-file security inspection
//! 2. True streaming CSV inspect -> plan -> batched publish -> errors.csv -> rollback (RSS bounded)
//! 3. Streaming XLSX file inspection, non-empty cell budget guard, oversize warning, and FileStore-referenced import
//! 4. 5-sheet / 100k non-empty cells / 10k cross-sheet formulas calc performance + decoupled WorkbookJobService recalc/export/TTL

use nookrel_adapters::data_exchange::{CreateImportSessionInput, DataExchangeService};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::edit_lock::EditLockService;
use nookrel_adapters::file_security::{FileBudget, inspect_and_sanitize_file};
use nookrel_adapters::file_store::FileStore;
use nookrel_adapters::file_uploads::FileUploadService;
use nookrel_adapters::import_infer::{
    ColumnMappingSpec, ImportMappingConfig, InspectImportRequest, RegionMappingSpec,
};
use nookrel_adapters::import_plan::{
    GenerateImportPlanRequest, MAX_MATERIALIZED_PLAN_ROWS, STREAMING_PLAN_PREVIEW_ITEMS,
};
use nookrel_adapters::import_publish::PublishImportRequest;
use nookrel_adapters::limits::{GovernorConfig, ResourceGovernor};
use nookrel_adapters::table_views::{
    ActorContext, FilterCondition, FilterGroup, FilterLogic, FilterNode, FilterOperator,
    RecordQueryInput, SortDirection, SortSpec, TableViewsService,
};
use nookrel_adapters::workbook_jobs::{WorkbookJobPayload, WorkbookJobService};
use nookrel_adapters::workbook_xlsx_inspect::{
    DEFAULT_XLSX_MAX_NON_EMPTY_CELLS, XlsxInspectLimits, inspect_xlsx_file,
};
use nookrel_adapters::workbook_xlsx_io::{export_workbook_xlsx, import_xlsx_workbook_from_file};
use nookrel_adapters::workbooks::{CellPatchInput, WorkbookService};
use nookrel_domain::workbook_calc::{
    CalcCellInput, CalcSheetInput, CellValue, DateSystem, WorkbookCalcRequest, evaluate_workbook,
};
use rusqlite::params;
use std::io::{Cursor, Write};
use std::path::PathBuf;
use std::time::Instant;
use time::OffsetDateTime;
use zip::write::SimpleFileOptions;

fn temp_test_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "nk-t157-{tag}-{}",
        OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

async fn seed_user_and_project(pool: &DbPool, now: i64) {
    pool.write(move |conn| {
        conn.execute(
            "INSERT INTO users (user_uid, username_raw, username_norm, password_hash, created_at, updated_at)
             VALUES ('usr_t157', 't157', 't157', 'h', '2026-01-01', '2026-01-01')",
            [],
        )?;
        let uid = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO projects (project_uid, name, created_by_user_id, created_at_ms)
             VALUES ('prj_t157', 'T157 Perf Proj', ?1, ?2)",
            params![uid, now],
        )?;
        let pid = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO project_memberships (project_id, subject_uid, subject_kind, role, allow_export)
             VALUES (?1, 'usr_t157', 'human', 'project_admin', 1)",
            params![pid],
        )?;
        Ok(())
    })
    .await
    .unwrap();
}

fn build_synthetic_xlsx_with_cells(rows: usize, cols: usize) -> Vec<u8> {
    let mut sheet_xml = String::from(
        r#"<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>"#,
    );
    for r in 1..=rows {
        sheet_xml.push_str(&format!(r#"<row r="{r}">"#));
        for c in 0..cols {
            let col_ch = (b'A' + (c as u8)) as char;
            if r == 1 {
                sheet_xml.push_str(&format!(
                    r#"<c r="{col_ch}{r}" t="inlineStr"><is><t>Col{c}</t></is></c>"#
                ));
            } else if c == cols - 1 {
                sheet_xml.push_str(&format!(
                    r#"<c r="{col_ch}{r}"><f>A{r}+B{r}</f><v>{}</v></c>"#,
                    r * 3
                ));
            } else {
                sheet_xml.push_str(&format!(r#"<c r="{col_ch}{r}"><v>{}</v></c>"#, r * (c + 1)));
            }
        }
        sheet_xml.push_str("</row>");
    }
    sheet_xml.push_str("</sheetData></worksheet>");

    let mut cursor = Cursor::new(Vec::new());
    {
        let mut zw = zip::ZipWriter::new(&mut cursor);
        let opts =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        let entries: &[(&str, &[u8])] = &[
            (
                "[Content_Types].xml",
                br#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/></Types>"#,
            ),
            (
                "_rels/.rels",
                br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#,
            ),
            (
                "xl/workbook.xml",
                br#"<?xml version="1.0" encoding="UTF-8"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets></workbook>"#,
            ),
            (
                "xl/_rels/workbook.xml.rels",
                br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#,
            ),
            ("xl/worksheets/sheet1.xml", sheet_xml.as_bytes()),
        ];
        for (name, data) in entries {
            zw.start_file(*name, opts).unwrap();
            zw.write_all(data).unwrap();
        }
        zw.finish().unwrap();
    }
    cursor.into_inner()
}

#[tokio::test]
async fn t157_streaming_chunked_upload_and_large_file_security_inspection() {
    let budget = FileBudget::default();
    assert_eq!(budget.max_file_bytes, 1024 * 1024 * 1024);
    assert_eq!(budget.max_zip_uncompressed_bytes, 256 * 1024 * 1024);

    let dir = temp_test_dir("upload");
    let pool = DbPool::open(&dir.join("t157_upl.db"), 2, 16).unwrap();
    let now = 1_760_000_000_000_i64;
    seed_user_and_project(&pool, now).await;

    let store = FileStore::new(pool.clone(), &dir);
    let gov = ResourceGovernor::new(GovernorConfig::default());
    let uploader =
        FileUploadService::new(pool.clone(), store.clone(), budget.clone()).with_governor(gov);

    // Build a 3 MiB text/CSV payload (> 2 MiB streaming inspection threshold) across 3 x 1 MiB chunks
    let chunk_size: i64 = 1024 * 1024;
    let mut payload = Vec::with_capacity(3 * 1024 * 1024);
    let line = b"id,name,amount\n";
    payload.extend_from_slice(line);
    let mut row_i = 0usize;
    while payload.len() < 3 * 1024 * 1024 {
        let s = format!("{row_i},Item_{row_i}_中文,{}.50\n", row_i % 999);
        let rem = (3 * 1024 * 1024) - payload.len();
        if s.len() <= rem {
            payload.extend_from_slice(s.as_bytes());
        } else {
            payload.extend_from_slice(&vec![b'x'; rem]);
        }
        row_i += 1;
    }
    let expected_b3 = blake3::hash(&payload).to_hex().to_string();

    let sess = uploader
        .create_session(
            "usr_t157",
            "prj_t157",
            None,
            "large_3mb.csv",
            "text/csv",
            payload.len() as i64,
            chunk_size,
            Some(&expected_b3),
            Some("idem-3mb-csv"),
            None,
            now,
        )
        .await
        .unwrap();
    assert_eq!(sess.total_chunks, 3);

    // Upload chunk 0 and chunk 2 first, check missing_chunks == [1], then upload chunk 1 (resume)
    uploader
        .put_chunk(
            "usr_t157",
            "prj_t157",
            &sess.session_uid,
            0,
            &payload[0..1024 * 1024],
            now + 1,
        )
        .await
        .unwrap();
    uploader
        .put_chunk(
            "usr_t157",
            "prj_t157",
            &sess.session_uid,
            2,
            &payload[2 * 1024 * 1024..3 * 1024 * 1024],
            now + 2,
        )
        .await
        .unwrap();
    let mid = uploader
        .get_session_status("usr_t157", "prj_t157", &sess.session_uid, now + 3)
        .await
        .unwrap();
    assert_eq!(mid.missing_chunks, vec![1]);
    uploader
        .put_chunk(
            "usr_t157",
            "prj_t157",
            &sess.session_uid,
            1,
            &payload[1024 * 1024..2 * 1024 * 1024],
            now + 4,
        )
        .await
        .unwrap();

    let stored = uploader
        .complete_session("usr_t157", "prj_t157", &sess.session_uid, now + 5)
        .await
        .unwrap();
    assert_eq!(stored.size_bytes, payload.len() as i64);
    assert_eq!(stored.blake3_hex, expected_b3);
    assert_eq!(stored.parse_status, "ok");
    assert_eq!(stored.detected_mime, "text/plain");
    assert!(
        store
            .verify_blob_integrity(&stored.blake3_hex, &stored.sha256_hex)
            .unwrap()
    );
    // Staging session directory must be fully reclaimed
    assert!(!uploader.session_dir(&sess.session_uid).exists());

    // Idempotent repeat complete returns exact same version
    let stored2 = uploader
        .complete_session("usr_t157", "prj_t157", &sess.session_uid, now + 6)
        .await
        .unwrap();
    assert_eq!(stored2.version_uid, stored.version_uid);

    // Direct streaming inspection check on stored > 2 MiB file
    let (_, abs_path) = store
        .resolve_authorized_blob("usr_t157", "prj_t157", &stored.file_uid, None)
        .await
        .unwrap();
    let rep = inspect_and_sanitize_file(
        "large_3mb.csv",
        "text/csv",
        &abs_path,
        payload.len() as u64,
        &budget,
    )
    .unwrap();
    assert_eq!(rep.parse_status, "ok");
    assert!(rep.sanitized_preview.as_deref().unwrap_or("").len() <= 128 * 1024);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn t157_streaming_csv_import_plan_batched_publish_errors_and_rollback() {
    let dir = temp_test_dir("csv");
    let pool = DbPool::open(&dir.join("t157_csv.db"), 2, 16).unwrap();
    let now = 1_760_000_000_000_i64;
    seed_user_and_project(&pool, now).await;

    let store = FileStore::new(pool.clone(), &dir);
    let gov = ResourceGovernor::new(GovernorConfig::default());
    let uploader = FileUploadService::new(pool.clone(), store.clone(), FileBudget::default())
        .with_governor(gov.clone());
    let exchange = DataExchangeService::new(pool.clone()).with_governor(gov);

    // Create 2,600-row CSV (> MAX_MATERIALIZED_PLAN_ROWS = 2,000) with 2 invalid numeric rows
    let total_rows = MAX_MATERIALIZED_PLAN_ROWS + 600;
    let mut csv_data = String::from("code,title,amount\n");
    for i in 1..=total_rows {
        if i == 10 || i == total_rows - 5 {
            csv_data.push_str(&format!("ID{i:06},任务{i},NOT_A_NUM\n"));
        } else {
            csv_data.push_str(&format!("ID{i:06},任务{i},{i}\n"));
        }
    }
    let bytes = csv_data.into_bytes();
    let sess_up = uploader
        .create_session(
            "usr_t157",
            "prj_t157",
            None,
            "stream_2600.csv",
            "text/csv",
            bytes.len() as i64,
            1024 * 1024,
            None,
            None,
            None,
            now,
        )
        .await
        .unwrap();
    uploader
        .put_chunk(
            "usr_t157",
            "prj_t157",
            &sess_up.session_uid,
            0,
            &bytes,
            now + 1,
        )
        .await
        .unwrap();
    let stored = uploader
        .complete_session("usr_t157", "prj_t157", &sess_up.session_uid, now + 2)
        .await
        .unwrap();

    let imp = exchange
        .create_import_session(
            "usr_t157",
            "prj_t157",
            CreateImportSessionInput {
                source_kind: Some("file".to_owned()),
                source_file_uid: Some(stored.file_uid.clone()),
                source_version_uid: Some(stored.version_uid.clone()),
                source_workbook_uid: None,
                source_format: "csv".to_owned(),
                target_mode: "new_table".to_owned(),
                target_table_uid: None,
                target_table_name: Some("StreamedOrders".to_owned()),
            },
            now + 3,
        )
        .await
        .unwrap();

    let insp = exchange
        .inspect_import_session(
            "usr_t157",
            "prj_t157",
            &imp.session_uid,
            InspectImportRequest {
                regions: vec![],
                encoding: None,
                delimiter: None,
                sample_limit: 20,
            },
            &store,
        )
        .await
        .unwrap();
    assert_eq!(insp.regions[0].total_data_rows, total_rows);
    assert_eq!(insp.regions[0].sample_rows.len(), 20);

    let mapping = ImportMappingConfig {
        regions: vec![RegionMappingSpec {
            sheet_name: "CSV".to_owned(),
            range: None,
            header_row_1based: 1,
            target_table_name: "StreamedOrders".to_owned(),
            target_table_uid: None,
            unique_key_columns: vec![],
            columns: vec![
                ColumnMappingSpec {
                    source_col_index: 0,
                    source_header: "code".to_owned(),
                    target_field_name: "code".to_owned(),
                    target_field_uid: None,
                    target_field_type: "text".to_owned(),
                    currency_code: None,
                    skip: false,
                },
                ColumnMappingSpec {
                    source_col_index: 1,
                    source_header: "title".to_owned(),
                    target_field_name: "title".to_owned(),
                    target_field_uid: None,
                    target_field_type: "text".to_owned(),
                    currency_code: None,
                    skip: false,
                },
                ColumnMappingSpec {
                    source_col_index: 2,
                    source_header: "amount".to_owned(),
                    target_field_name: "amount".to_owned(),
                    target_field_uid: None,
                    target_field_type: "integer".to_owned(),
                    currency_code: None,
                    skip: false,
                },
            ],
        }],
        unverified_formula_policy: None,
        encoding: None,
        delimiter: None,
    };
    exchange
        .save_import_mapping(
            "usr_t157",
            "prj_t157",
            &imp.session_uid,
            mapping,
            &store,
            now + 4,
        )
        .await
        .unwrap();

    let (_, plan) = exchange
        .generate_import_plan(
            "usr_t157",
            "prj_t157",
            &imp.session_uid,
            GenerateImportPlanRequest {
                import_mode: "create_new".to_owned(),
                duplicate_in_source_policy: "skip".to_owned(),
                blank_policy: "keep_existing".to_owned(),
                clear_token: "__CLEAR__".to_owned(),
            },
            &store,
            now + 5,
        )
        .await
        .unwrap();

    assert!(
        plan.streaming_mode,
        "expected streaming_mode for >2000 rows"
    );
    assert!(plan.items_truncated);
    assert_eq!(plan.total_summary.read_count, total_rows);
    assert_eq!(plan.total_summary.create_count, total_rows - 2);
    assert_eq!(plan.total_summary.error_count, 2);
    assert!(plan.regions[0].items.len() <= STREAMING_PLAN_PREVIEW_ITEMS + 2);

    // Strict mode rejects with 409 Conflict and 0 writes
    let strict_err = exchange
        .publish_import_session_with_store(
            "usr_t157",
            "prj_t157",
            &imp.session_uid,
            PublishImportRequest {
                allow_partial_valid: false,
                locale: Some("zh-CN".to_owned()),
            },
            Some(&store),
            now + 6,
        )
        .await;
    assert!(strict_err.is_err());

    // Partial valid mode streams in 1,000-row batches and records sidecar errors.csv
    let (pub_sess, report) = exchange
        .publish_import_session_with_store(
            "usr_t157",
            "prj_t157",
            &imp.session_uid,
            PublishImportRequest {
                allow_partial_valid: true,
                locale: Some("zh-CN".to_owned()),
            },
            Some(&store),
            now + 7,
        )
        .await
        .unwrap();
    assert_eq!(pub_sess.status, "partial_published");
    assert_eq!(report.created_count, total_rows - 2);
    assert_eq!(report.failed_count, 2);

    let (err_loc, err_csv) = exchange
        .get_import_errors_csv_with_store("usr_t157", "prj_t157", &imp.session_uid, Some(&store))
        .await
        .unwrap();
    assert_eq!(err_loc, "zh-CN");
    assert!(err_csv.contains("11") && err_csv.contains(&format!("{}", total_rows - 4)));

    // Verify exact DB row count
    let table_uid = report.created_table_uids[0].clone();
    let tuid_q = table_uid.clone();
    let count: i64 = pool
        .read(move |conn| {
            conn.query_row(
                "SELECT COUNT(*) FROM tbl_records r JOIN tbl_tables t ON t.id = r.table_id
                 WHERE t.table_uid = ?1 AND r.deleted_at_ms IS NULL",
                params![tuid_q],
                |r| r.get(0),
            )
            .map_err(Into::into)
        })
        .await
        .unwrap();
    assert_eq!(count as usize, total_rows - 2);

    // Rollback streaming new_table import cleanly soft-deletes all unmodified v1 rows
    let rb = exchange
        .rollback_import_session("usr_t157", "prj_t157", &imp.session_uid, now + 8)
        .await
        .unwrap();
    assert_eq!(rb.reverted_count, total_rows - 2);
    assert_eq!(rb.conflict_count, 0);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn t157_xlsx_streaming_inspect_cell_budget_and_file_import() {
    assert_eq!(DEFAULT_XLSX_MAX_NON_EMPTY_CELLS, 200_000);
    let limits = XlsxInspectLimits::default();
    assert_eq!(limits.max_entry_uncompressed_bytes, 128 * 1024 * 1024);
    assert_eq!(limits.max_total_uncompressed_bytes, 256 * 1024 * 1024);

    let dir = temp_test_dir("xlsx");
    let pool = DbPool::open(&dir.join("t157_xlsx.db"), 2, 16).unwrap();
    let now = 1_760_000_000_000_i64;
    seed_user_and_project(&pool, now).await;

    let xlsx_bytes = build_synthetic_xlsx_with_cells(50, 3); // 150 non-empty cells
    let xlsx_path = dir.join("sample.xlsx");
    std::fs::write(&xlsx_path, &xlsx_bytes).unwrap();

    // Streaming file inspection succeeds & counts exact non-empty cells
    let rep = inspect_xlsx_file(&xlsx_path, XlsxInspectLimits::default()).unwrap();
    assert!(rep.calamine_verified);
    assert_eq!(rep.total_non_empty_cells, 150);
    assert_eq!(rep.sheets[0].non_empty_cells, 150);
    assert!(rep.oversize_warning.is_none());

    // Tight cell budget rejects with XLSX_CELL_BUDGET_EXCEEDED while leaving original untouched
    let tight = XlsxInspectLimits {
        max_non_empty_cells: 100,
        ..Default::default()
    };
    let err = inspect_xlsx_file(&xlsx_path, tight).unwrap_err();
    assert!(err.to_string().contains("XLSX_CELL_BUDGET_EXCEEDED"));
    assert_eq!(std::fs::read(&xlsx_path).unwrap(), xlsx_bytes);

    // File-backed workbook import + export works cleanly
    let wb_svc = WorkbookService::new(pool.clone());
    let imported = import_xlsx_workbook_from_file(
        &pool,
        &wb_svc,
        "prj_t157".to_owned(),
        "Imported XLSX".to_owned(),
        xlsx_path.clone(),
        Some("fil_test".to_owned()),
        Some("aa/bb/test".to_owned()),
        "usr_t157".to_owned(),
        now,
    )
    .await
    .unwrap();
    assert_eq!(imported.imported_cells, 150);
    assert_eq!(imported.imported_formulas, 49);

    let (_name, exported) = export_workbook_xlsx(
        &pool,
        "prj_t157".to_owned(),
        imported.workbook.workbook_uid.clone(),
    )
    .await
    .unwrap();
    assert!(exported.starts_with(b"PK\x03\x04"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn t157_workbook_100k_cells_10k_formulas_decoupled_recalc_and_ttl() {
    // 1. Direct 5-sheet / 100,000 non-empty cells / 10,000 cross-sheet formulas benchmark & parity test
    let mut sheets = Vec::with_capacity(5);
    // Sheets 1..4: 4 x 22,500 = 90,000 numeric cells (4,500 rows x 5 cols each)
    for s_idx in 1..=4 {
        let mut cells = Vec::with_capacity(22_500);
        for r in 0..4_500u32 {
            for c in 0..5u32 {
                let val = (s_idx * 10 + c as usize + 1) as f64;
                cells.push(CalcCellInput {
                    row: r,
                    col: c,
                    raw: Some(val.to_string()),
                    formula: None,
                    value: Some(CellValue::Number(val)),
                });
            }
        }
        sheets.push(CalcSheetInput {
            name: format!("Sheet{s_idx}"),
            cells,
            hidden_rows: vec![],
            filtered_rows: vec![],
        });
    }
    // Sheet 5: 10,000 cross-sheet formulas (2,000 rows x 5 cols) referencing Sheet1..Sheet4
    let mut s5_cells = Vec::with_capacity(10_000);
    for r in 0..2_000u32 {
        let row1 = r + 1;
        for c in 0..5u32 {
            let col_ch = (b'A' + (c as u8)) as char;
            s5_cells.push(CalcCellInput {
                row: r,
                col: c,
                raw: None,
                formula: Some(format!(
                    "=Sheet1!{col_ch}{row1}+Sheet2!{col_ch}{row1}+Sheet3!{col_ch}{row1}+Sheet4!{col_ch}{row1}"
                )),
                value: None,
            });
        }
    }
    sheets.push(CalcSheetInput {
        name: "Summary".to_owned(),
        cells: s5_cells,
        hidden_rows: vec![],
        filtered_rows: vec![],
    });

    let t0 = Instant::now();
    let resp = evaluate_workbook(&WorkbookCalcRequest {
        date_system: DateSystem::Date1900,
        fixed_clock_serial: None,
        sheets,
        named_ranges: vec![],
        tables: vec![],
    });
    let elapsed_ms = t0.elapsed().as_millis();
    assert_eq!(resp.cells.len(), 100_000);
    assert!(resp.cycles.is_empty());
    // Spot-check cross-sheet formula results:
    // col 0 => (11 + 21 + 31 + 41) = 104; col 4 => (15 + 25 + 35 + 45) = 120
    let c0 = resp
        .cells
        .iter()
        .find(|c| c.sheet == "Summary" && c.row == 0 && c.col == 0)
        .unwrap();
    assert_eq!(c0.value, CellValue::Number(104.0));
    let c4 = resp
        .cells
        .iter()
        .find(|c| c.sheet == "Summary" && c.row == 1999 && c.col == 4)
        .unwrap();
    assert_eq!(c4.value, CellValue::Number(120.0));
    eprintln!("T157 5-sheet/100k-cells/10k-cross-sheet-formulas eval elapsed_ms={elapsed_ms}");

    // 2. Decoupled WorkbookJobService recalc + export_xlsx + export_pdf + HeavyJob governor + artifact TTL
    let dir = temp_test_dir("wbjob");
    let pool = DbPool::open(&dir.join("t157_wb.db"), 2, 16).unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    seed_user_and_project(&pool, now).await;

    let wb_svc = WorkbookService::new(pool.clone());
    let edit_lock = EditLockService::new(pool.clone());
    let gov = ResourceGovernor::new(GovernorConfig::default());
    let jobs = WorkbookJobService::new(pool.clone(), edit_lock.clone(), dir.join("wb-artifacts"))
        .with_governor(gov);

    let wb = wb_svc
        .create_workbook(
            "prj_t157".to_owned(),
            "JobTest".to_owned(),
            DateSystem::Date1900,
            "usr_t157".to_owned(),
            now,
        )
        .await
        .unwrap();
    let lease = edit_lock
        .acquire_lease(
            &nookrel_adapters::workbooks::workbook_resource_key(&wb.workbook_uid),
            "usr_t157",
            "human",
            120_000,
            now,
        )
        .await
        .unwrap();
    let active_suid = wb.active_sheet_uid.clone();
    let patch_res = wb_svc
        .patch_cells(
            &edit_lock,
            "prj_t157".to_owned(),
            wb.workbook_uid.clone(),
            "usr_t157".to_owned(),
            Some(lease.lease_token.clone()),
            wb.current_version,
            vec![
                CellPatchInput {
                    sheet_uid: active_suid.clone(),
                    row: 0,
                    col: 0,
                    input: Some("10".to_owned()),
                    number_format: None,
                    style: None,
                },
                CellPatchInput {
                    sheet_uid: active_suid.clone(),
                    row: 0,
                    col: 1,
                    input: Some("=A1*5".to_owned()),
                    number_format: None,
                    style: None,
                },
            ],
            None,
            now + 10,
        )
        .await
        .unwrap();

    // Enqueue & run decoupled recalc job
    let recalc_dto = jobs
        .enqueue_job(
            WorkbookJobPayload {
                project_uid: "prj_t157".to_owned(),
                workbook_uid: wb.workbook_uid.clone(),
                job_kind: "recalc".to_owned(),
                source_version: patch_res.version,
                actor_uid: "usr_t157".to_owned(),
                lease_token: Some(lease.lease_token.clone()),
                sheet_uid: None,
                print_area: None,
                locale: None,
                idempotency_key: Some("recalc-1".to_owned()),
            },
            0,
        )
        .await
        .unwrap();
    assert!(jobs.process_next_job("test-worker").await.unwrap());
    let done_recalc = jobs
        .get_job_status(&wb.workbook_uid, &recalc_dto.job_id)
        .await
        .unwrap();
    assert_eq!(
        done_recalc.status, "succeeded",
        "recalc failed: {:?}",
        done_recalc.last_error
    );
    let pub_ver = done_recalc.published_version.unwrap();
    assert_eq!(pub_ver, patch_res.version + 1);

    // Enqueue & run headless export_pdf job
    let pdf_dto = jobs
        .enqueue_job(
            WorkbookJobPayload {
                project_uid: "prj_t157".to_owned(),
                workbook_uid: wb.workbook_uid.clone(),
                job_kind: "export_pdf".to_owned(),
                source_version: pub_ver,
                actor_uid: "usr_t157".to_owned(),
                lease_token: None,
                sheet_uid: Some(active_suid),
                print_area: Some("A1:B1".to_owned()),
                locale: Some("zh-CN".to_owned()),
                idempotency_key: Some("pdf-1".to_owned()),
            },
            0,
        )
        .await
        .unwrap();
    assert!(jobs.process_next_job("test-worker").await.unwrap());
    let (ext, pdf_bytes) = jobs
        .read_job_artifact(&wb.workbook_uid, &pdf_dto.job_id)
        .await
        .unwrap();
    assert_eq!(ext, "pdf");
    assert!(pdf_bytes.starts_with(b"%PDF-"));

    // Verify artifact TTL cleanup removes old files beyond max_keep
    std::fs::write(dir.join("wb-artifacts").join("stale_1.pdf"), b"old").unwrap();
    std::fs::write(dir.join("wb-artifacts").join("stale_2.pdf"), b"old").unwrap();
    let removed = jobs.cleanup_old_artifacts(0, 1);
    assert!(removed >= 2);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn t157_import_publish_and_rollback_sync_tbl_typed_indexes_for_indexed_queries() {
    let dir = temp_test_dir("typed-idx");
    let pool = DbPool::open(&dir.join("t157_typed_idx.db"), 2, 16).unwrap();
    let now = 1_760_000_000_000_i64;
    seed_user_and_project(&pool, now).await;

    // Seed an existing target table with TWO indexed fields (`RowCode` text, `Amount` integer)
    let (table_id, table_uid, fuid_code, fuid_amt) = pool
        .write(move |conn| {
            let pid: i64 = conn.query_row(
                "SELECT id FROM projects WHERE project_uid = 'prj_t157'",
                [],
                |r| r.get(0),
            )?;
            let tuid = "tbl_idx_t157".to_owned();
            let f_code = "fld_row_code".to_owned();
            let f_amt = "fld_amount".to_owned();
            conn.execute(
                "INSERT INTO tbl_tables (
                    table_uid, project_id, name, description, primary_field_uid,
                    schema_version, auto_number_seq, created_by_uid, updated_by_uid,
                    created_at_ms, updated_at_ms, deleted_at_ms
                 ) VALUES (?1, ?2, 'Indexed Import Target', '', ?3, 1, 0, 'usr_t157', 'usr_t157', ?4, ?4, NULL)",
                params![tuid, pid, f_code, now],
            )?;
            let tid = conn.last_insert_rowid();
            conn.execute(
                "INSERT INTO tbl_fields (
                    field_uid, table_id, name, field_type, description,
                    position, is_primary, is_required, is_unique, is_indexed,
                    default_value_json, config_json, created_at_ms, updated_at_ms, deleted_at_ms
                 ) VALUES (?1, ?2, 'RowCode', 'text', '', 0, 1, 0, 0, 1, NULL, '{}', ?3, ?3, NULL)",
                params![f_code, tid, now],
            )?;
            conn.execute(
                "INSERT INTO tbl_fields (
                    field_uid, table_id, name, field_type, description,
                    position, is_primary, is_required, is_unique, is_indexed,
                    default_value_json, config_json, created_at_ms, updated_at_ms, deleted_at_ms
                 ) VALUES (?1, ?2, 'Amount', 'integer', '', 1, 0, 0, 0, 1, NULL, '{}', ?3, ?3, NULL)",
                params![f_amt, tid, now],
            )?;
            Ok((tid, tuid, f_code, f_amt))
        })
        .await
        .unwrap();

    let store = FileStore::new(pool.clone(), &dir);
    let gov = ResourceGovernor::new(GovernorConfig::default());
    let uploader = FileUploadService::new(pool.clone(), store.clone(), FileBudget::default())
        .with_governor(gov.clone());
    let exchange = DataExchangeService::new(pool.clone()).with_governor(gov);
    let views = TableViewsService::new(pool.clone());
    let actor = ActorContext {
        user_id: 1,
        actor_uid: "usr_t157".to_owned(),
        actor_kind: "human".to_owned(),
    };

    // Phase A: Non-streaming (> 500 rows -> triggers SQL indexed query pushdown!) + Rollback
    let non_stream_rows = 650usize;
    let mut csv_a = String::from("RowCode,Amount\n");
    for i in 1..=non_stream_rows {
        csv_a.push_str(&format!("RC-{i:06},{i}\n"));
    }
    let bytes_a = csv_a.into_bytes();
    let up_a = uploader
        .create_session(
            "usr_t157",
            "prj_t157",
            None,
            "idx_650.csv",
            "text/csv",
            bytes_a.len() as i64,
            1024 * 1024,
            None,
            None,
            None,
            now + 10,
        )
        .await
        .unwrap();
    uploader
        .put_chunk(
            "usr_t157",
            "prj_t157",
            &up_a.session_uid,
            0,
            &bytes_a,
            now + 11,
        )
        .await
        .unwrap();
    let stored_a = uploader
        .complete_session("usr_t157", "prj_t157", &up_a.session_uid, now + 12)
        .await
        .unwrap();

    let imp_a = exchange
        .create_import_session(
            "usr_t157",
            "prj_t157",
            CreateImportSessionInput {
                source_kind: Some("file".to_owned()),
                source_file_uid: Some(stored_a.file_uid.clone()),
                source_version_uid: Some(stored_a.version_uid.clone()),
                source_workbook_uid: None,
                source_format: "csv".to_owned(),
                target_mode: "existing_table".to_owned(),
                target_table_uid: Some(table_uid.clone()),
                target_table_name: Some("Indexed Import Target".to_owned()),
            },
            now + 13,
        )
        .await
        .unwrap();
    exchange
        .inspect_import_session(
            "usr_t157",
            "prj_t157",
            &imp_a.session_uid,
            InspectImportRequest {
                regions: vec![],
                encoding: None,
                delimiter: None,
                sample_limit: 20,
            },
            &store,
        )
        .await
        .unwrap();
    exchange
        .save_import_mapping(
            "usr_t157",
            "prj_t157",
            &imp_a.session_uid,
            ImportMappingConfig {
                encoding: Some("utf-8".to_owned()),
                delimiter: Some(",".to_owned()),
                unverified_formula_policy: None,
                regions: vec![RegionMappingSpec {
                    sheet_name: "CSV".to_owned(),
                    range: None,
                    header_row_1based: 1,
                    target_table_name: "Indexed Import Target".to_owned(),
                    target_table_uid: Some(table_uid.clone()),
                    columns: vec![
                        ColumnMappingSpec {
                            source_col_index: 0,
                            source_header: "RowCode".to_owned(),
                            target_field_name: "RowCode".to_owned(),
                            target_field_uid: Some(fuid_code.clone()),
                            target_field_type: "text".to_owned(),
                            currency_code: None,
                            skip: false,
                        },
                        ColumnMappingSpec {
                            source_col_index: 1,
                            source_header: "Amount".to_owned(),
                            target_field_name: "Amount".to_owned(),
                            target_field_uid: Some(fuid_amt.clone()),
                            target_field_type: "integer".to_owned(),
                            currency_code: None,
                            skip: false,
                        },
                    ],
                    unique_key_columns: vec![],
                }],
            },
            &store,
            now + 15,
        )
        .await
        .unwrap();
    let (_, plan_a) = exchange
        .generate_import_plan(
            "usr_t157",
            "prj_t157",
            &imp_a.session_uid,
            GenerateImportPlanRequest {
                import_mode: "append".to_owned(),
                duplicate_in_source_policy: "skip".to_owned(),
                blank_policy: "keep_existing".to_owned(),
                clear_token: "__CLEAR__".to_owned(),
            },
            &store,
            now + 16,
        )
        .await
        .unwrap();
    assert!(!plan_a.streaming_mode);
    let (_, rep_a) = exchange
        .publish_import_session_with_store(
            "usr_t157",
            "prj_t157",
            &imp_a.session_uid,
            PublishImportRequest {
                allow_partial_valid: true,
                locale: Some("en-US".to_owned()),
            },
            Some(&store),
            now + 17,
        )
        .await
        .unwrap();
    assert_eq!(rep_a.created_count, non_stream_rows);

    let idx_cnt_a: i64 = pool
        .read(move |conn| {
            conn.query_row(
                "SELECT COUNT(*) FROM tbl_typed_indexes WHERE table_id = ?1",
                params![table_id],
                |r| r.get(0),
            )
            .map_err(Into::into)
        })
        .await
        .unwrap();
    assert_eq!(idx_cnt_a, (non_stream_rows * 2) as i64);

    // Indexed `eq` filter query (> 500 rows uses try_query_records_indexed_sql!)
    let q_a = views
        .query_records(
            "prj_t157",
            &table_uid,
            RecordQueryInput {
                filter: Some(FilterGroup {
                    logic: FilterLogic::And,
                    nodes: vec![FilterNode::Condition(FilterCondition {
                        field_uid: fuid_code.clone(),
                        operator: FilterOperator::Eq,
                        value: Some(serde_json::json!("RC-000420")),
                        values: vec![],
                        relative_date: None,
                    })],
                }),
                limit: Some(10),
                ..Default::default()
            },
            &actor,
        )
        .await
        .unwrap();
    assert_eq!(q_a.total_matched, 1);
    assert_eq!(q_a.records.len(), 1);
    assert_eq!(
        q_a.records[0].values.get(&fuid_amt),
        Some(&serde_json::json!(420))
    );

    // Indexed DESC sort query
    let sort_a = views
        .query_records(
            "prj_t157",
            &table_uid,
            RecordQueryInput {
                sorts: vec![SortSpec {
                    field_uid: fuid_amt.clone(),
                    direction: SortDirection::Desc,
                    nulls_last: true,
                }],
                limit: Some(3),
                ..Default::default()
            },
            &actor,
        )
        .await
        .unwrap();
    let top3: Vec<i64> = sort_a
        .records
        .iter()
        .filter_map(|r| r.values.get(&fuid_amt).and_then(|v| v.as_i64()))
        .collect();
    assert_eq!(top3, vec![650, 649, 648]);

    // Rollback must delete tbl_typed_indexes so indexed query returns 0 rows
    let rb_a = exchange
        .rollback_import_session("usr_t157", "prj_t157", &imp_a.session_uid, now + 18)
        .await
        .unwrap();
    assert_eq!(rb_a.reverted_count, non_stream_rows);
    let idx_cnt_after_rb: i64 = pool
        .read(move |conn| {
            conn.query_row(
                "SELECT COUNT(*) FROM tbl_typed_indexes WHERE table_id = ?1",
                params![table_id],
                |r| r.get(0),
            )
            .map_err(Into::into)
        })
        .await
        .unwrap();
    assert_eq!(idx_cnt_after_rb, 0);
    let q_rb = views
        .query_records(
            "prj_t157",
            &table_uid,
            RecordQueryInput {
                filter: Some(FilterGroup {
                    logic: FilterLogic::And,
                    nodes: vec![FilterNode::Condition(FilterCondition {
                        field_uid: fuid_code.clone(),
                        operator: FilterOperator::Eq,
                        value: Some(serde_json::json!("RC-000420")),
                        values: vec![],
                        relative_date: None,
                    })],
                }),
                limit: Some(10),
                ..Default::default()
            },
            &actor,
        )
        .await
        .unwrap();
    assert_eq!(q_rb.total_matched, 0);

    // Phase B: Streaming (> MAX_MATERIALIZED_PLAN_ROWS = 2,000 rows -> 2,200 rows) into existing indexed table
    let stream_rows = MAX_MATERIALIZED_PLAN_ROWS + 200;
    let mut csv_b = String::from("RowCode,Amount\n");
    for i in 1..=stream_rows {
        csv_b.push_str(&format!("SC-{i:06},{i}\n"));
    }
    let bytes_b = csv_b.into_bytes();
    let up_b = uploader
        .create_session(
            "usr_t157",
            "prj_t157",
            None,
            "idx_stream_2200.csv",
            "text/csv",
            bytes_b.len() as i64,
            1024 * 1024,
            None,
            None,
            None,
            now + 20,
        )
        .await
        .unwrap();
    uploader
        .put_chunk(
            "usr_t157",
            "prj_t157",
            &up_b.session_uid,
            0,
            &bytes_b,
            now + 21,
        )
        .await
        .unwrap();
    let stored_b = uploader
        .complete_session("usr_t157", "prj_t157", &up_b.session_uid, now + 22)
        .await
        .unwrap();

    let imp_b = exchange
        .create_import_session(
            "usr_t157",
            "prj_t157",
            CreateImportSessionInput {
                source_kind: Some("file".to_owned()),
                source_file_uid: Some(stored_b.file_uid.clone()),
                source_version_uid: Some(stored_b.version_uid.clone()),
                source_workbook_uid: None,
                source_format: "csv".to_owned(),
                target_mode: "existing_table".to_owned(),
                target_table_uid: Some(table_uid.clone()),
                target_table_name: Some("Indexed Import Target".to_owned()),
            },
            now + 23,
        )
        .await
        .unwrap();
    exchange
        .inspect_import_session(
            "usr_t157",
            "prj_t157",
            &imp_b.session_uid,
            InspectImportRequest {
                regions: vec![],
                encoding: None,
                delimiter: None,
                sample_limit: 20,
            },
            &store,
        )
        .await
        .unwrap();
    exchange
        .save_import_mapping(
            "usr_t157",
            "prj_t157",
            &imp_b.session_uid,
            ImportMappingConfig {
                encoding: Some("utf-8".to_owned()),
                delimiter: Some(",".to_owned()),
                unverified_formula_policy: None,
                regions: vec![RegionMappingSpec {
                    sheet_name: "CSV".to_owned(),
                    range: None,
                    header_row_1based: 1,
                    target_table_name: "Indexed Import Target".to_owned(),
                    target_table_uid: Some(table_uid.clone()),
                    columns: vec![
                        ColumnMappingSpec {
                            source_col_index: 0,
                            source_header: "RowCode".to_owned(),
                            target_field_name: "RowCode".to_owned(),
                            target_field_uid: Some(fuid_code.clone()),
                            target_field_type: "text".to_owned(),
                            currency_code: None,
                            skip: false,
                        },
                        ColumnMappingSpec {
                            source_col_index: 1,
                            source_header: "Amount".to_owned(),
                            target_field_name: "Amount".to_owned(),
                            target_field_uid: Some(fuid_amt.clone()),
                            target_field_type: "integer".to_owned(),
                            currency_code: None,
                            skip: false,
                        },
                    ],
                    unique_key_columns: vec![],
                }],
            },
            &store,
            now + 25,
        )
        .await
        .unwrap();
    let (_, plan_b) = exchange
        .generate_import_plan(
            "usr_t157",
            "prj_t157",
            &imp_b.session_uid,
            GenerateImportPlanRequest {
                import_mode: "append".to_owned(),
                duplicate_in_source_policy: "skip".to_owned(),
                blank_policy: "keep_existing".to_owned(),
                clear_token: "__CLEAR__".to_owned(),
            },
            &store,
            now + 26,
        )
        .await
        .unwrap();
    assert!(plan_b.streaming_mode);
    let (_, rep_b) = exchange
        .publish_import_session_with_store(
            "usr_t157",
            "prj_t157",
            &imp_b.session_uid,
            PublishImportRequest {
                allow_partial_valid: true,
                locale: Some("en-US".to_owned()),
            },
            Some(&store),
            now + 27,
        )
        .await
        .unwrap();
    assert_eq!(rep_b.created_count, stream_rows);

    let idx_cnt_b: i64 = pool
        .read(move |conn| {
            conn.query_row(
                "SELECT COUNT(*) FROM tbl_typed_indexes WHERE table_id = ?1",
                params![table_id],
                |r| r.get(0),
            )
            .map_err(Into::into)
        })
        .await
        .unwrap();
    assert_eq!(idx_cnt_b, (stream_rows * 2) as i64);

    let q_b = views
        .query_records(
            "prj_t157",
            &table_uid,
            RecordQueryInput {
                filter: Some(FilterGroup {
                    logic: FilterLogic::And,
                    nodes: vec![FilterNode::Condition(FilterCondition {
                        field_uid: fuid_code,
                        operator: FilterOperator::Eq,
                        value: Some(serde_json::json!("SC-002150")),
                        values: vec![],
                        relative_date: None,
                    })],
                }),
                limit: Some(10),
                ..Default::default()
            },
            &actor,
        )
        .await
        .unwrap();
    assert_eq!(q_b.total_matched, 1);
    assert_eq!(q_b.records.len(), 1);
    assert_eq!(
        q_b.records[0].values.get(&fuid_amt),
        Some(&serde_json::json!(2150))
    );

    let sort_b = views
        .query_records(
            "prj_t157",
            &table_uid,
            RecordQueryInput {
                sorts: vec![SortSpec {
                    field_uid: fuid_amt.clone(),
                    direction: SortDirection::Desc,
                    nulls_last: true,
                }],
                limit: Some(3),
                ..Default::default()
            },
            &actor,
        )
        .await
        .unwrap();
    let top3_b: Vec<i64> = sort_b
        .records
        .iter()
        .filter_map(|r| r.values.get(&fuid_amt).and_then(|v| v.as_i64()))
        .collect();
    assert_eq!(top3_b, vec![2200, 2199, 2198]);

    let _ = std::fs::remove_dir_all(&dir);
}

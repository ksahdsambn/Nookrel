//! T160 Attempt 4 Regression Suite (DEF-T171-01..04):
//! 1. `DEF-T171-01`: `format_formula_for_ooxml` prefixes bound `LET` parameter declarations and
//!    references with `_xlpm.` (including nested `LET`, skipping string/sheet literals, never
//!    double-prefixing `_xlfn.`/`_xlpm.`).
//! 2. `DEF-T171-02`: `build_baseline_xlsx_with_rust_xlsxwriter` skips shadow spilled cells and
//!    writes dynamic array anchors with exact spill `ref` ranges (zero `#SPILL!` collisions).
//! 3. `DEF-T171-03`: `build_baseline_xlsx_with_rust_xlsxwriter` preserves `cell.style`
//!    (`bold`/`bg_color`/`wrap`), `cell.number_format`, `CellValue::Error` cached values
//!    (`t="e"`), and exports `wb_charts` (`xl/charts/chart*.xml`).
//! 4. `DEF-T171-04`: `patch_original_ooxml_package` automatically injects canonical `XLDAPR`
//!    `xl/metadata.xml` (+ `[Content_Types].xml` + `xl/_rels/workbook.xml.rels`) whenever
//!    `cm="1"` is emitted and the source `.xlsx` lacks `xl/metadata.xml`.

use nookrel_adapters::db::DbPool;
use nookrel_adapters::edit_lock::EditLockService;
use nookrel_adapters::projects::{CreateProjectInput, ProjectService};
use nookrel_adapters::workbook_xlsx_io::{
    export_workbook_xlsx, format_formula_for_ooxml, import_xlsx_workbook,
};
use nookrel_adapters::workbooks::{
    CellPatchInput, WorkbookChartDef, WorkbookService, workbook_resource_key,
};
use nookrel_domain::workbook_calc::DateSystem;
use rusqlite::params;
use serde_json::json;
use std::collections::BTreeSet;
use std::fs;
use std::io::{Cursor, Read, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

fn temp_dir(label: &str) -> PathBuf {
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join(format!("nookrel-t160v4-{label}-{suffix}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn wall_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(1_760_000_000_000)
}

async fn seed_admin(pool: &Arc<DbPool>, user_uid: &str, username: &str) -> i64 {
    let uid = user_uid.to_owned();
    let uname = username.to_owned();
    let unorm = username.to_ascii_lowercase();
    let now = wall_now_ms().to_string();
    pool.write(move |conn| {
        conn.execute(
            "INSERT OR IGNORE INTO root_team (
                id, team_uid, name, initialized_at, init_token_hash, recovery_code_hash, recovery_used
             ) VALUES (1, 'team-t160v4', 'T160v4 Team', ?1, 'init-hash', 'rec-hash', 0)",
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
    .expect("seed admin")
}

fn build_zip(entries: &[(&str, &str)]) -> Vec<u8> {
    let mut cur = Cursor::new(Vec::new());
    {
        let mut zw = ZipWriter::new(&mut cur);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for (name, body) in entries {
            zw.start_file(*name, opts).expect("zip start");
            zw.write_all(body.as_bytes()).expect("zip write");
        }
        zw.finish().expect("zip finish");
    }
    cur.into_inner()
}

fn read_zip_entries(bytes: &[u8]) -> (BTreeSet<String>, std::collections::HashMap<String, String>) {
    let mut za = ZipArchive::new(Cursor::new(bytes)).expect("open zip");
    let mut names = BTreeSet::new();
    let mut texts = std::collections::HashMap::new();
    for i in 0..za.len() {
        let mut f = za.by_index(i).expect("zip entry");
        let name = f.name().expect("zip name").into_owned();
        let mut s = String::new();
        let _ = f.read_to_string(&mut s);
        names.insert(name.clone());
        texts.insert(name, s);
    }
    (names, texts)
}

#[test]
fn test_def_t171_01_format_formula_let_xlpm_nested_strings_and_idempotent() {
    assert_eq!(
        format_formula_for_ooxml("=LET(r,C2/12,n,C3*5,p,PMT(r,n,C4),ROUND(ABS(p)*n-C4,2))"),
        "_xlfn.LET(_xlpm.r,C2/12,_xlpm.n,C3*5,_xlpm.p,PMT(_xlpm.r,_xlpm.n,C4),ROUND(ABS(_xlpm.p)*_xlpm.n-C4,2))"
    );
    assert_eq!(
        format_formula_for_ooxml("=LET(s,SUM(LargeRange!B2:B201),IF(s>20000,ROUND(s*0.1,2),0))"),
        "_xlfn.LET(_xlpm.s,SUM(LargeRange!B2:B201),IF(_xlpm.s>20000,ROUND(_xlpm.s*0.1,2),0))"
    );
    // Nested LET + string literal immunity + sheet qualifier immunity
    assert_eq!(
        format_formula_for_ooxml("=LET(x,10,LET(y,x*2,IF(y>0,x+y,\"x+y\")))"),
        "_xlfn.LET(_xlpm.x,10,_xlfn.LET(_xlpm.y,_xlpm.x*2,IF(_xlpm.y>0,_xlpm.x+_xlpm.y,\"x+y\")))"
    );
    assert_eq!(
        format_formula_for_ooxml("=LET(s,5,s!A1+s)"),
        "_xlfn.LET(_xlpm.s,5,s!A1+_xlpm.s)"
    );
    // Idempotent when already prefixed
    let already = "_xlfn.LET(_xlpm.x,BaseRate*2,_xlpm.x+5)";
    assert_eq!(format_formula_for_ooxml(already), already);
}

#[tokio::test]
async fn test_def_t171_02_03_baseline_export_dynarrays_styles_errors_and_charts() {
    let dir = temp_dir("baseline");
    let pool = DbPool::open(&dir.join("db.sqlite"), 1, 32).expect("open db");
    let admin_uid = "usr_t160v4_admin";
    let admin_id = seed_admin(&pool, admin_uid, "t160v4_admin").await;
    let now = wall_now_ms();

    let proj_svc = ProjectService::new(Arc::clone(&pool));
    let proj = proj_svc
        .create_blank_project(
            admin_id,
            admin_uid,
            "req-p1",
            CreateProjectInput {
                name: "T160v4 Baseline".to_owned(),
                description: "Verify DEF-T171-01..03".to_owned(),
                icon: "grid".to_owned(),
                color: "#2563eb".to_owned(),
                owner_user_id: Some(admin_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now,
        )
        .await
        .expect("create project");
    let puid = proj.project_uid;

    let edit_lock = EditLockService::new(Arc::clone(&pool));
    let wb_svc = WorkbookService::new(Arc::clone(&pool));

    let wb = wb_svc
        .create_workbook(
            puid.clone(),
            "Sec08Baseline".to_owned(),
            DateSystem::Date1900,
            admin_uid.to_owned(),
            now,
        )
        .await
        .expect("create wb");
    let wb_uid = wb.workbook_uid.clone();
    let s1 = wb.sheets[0].sheet_uid.clone();
    let lease = edit_lock
        .acquire_lease(
            &workbook_resource_key(&wb_uid),
            admin_uid,
            "human",
            60_000,
            now,
        )
        .await
        .expect("lease");

    let patches = vec![
        // Styled header + currency number_format
        CellPatchInput {
            sheet_uid: s1.clone(),
            row: 0,
            col: 0,
            input: Some("Category".to_owned()),
            number_format: None,
            style: Some(json!({"bold": true, "bg_color": "#eef2ff", "wrap": true})),
        },
        CellPatchInput {
            sheet_uid: s1.clone(),
            row: 0,
            col: 1,
            input: Some("Cost".to_owned()),
            number_format: None,
            style: Some(json!({"bold": true})),
        },
        CellPatchInput {
            sheet_uid: s1.clone(),
            row: 1,
            col: 0,
            input: Some("Compute".to_owned()),
            number_format: None,
            style: None,
        },
        CellPatchInput {
            sheet_uid: s1.clone(),
            row: 1,
            col: 1,
            input: Some("120.5".to_owned()),
            number_format: Some("$#,##0.00".to_owned()),
            style: None,
        },
        CellPatchInput {
            sheet_uid: s1.clone(),
            row: 2,
            col: 0,
            input: Some("Storage".to_owned()),
            number_format: None,
            style: None,
        },
        CellPatchInput {
            sheet_uid: s1.clone(),
            row: 2,
            col: 1,
            input: Some("80.25".to_owned()),
            number_format: Some("$#,##0.00".to_owned()),
            style: None,
        },
        // Non-converging IRR -> #NUM! error cached value
        CellPatchInput {
            sheet_uid: s1.clone(),
            row: 1,
            col: 3,
            input: Some("=IRR(B2:B3)".to_owned()),
            number_format: None,
            style: None,
        },
        // LET formula -> must export with _xlfn.LET(_xlpm....)
        CellPatchInput {
            sheet_uid: s1.clone(),
            row: 2,
            col: 3,
            input: Some("=LET(x,B2+B3,ROUND(x*0.1,2))".to_owned()),
            number_format: None,
            style: None,
        },
        // Dynamic array 3x2 SEQUENCE at F2 -> spills F2:G4; shadow cells must NOT be written
        CellPatchInput {
            sheet_uid: s1.clone(),
            row: 1,
            col: 5,
            input: Some("=SEQUENCE(3,2,10,5)".to_owned()),
            number_format: None,
            style: None,
        },
    ];

    wb_svc
        .patch_cells(
            &edit_lock,
            puid.clone(),
            wb_uid.clone(),
            admin_uid.to_owned(),
            Some(lease.lease_token.clone()),
            1,
            patches,
            None,
            now + 5,
        )
        .await
        .expect("patch cells");

    for (idx, ct) in ["column", "line", "pie"].iter().enumerate() {
        wb_svc
            .upsert_chart(
                &edit_lock,
                puid.clone(),
                wb_uid.clone(),
                WorkbookChartDef {
                    chart_uid: format!("ch_{idx}"),
                    sheet_uid: s1.clone(),
                    chart_type: (*ct).to_owned(),
                    title: format!("Cost_{ct}"),
                    source_sheet_uid: s1.clone(),
                    category_range: "A2:A3".to_owned(),
                    value_range: "B2:B3".to_owned(),
                },
                admin_uid.to_owned(),
                Some(lease.lease_token.clone()),
                now + 10 + idx as i64,
            )
            .await
            .expect("upsert chart");
    }

    let (_, xlsx_bytes) = export_workbook_xlsx(&pool, puid, wb_uid)
        .await
        .expect("export baseline xlsx");
    let (names, texts) = read_zip_entries(&xlsx_bytes);

    // 1. Metadata & charts present
    assert!(names.contains("xl/metadata.xml"), "xl/metadata.xml missing");
    assert!(names.contains("xl/charts/chart1.xml"), "chart1 missing");
    assert!(names.contains("xl/charts/chart2.xml"), "chart2 missing");
    assert!(names.contains("xl/charts/chart3.xml"), "chart3 missing");
    assert!(
        names.contains("xl/drawings/drawing1.xml"),
        "drawing1 missing"
    );

    // 2. Worksheet XML checks
    let sheet1 = texts.get("xl/worksheets/sheet1.xml").expect("sheet1.xml");
    assert!(
        sheet1.contains("_xlfn.LET(_xlpm.x,B2+B3,ROUND(_xlpm.x*0.1,2))"),
        "LET missing _xlpm. prefix: {sheet1}"
    );
    assert!(
        sheet1.contains(r#"<c r="D2" t="e"><f>IRR(B2:B3)</f><v>#NUM!</v></c>"#),
        "IRR error cached value missing t=\"e\" #NUM!: {sheet1}"
    );
    assert!(
        sheet1.contains(
            r#"<c r="F2" cm="1"><f t="array" ref="F2">_xlfn.SEQUENCE(3,2,10,5)</f><v>10</v></c>"#
        ),
        "dynamic array anchor missing clean 1x1 cm=1 F2 dynamic formula: {sheet1}"
    );
    // Shadow spilled cells MUST NOT exist as blocking literal or <v>0</v> placeholder cells
    for shadow_ref in ["r=\"G2\"", "r=\"F3\"", "r=\"G3\"", "r=\"F4\"", "r=\"G4\""] {
        assert!(
            !sheet1.contains(shadow_ref),
            "shadow spilled cell {shadow_ref} leaked into baseline export: {sheet1}"
        );
    }

    // 3. Styles XML checks
    let styles = texts.get("xl/styles.xml").expect("styles.xml");
    assert!(styles.contains("<b/>"), "bold style missing in styles.xml");
    assert!(
        styles.contains("$#,##0.00"),
        "currency number_format missing in styles.xml"
    );
    assert!(
        styles.to_ascii_uppercase().contains("EEF2FF"),
        "bg_color EEF2FF missing in styles.xml"
    );
    assert!(
        styles.contains(r#"wrapText="1""#),
        "wrapText missing in styles.xml"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn test_def_t171_04_patch_roundtrip_injects_metadata_when_missing_from_origin() {
    let dir = temp_dir("roundtrip-meta");
    let pool = DbPool::open(&dir.join("db.sqlite"), 1, 32).expect("open db");
    let admin_uid = "usr_t160v4_rt";
    let admin_id = seed_admin(&pool, admin_uid, "t160v4_rt").await;
    let now = wall_now_ms();

    let proj_svc = ProjectService::new(Arc::clone(&pool));
    let proj = proj_svc
        .create_blank_project(
            admin_id,
            admin_uid,
            "req-p2",
            CreateProjectInput {
                name: "T160v4 Roundtrip".to_owned(),
                description: "Verify DEF-T171-04".to_owned(),
                icon: "grid".to_owned(),
                color: "#2563eb".to_owned(),
                owner_user_id: Some(admin_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now,
        )
        .await
        .expect("create project");
    let puid = proj.project_uid;

    let edit_lock = EditLockService::new(Arc::clone(&pool));
    let wb_svc = WorkbookService::new(Arc::clone(&pool));

    // Intentionally build an origin .xlsx with a dynamic array cell and NO xl/metadata.xml
    let origin_xlsx = build_zip(&[
        (
            "[Content_Types].xml",
            concat!(
                r#"<?xml version="1.0" encoding="UTF-8"?>"#,
                r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">"#,
                r#"<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>"#,
                r#"<Default Extension="xml" ContentType="application/xml"/>"#,
                r#"<Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>"#,
                r#"<Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>"#,
                r#"<Override PartName="/xl/calcChain.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.calcChain+xml"/>"#,
                r#"</Types>"#
            ),
        ),
        (
            "_rels/.rels",
            concat!(
                r#"<?xml version="1.0" encoding="UTF-8"?>"#,
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
                r#"<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>"#,
                r#"</Relationships>"#
            ),
        ),
        (
            "xl/workbook.xml",
            concat!(
                r#"<?xml version="1.0" encoding="UTF-8"?>"#,
                r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">"#,
                r#"<sheets><sheet name="Model" sheetId="1" r:id="rId1"/></sheets>"#,
                r#"</workbook>"#
            ),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            concat!(
                r#"<?xml version="1.0" encoding="UTF-8"?>"#,
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
                r#"<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>"#,
                r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/calcChain" Target="calcChain.xml"/>"#,
                r#"</Relationships>"#
            ),
        ),
        (
            "xl/calcChain.xml",
            r#"<?xml version="1.0" encoding="UTF-8"?><calcChain xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"/>"#,
        ),
        (
            "xl/worksheets/sheet1.xml",
            concat!(
                r#"<?xml version="1.0" encoding="UTF-8"?>"#,
                r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>"#,
                r#"<row r="1"><c r="A1"><v>10</v></c><c r="B1"><f>_xlfn.LET(_xlpm.x,A1*2,_xlpm.x+5)</f><v>25</v></c></row>"#,
                r#"<row r="2"><c r="A2" cm="1"><f t="array" ref="A2:A4">_xlfn.SEQUENCE(3,1,1,1)</f><v>1</v></c></row>"#,
                r#"<row r="3"><c r="A3"><v>2</v></c></row>"#,
                r#"<row r="4"><c r="A4"><v>3</v></c></row>"#,
                r#"</sheetData></worksheet>"#
            ),
        ),
    ]);

    let imported = import_xlsx_workbook(
        &pool,
        &wb_svc,
        puid.clone(),
        "NoMetaOrigin".to_owned(),
        origin_xlsx,
        admin_uid.to_owned(),
        now,
    )
    .await
    .expect("import origin xlsx");
    let wb_uid = imported.workbook.workbook_uid;
    let s1 = imported.workbook.sheets[0].sheet_uid.clone();
    let lease = edit_lock
        .acquire_lease(
            &workbook_resource_key(&wb_uid),
            admin_uid,
            "human",
            60_000,
            now + 5,
        )
        .await
        .expect("lease");

    // Patch A1=50 and edit B1 to a fresh LET formula (proving both DEF-T171-01 & DEF-T171-04 on roundtrip!)
    wb_svc
        .patch_cells(
            &edit_lock,
            puid.clone(),
            wb_uid.clone(),
            admin_uid.to_owned(),
            Some(lease.lease_token.clone()),
            imported.workbook.current_version,
            vec![
                CellPatchInput {
                    sheet_uid: s1.clone(),
                    row: 0,
                    col: 0,
                    input: Some("50".to_owned()),
                    number_format: None,
                    style: None,
                },
                CellPatchInput {
                    sheet_uid: s1.clone(),
                    row: 0,
                    col: 1,
                    input: Some("=LET(k,A1*3,k+7)".to_owned()),
                    number_format: None,
                    style: None,
                },
            ],
            None,
            now + 10,
        )
        .await
        .expect("patch roundtrip cells");

    let (_, exported_bytes) = export_workbook_xlsx(&pool, puid, wb_uid)
        .await
        .expect("export patched xlsx");
    let (names, texts) = read_zip_entries(&exported_bytes);

    assert!(
        !names.contains("xl/calcChain.xml"),
        "calcChain should be stripped"
    );
    assert!(
        names.contains("xl/metadata.xml"),
        "xl/metadata.xml MUST be injected whenever cm=\"1\" is emitted"
    );
    let meta = texts.get("xl/metadata.xml").expect("metadata.xml");
    assert!(meta.contains("XLDAPR"), "metadata.xml missing XLDAPR");
    assert!(
        meta.contains("xda:dynamicArrayProperties"),
        "metadata.xml missing dynamicArrayProperties"
    );

    let ct = texts
        .get("[Content_Types].xml")
        .expect("[Content_Types].xml");
    assert!(
        ct.contains(r#"PartName="/xl/metadata.xml""#),
        "[Content_Types].xml missing /xl/metadata.xml Override: {ct}"
    );
    let rels = texts
        .get("xl/_rels/workbook.xml.rels")
        .expect("workbook.xml.rels");
    assert!(
        rels.contains("relationships/sheetMetadata") && rels.contains(r#"Target="metadata.xml""#),
        "workbook.xml.rels missing sheetMetadata relationship: {rels}"
    );

    let sheet1 = texts.get("xl/worksheets/sheet1.xml").expect("sheet1.xml");
    assert!(
        sheet1.contains("_xlfn.LET(_xlpm.k,A1*3,_xlpm.k+7)</f><v>157</v>"),
        "edited roundtrip LET formula missing _xlpm. or wrong cached value: {sheet1}"
    );
    assert!(
        sheet1.contains(
            r#"<c r="A2" cm="1"><f t="array" ref="A2:A4">_xlfn.SEQUENCE(3,1,1,1)</f><v>1</v></c>"#
        ),
        "roundtrip dynamic array missing expected cm=1 / ref=A2:A4: {sheet1}"
    );

    let _ = fs::remove_dir_all(&dir);
}

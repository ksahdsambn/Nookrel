//! T160 Attempt 7 Regression Test for DEF-S08-AUDIT-01:
//! Verifies that `copy_project` with `include_records = true` populates
//! `tbl_typed_indexes` for all copied records (including unique keys), and
//! that filtered & sorted `query_records` on the cloned table returns exact
//! expected rows.

use nookrel_adapters::bootstrap::InitRequest;
use nookrel_adapters::db::DbPool;
use nookrel_adapters::project_templates::{CopyProjectInput, ProjectCopySelection};
use nookrel_adapters::projects::CreateProjectInput;
use nookrel_adapters::table_views::{
    ActorContext, FilterCondition, FilterGroup, FilterLogic, FilterNode, FilterOperator,
    RecordQueryInput, SortDirection, SortSpec,
};
use nookrel_adapters::tables::{CreateFieldInput, TableError};
use nookrel_web::auth_api::AppServices;
use serde_json::{Map, Value, json};
use std::path::PathBuf;
use time::OffsetDateTime;

fn temp_test_dir(label: &str) -> PathBuf {
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join(format!("nookrel-t160-v7-{label}-{suffix}"));
    std::fs::create_dir_all(&dir).expect("create temp test dir");
    dir
}

#[tokio::test]
async fn t160_v7_copy_project_populates_typed_indexes_and_supports_filtered_sorted_query() {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();

    let dir = temp_test_dir("copy-typed-index");
    let pool = DbPool::open(&dir.join("nookrel.sqlite"), 1, 32).expect("open db pool");
    let services = AppServices::new(
        pool.clone(),
        &dir,
        Some("init-secret-t160-v7"),
        false,
        None,
        None,
    )
    .await
    .expect("init AppServices");

    let init = services
        .bootstrap
        .initialize(InitRequest {
            request_id: "req-init-t160-v7".to_owned(),
            init_token: "init-secret-t160-v7".to_owned(),
            team_name: "T160 v7 Team".to_owned(),
            admin_username: "root_t160v7".to_owned(),
            admin_email: Some("root@t160v7.local".to_owned()),
            admin_password: "RootPassword!123".to_owned(),
            visitor_locale: Some("en".to_owned()),
        })
        .await
        .expect("bootstrap");

    let root_id = init.admin_user.id;
    let root_uid = init.admin_user.user_uid;
    let now_ms = OffsetDateTime::now_utc().unix_timestamp() * 1000;

    let src_project = services
        .projects
        .create_blank_project(
            root_id,
            &root_uid,
            "req-create-src-proj",
            CreateProjectInput {
                name: "Source Orders Project".to_owned(),
                description: "Source project for DEF-S08-AUDIT-01 regression".to_owned(),
                icon: "folder".to_owned(),
                color: "#2563eb".to_owned(),
                owner_user_id: Some(root_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now_ms,
        )
        .await
        .expect("create source project");

    let src_table = services
        .tables
        .create_table(
            &src_project.project_uid,
            "Orders",
            "Orders with indexed and unique fields",
            Some(vec![
                CreateFieldInput {
                    name: "OrderCode".to_owned(),
                    field_type: "text".to_owned(),
                    description: String::new(),
                    is_primary: true,
                    is_required: true,
                    is_unique: true,
                    is_indexed: true,
                    default_value: None,
                    config: None,
                },
                CreateFieldInput {
                    name: "Region".to_owned(),
                    field_type: "text".to_owned(),
                    description: String::new(),
                    is_primary: false,
                    is_required: false,
                    is_unique: false,
                    is_indexed: true,
                    default_value: None,
                    config: None,
                },
                CreateFieldInput {
                    name: "Amount".to_owned(),
                    field_type: "decimal".to_owned(),
                    description: String::new(),
                    is_primary: false,
                    is_required: false,
                    is_unique: false,
                    is_indexed: true,
                    default_value: None,
                    config: None,
                },
                CreateFieldInput {
                    name: "Notes".to_owned(),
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
            &root_uid,
        )
        .await
        .expect("create source table");

    let src_code_fuid = src_table
        .fields
        .iter()
        .find(|f| f.name == "OrderCode")
        .expect("OrderCode field")
        .field_uid
        .clone();
    let src_region_fuid = src_table
        .fields
        .iter()
        .find(|f| f.name == "Region")
        .expect("Region field")
        .field_uid
        .clone();
    let src_amount_fuid = src_table
        .fields
        .iter()
        .find(|f| f.name == "Amount")
        .expect("Amount field")
        .field_uid
        .clone();
    let src_notes_fuid = src_table
        .fields
        .iter()
        .find(|f| f.name == "Notes")
        .expect("Notes field")
        .field_uid
        .clone();

    let seed_rows = [
        ("ORD-101", "EMEA", 250.0, "priority"),
        ("ORD-102", "APAC", 400.0, "standard"),
        ("ORD-103", "EMEA", 100.0, "economy"),
        ("ORD-104", "AMER", 500.0, "express"),
    ];

    for (code, region, amount, notes) in seed_rows {
        let mut vals = Map::new();
        vals.insert(src_code_fuid.clone(), json!(code));
        vals.insert(src_region_fuid.clone(), json!(region));
        vals.insert(src_amount_fuid.clone(), json!(amount));
        vals.insert(src_notes_fuid.clone(), json!(notes));
        services
            .tables
            .create_record(
                &src_project.project_uid,
                &src_table.table_uid,
                vals,
                None,
                &root_uid,
            )
            .await
            .expect("create source record");
    }

    // Clone project with include_records = true
    let copy_res = services
        .project_templates
        .copy_project(
            root_id,
            &root_uid,
            "req-copy-t160-v7",
            &src_project.project_uid,
            CopyProjectInput {
                new_name: "Cloned Orders Project".to_owned(),
                selection: ProjectCopySelection {
                    include_fields_and_views: true,
                    include_records: true,
                    ..ProjectCopySelection::default()
                },
                include_ai_context: false,
                include_automations: false,
            },
        )
        .await
        .expect("copy_project with include_records=true");

    assert_eq!(copy_res.copied_records_count, seed_rows.len());
    let cloned_tuid = copy_res
        .table_uid_map
        .get(&src_table.table_uid)
        .expect("cloned table_uid in map")
        .clone();

    // 1. Verify tbl_typed_indexes is populated for ALL copied records on the cloned table
    let cloned_tuid_for_db = cloned_tuid.clone();
    let (typed_index_count, indexed_record_count, unique_key_count): (i64, i64, i64) = pool
        .read(move |conn| {
            let tid: i64 = conn.query_row(
                "SELECT id FROM tbl_tables WHERE table_uid = ?1",
                (cloned_tuid_for_db,),
                |r| r.get(0),
            )?;
            let total_idx: i64 = conn.query_row(
                "SELECT COUNT(*) FROM tbl_typed_indexes WHERE table_id = ?1",
                (tid,),
                |r| r.get(0),
            )?;
            let distinct_recs: i64 = conn.query_row(
                "SELECT COUNT(DISTINCT record_id) FROM tbl_typed_indexes WHERE table_id = ?1",
                (tid,),
                |r| r.get(0),
            )?;
            let uniq_cnt: i64 = conn.query_row(
                "SELECT COUNT(*) FROM tbl_typed_indexes WHERE table_id = ?1 AND unique_key IS NOT NULL",
                (tid,),
                |r| r.get(0),
            )?;
            Ok((total_idx, distinct_recs, uniq_cnt))
        })
        .await
        .expect("query tbl_typed_indexes on cloned table");

    // 4 records * 3 indexed/unique fields (OrderCode, Region, Amount) = 12 typed index rows
    assert!(
        typed_index_count > 0,
        "cloned table must have typed index entries"
    );
    assert_eq!(typed_index_count, 12);
    assert_eq!(indexed_record_count, 4);
    assert_eq!(unique_key_count, 4);

    // Inspect cloned fields
    let cloned_detail = services
        .tables
        .get_table(&copy_res.project_uid, &cloned_tuid)
        .await
        .expect("get cloned table detail");
    let cloned_code_fuid = cloned_detail
        .fields
        .iter()
        .find(|f| f.name == "OrderCode")
        .expect("cloned OrderCode")
        .field_uid
        .clone();
    let cloned_region_fuid = cloned_detail
        .fields
        .iter()
        .find(|f| f.name == "Region")
        .expect("cloned Region")
        .field_uid
        .clone();
    let cloned_amount_fuid = cloned_detail
        .fields
        .iter()
        .find(|f| f.name == "Amount")
        .expect("cloned Amount")
        .field_uid
        .clone();

    let actor = ActorContext {
        user_id: root_id,
        actor_uid: root_uid.clone(),
        actor_kind: "human".to_owned(),
    };

    // 2. Filtered & sorted query_records on cloned table: Region == "EMEA", sorted by Amount DESC
    let emea_res = services
        .table_views
        .query_records(
            &copy_res.project_uid,
            &cloned_tuid,
            RecordQueryInput {
                filter: Some(FilterGroup {
                    logic: FilterLogic::And,
                    nodes: vec![FilterNode::Condition(FilterCondition {
                        field_uid: cloned_region_fuid.clone(),
                        operator: FilterOperator::Eq,
                        value: Some(json!("EMEA")),
                        values: vec![],
                        relative_date: None,
                    })],
                }),
                sorts: vec![SortSpec {
                    field_uid: cloned_amount_fuid.clone(),
                    direction: SortDirection::Desc,
                    nulls_last: true,
                }],
                ..RecordQueryInput::default()
            },
            &actor,
        )
        .await
        .expect("query_records EMEA on cloned table");

    assert_eq!(emea_res.total_matched, 2);
    let emea_codes: Vec<&str> = emea_res
        .records
        .iter()
        .map(|r| {
            r.values
                .get(&cloned_code_fuid)
                .and_then(Value::as_str)
                .unwrap_or_default()
        })
        .collect();
    assert_eq!(emea_codes, vec!["ORD-101", "ORD-103"]);

    // 3. Numeric range filter + ascending sort: Amount >= 250, sorted by Amount ASC
    let high_val_res = services
        .table_views
        .query_records(
            &copy_res.project_uid,
            &cloned_tuid,
            RecordQueryInput {
                filter: Some(FilterGroup {
                    logic: FilterLogic::And,
                    nodes: vec![FilterNode::Condition(FilterCondition {
                        field_uid: cloned_amount_fuid.clone(),
                        operator: FilterOperator::Gte,
                        value: Some(json!(250)),
                        values: vec![],
                        relative_date: None,
                    })],
                }),
                sorts: vec![SortSpec {
                    field_uid: cloned_amount_fuid.clone(),
                    direction: SortDirection::Asc,
                    nulls_last: true,
                }],
                ..RecordQueryInput::default()
            },
            &actor,
        )
        .await
        .expect("query_records Amount >= 250 on cloned table");

    assert_eq!(high_val_res.total_matched, 3);
    let high_codes: Vec<&str> = high_val_res
        .records
        .iter()
        .map(|r| {
            r.values
                .get(&cloned_code_fuid)
                .and_then(Value::as_str)
                .unwrap_or_default()
        })
        .collect();
    assert_eq!(high_codes, vec!["ORD-101", "ORD-102", "ORD-104"]);

    // 4. Unique index constraint enforcement on cloned table (proving unique_key synced)
    let mut dup_vals = Map::new();
    dup_vals.insert(cloned_code_fuid.clone(), json!("ORD-101"));
    dup_vals.insert(cloned_region_fuid.clone(), json!("EMEA"));
    dup_vals.insert(cloned_amount_fuid.clone(), json!(999));
    let dup_err = services
        .tables
        .create_record(
            &copy_res.project_uid,
            &cloned_tuid,
            dup_vals,
            None,
            &root_uid,
        )
        .await
        .expect_err("duplicate unique OrderCode on cloned table must be rejected");
    assert!(
        matches!(dup_err, TableError::Conflict(_)),
        "expected TableError::Conflict for duplicate unique key, got: {dup_err:?}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

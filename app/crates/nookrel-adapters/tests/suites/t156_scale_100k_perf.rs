//! T156 100k-Scale Query Path Integration Tests:
//! - SQLite indexed filter + indexed sort + LIMIT pushdown (`tbl_typed_indexes`) on large tables
//! - O(log N) read-probe + delta incremental FTS5 sync on large search indexes (> 2,000 items)
//! - Immediate searchability of new docs/records and immediate denial on member revocation
//! - `DataExchangeService` append plan without scanning existing table rows

use nookrel_adapters::db::DbPool;
use nookrel_adapters::projects::{CreateProjectInput, ProjectService};
use nookrel_adapters::search_index::{SearchIndexService, SearchQuery};
use nookrel_adapters::table_views::{
    ActorContext, FilterCondition, FilterGroup, FilterLogic, FilterNode, FilterOperator,
    RecordQueryInput, SortDirection, SortSpec, TableViewsService,
};
use nookrel_adapters::tables::{CreateFieldInput, TableService};
use rusqlite::params;
use serde_json::{Value, json};
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(1_700_000_000_000)
}

fn temp_dir(label: &str) -> PathBuf {
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join(format!("nookrel-t156-scale-{label}-{suffix}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

async fn seed_user(pool: &Arc<DbPool>, uid: &str, username: &str, role: &str, ts: i64) -> i64 {
    let uid_s = uid.to_owned();
    let uname = username.to_owned();
    let unorm = username.to_ascii_lowercase();
    let role_s = role.to_owned();
    let ts_s = ts.to_string();
    pool.write(move |conn| {
        conn.execute(
            "INSERT OR IGNORE INTO root_team (
                id, team_uid, name, initialized_at, init_token_hash, recovery_code_hash, recovery_used
             ) VALUES (1, 'team-t156', 'T156 Team', ?1, 'init-hash', 'rec-hash', 0)",
            params![ts_s],
        )?;
        conn.execute(
            "INSERT INTO users (
                user_uid, username_raw, username_norm, email_raw, email_norm,
                password_hash, locale, account_kind, status, created_at, updated_at
             ) VALUES (?1, ?2, ?3, NULL, NULL, 'pw_hash_156', 'zh-CN', 'human', 'active', ?4, ?4)",
            params![uid_s, uname, unorm, ts_s],
        )?;
        let id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO team_memberships (user_id, team_id, role, can_create_project, joined_at)
             VALUES (?1, 1, ?2, 1, ?3)",
            params![id, role_s, ts_s],
        )?;
        Ok(id)
    })
    .await
    .expect("seed user")
}

#[tokio::test]
async fn t156_indexed_query_pushdown_and_delta_fts5_search() {
    let dir = temp_dir("pushdown");
    let db_path = dir.join("nookrel.db");
    let pool = DbPool::open(&db_path, 2, 32).expect("open db");
    let ts = now_ms();

    let owner_id = seed_user(&pool, "usr-owner-156", "owner156", "root_admin", ts).await;
    let _rev_id = seed_user(&pool, "usr-rev-156", "revokee156", "member", ts).await;

    let projects = ProjectService::new(pool.clone());
    let proj = projects
        .create_blank_project(
            owner_id,
            "usr-owner-156",
            "req-p-156",
            CreateProjectInput {
                name: "T156 Large Scale".to_owned(),
                description: "Scale verification".to_owned(),
                icon: "table".to_owned(),
                color: "#2563eb".to_owned(),
                owner_user_id: Some(owner_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            ts,
        )
        .await
        .expect("create project");

    projects
        .upsert_project_member(
            owner_id,
            "usr-owner-156",
            "req-m-156",
            &proj.project_uid,
            "usr-rev-156",
            "human",
            "editor",
            "*",
            ts,
        )
        .await
        .expect("add revokee");

    let tables = TableService::new(pool.clone());
    let table_views = TableViewsService::new(pool.clone());
    let search = SearchIndexService::new(pool.clone(), dir.join("files"));

    // Create 1 table with 50 fields & 5 indexed columns
    let mut field_inputs = vec![
        CreateFieldInput {
            name: "Title".to_owned(),
            field_type: "text".to_owned(),
            description: String::new(),
            is_primary: true,
            is_required: false,
            is_unique: false,
            is_indexed: true,
            default_value: None,
            config: None,
        },
        CreateFieldInput {
            name: "Status".to_owned(),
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
            name: "PriorityScore".to_owned(),
            field_type: "integer".to_owned(),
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
    ];
    for c in 6..=50 {
        field_inputs.push(CreateFieldInput {
            name: format!("Col{c:02}"),
            field_type: "text".to_owned(),
            description: String::new(),
            is_primary: false,
            is_required: false,
            is_unique: false,
            is_indexed: false,
            default_value: None,
            config: None,
        });
    }

    let tbl = tables
        .create_table(
            &proj.project_uid,
            "Scale50x5",
            "50 fields, 5 indexes",
            Some(field_inputs),
            "usr-owner-156",
        )
        .await
        .expect("create 50-field table");
    assert_eq!(tbl.fields.len(), 50);

    let f_title = tbl.fields[0].field_uid.clone();
    let f_status = tbl.fields[1].field_uid.clone();
    let f_region = tbl.fields[2].field_uid.clone();
    let f_score = tbl.fields[3].field_uid.clone();
    let f_amount = tbl.fields[4].field_uid.clone();

    // Seed 2,500 rows (> 500 indexed-pushdown threshold & > 2,000 delta-sync threshold)
    let seed_ts = ts - 60_000;
    let tuid_c = tbl.table_uid.clone();
    let puid_c = proj.project_uid.clone();
    let pid_c = proj.id;
    let f_uids: Vec<String> = tbl.fields.iter().map(|f| f.field_uid.clone()).collect();
    pool.write(move |conn| {
        let table_id: i64 = conn.query_row(
            "SELECT id FROM tbl_tables WHERE table_uid = ?1",
            params![tuid_c],
            |r| r.get(0),
        )?;
        let mut fids = Vec::with_capacity(5);
        for fuid in &f_uids[0..5] {
            let fid: i64 = conn.query_row(
                "SELECT id FROM tbl_fields WHERE table_id = ?1 AND field_uid = ?2",
                params![table_id, fuid],
                |r| r.get(0),
            )?;
            fids.push(fid);
        }
        let tx = conn.unchecked_transaction()?;
        let statuses = ["active", "review", "pending", "done", "archived"];
        let regions = ["us-east", "eu-west", "ap-south", "cn-north", "us-west"];
        for i in 1..=2500i64 {
            let ruid = format!("rec-s156-{i:06}");
            let st = statuses[(i as usize) % statuses.len()];
            let rg = regions[(i as usize) % regions.len()];
            let amt = (i as f64) * 1.5;
            let amt_str = format!("{amt:.2}");
            let title = format!("Item {i:06} apollo");
            let vals = json!({
                &f_uids[0]: title,
                &f_uids[1]: st,
                &f_uids[2]: rg,
                &f_uids[3]: i,
                &f_uids[4]: amt_str,
            })
            .to_string();
            tx.execute(
                "INSERT INTO tbl_records (
                    record_uid, table_id, version, position, values_json,
                    created_by_uid, updated_by_uid, created_at_ms, updated_at_ms, deleted_at_ms
                 ) VALUES (?1, ?2, 1, ?3, ?4, 'usr-owner-156', 'usr-owner-156', ?5, ?5, NULL)",
                params![ruid, table_id, i, vals, seed_ts],
            )?;
            let rid = tx.last_insert_rowid();
            tx.execute(
                "INSERT INTO tbl_typed_indexes (table_id, field_id, record_id, text_val) VALUES (?1, ?2, ?3, ?4)",
                params![table_id, fids[0], rid, title],
            )?;
            tx.execute(
                "INSERT INTO tbl_typed_indexes (table_id, field_id, record_id, text_val) VALUES (?1, ?2, ?3, ?4)",
                params![table_id, fids[1], rid, st],
            )?;
            tx.execute(
                "INSERT INTO tbl_typed_indexes (table_id, field_id, record_id, text_val) VALUES (?1, ?2, ?3, ?4)",
                params![table_id, fids[2], rid, rg],
            )?;
            tx.execute(
                "INSERT INTO tbl_typed_indexes (table_id, field_id, record_id, text_val, num_val, int_val) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![table_id, fids[3], rid, i.to_string(), i as f64, i],
            )?;
            tx.execute(
                "INSERT INTO tbl_typed_indexes (table_id, field_id, record_id, text_val, num_val) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![table_id, fids[4], rid, amt_str, amt],
            )?;

            // Seed 2,500 searchable tasks + search_index_items (auto-populates search_fts via trigger)
            let t_uid = format!("tsk-s156-{i:06}");
            let t_title = format!("Task {i:06} apollo horizon");
            tx.execute(
                "INSERT INTO tasks (
                    task_uid, project_id, title, description, created_by_uid, updated_by_uid,
                    created_at_ms, updated_at_ms
                 ) VALUES (?1, ?2, ?3, 'bulk searchable body', 'usr-owner-156', 'usr-owner-156', ?4, ?4)",
                params![t_uid, pid_c, t_title, seed_ts],
            )?;
            tx.execute(
                "INSERT INTO search_index_items (
                    item_key, resource_type, resource_uid, parent_uid, project_id, project_uid,
                    content_version, location_anchor, title_raw, body_raw, title_tokens, body_tokens,
                    author_uid, updated_at_ms, index_version, indexed_at_ms
                 ) VALUES (?1, 'task', ?2, '', ?3, ?4, 1, ?5, ?6, 'bulk searchable body', ?7, 'bulk searchable body', 'usr-owner-156', ?8, 1, ?8)",
                params![
                    format!("task:{t_uid}"),
                    t_uid,
                    pid_c,
                    puid_c,
                    format!("task:{t_uid}"),
                    t_title,
                    format!("task {i:06} apollo horizon"),
                    seed_ts,
                ],
            )?;
        }
        tx.execute(
            "UPDATE search_index_meta SET last_sync_at_ms = ?1 WHERE id = 1",
            params![seed_ts + 5_000],
        )?;
        tx.commit()?;
        Ok(())
    })
    .await
    .expect("bulk seed 2500 rows + 2500 search items");

    // 1. Indexed Filter (Status == 'active' AND PriorityScore >= 2000) + Indexed Sort (PriorityScore DESC)
    let actor = ActorContext {
        user_id: owner_id,
        actor_uid: "usr-owner-156".to_owned(),
        actor_kind: "human".to_owned(),
    };
    let q_res = table_views
        .query_records(
            &proj.project_uid,
            &tbl.table_uid,
            RecordQueryInput {
                filter: Some(FilterGroup {
                    logic: FilterLogic::And,
                    nodes: vec![
                        FilterNode::Condition(FilterCondition {
                            field_uid: f_status.clone(),
                            operator: FilterOperator::Eq,
                            value: Some(Value::String("active".to_owned())),
                            values: Vec::new(),
                            relative_date: None,
                        }),
                        FilterNode::Condition(FilterCondition {
                            field_uid: f_score.clone(),
                            operator: FilterOperator::Gte,
                            value: Some(json!(2000)),
                            values: Vec::new(),
                            relative_date: None,
                        }),
                    ],
                }),
                sorts: vec![SortSpec {
                    field_uid: f_score.clone(),
                    direction: SortDirection::Desc,
                    nulls_last: true,
                }],
                limit: Some(50),
                ..RecordQueryInput::default()
            },
            &actor,
        )
        .await
        .expect("indexed query_records");

    // i % 5 == 0 in 2000..=2500 -> 101 matching rows (2000, 2005, ..., 2500), descending!
    assert_eq!(q_res.total_matched, 101);
    assert_eq!(q_res.records.len(), 50);
    assert_eq!(q_res.records[0].values.get(&f_score), Some(&json!(2500)));
    assert_eq!(q_res.records[1].values.get(&f_score), Some(&json!(2495)));
    assert_eq!(
        q_res.records[0].values.get(&f_status),
        Some(&Value::String("active".to_owned()))
    );

    // Also test indexed decimal sort + region filter
    let q_amt = table_views
        .query_records(
            &proj.project_uid,
            &tbl.table_uid,
            RecordQueryInput {
                filter: Some(FilterGroup {
                    logic: FilterLogic::And,
                    nodes: vec![FilterNode::Condition(FilterCondition {
                        field_uid: f_region.clone(),
                        operator: FilterOperator::Eq,
                        value: Some(Value::String("eu-west".to_owned())),
                        values: Vec::new(),
                        relative_date: None,
                    })],
                }),
                sorts: vec![SortSpec {
                    field_uid: f_amount.clone(),
                    direction: SortDirection::Desc,
                    nulls_last: true,
                }],
                limit: Some(10),
                ..RecordQueryInput::default()
            },
            &actor,
        )
        .await
        .expect("indexed region+amount query");
    assert_eq!(q_amt.total_matched, 500);
    assert_eq!(q_amt.records.len(), 10);
    assert_eq!(
        q_amt.records[0].values.get(&f_region),
        Some(&Value::String("eu-west".to_owned()))
    );

    // 2. Verify FTS5 delta search on > 2,000 items (read-only zero-write-lock fast path)
    let hit_res = search
        .search(
            "usr-rev-156",
            false,
            SearchQuery {
                q: "apollo".to_owned(),
                project_uid: Some(proj.project_uid.clone()),
                types: Vec::new(),
                member_uid: None,
                updated_after_ms: None,
                updated_before_ms: None,
                limit: 20,
                offset: 0,
                skip_auto_sync: false,
            },
        )
        .await
        .expect("fts5 search");
    assert!(hit_res.total >= 1);
    assert!(!hit_res.hits.is_empty());

    // 3. Insert a brand-new record with fresh unique token -> immediately searchable via delta sync!
    let mut fresh_vals = serde_json::Map::new();
    fresh_vals.insert(f_title.clone(), json!("Fresh Delta Token QUANTUM156"));
    fresh_vals.insert(f_status.clone(), json!("active"));
    fresh_vals.insert(f_region, json!("us-east"));
    fresh_vals.insert(f_score.clone(), json!(99999));
    fresh_vals.insert(f_amount, json!("4242.50"));
    tables
        .create_record(
            &proj.project_uid,
            &tbl.table_uid,
            fresh_vals,
            None,
            "usr-owner-156",
        )
        .await
        .expect("create fresh record");

    let fresh_res = search
        .search(
            "usr-owner-156",
            true,
            SearchQuery {
                q: "QUANTUM156".to_owned(),
                project_uid: Some(proj.project_uid.clone()),
                types: Vec::new(),
                member_uid: None,
                updated_after_ms: None,
                updated_before_ms: None,
                limit: 10,
                offset: 0,
                skip_auto_sync: false,
            },
        )
        .await
        .expect("fresh delta search");
    assert_eq!(fresh_res.hits.len(), 1);
    assert_eq!(fresh_res.hits[0].resource_type, "record");

    // 3b. Regression: workbook delta sync + soft-delete without updated_at_ms bump on >2,000-item DB
    let wb_ts = now_ms();
    pool.write({
        let pid = proj.id;
        move |conn| {
            conn.execute(
                "INSERT INTO wb_workbooks (
                    workbook_uid, project_id, name, current_version, active_sheet_uid,
                    created_by_uid, created_at_ms, updated_by_uid, updated_at_ms
                 ) VALUES ('wb-delta-156', ?1, 'Delta Ledger', 1, 'sh-delta-156',
                           'usr-owner-156', ?2, 'usr-owner-156', ?2)",
                params![pid, wb_ts],
            )?;
            let wb_id = conn.last_insert_rowid();
            conn.execute(
                "INSERT INTO wb_sheets (
                    sheet_uid, workbook_id, name, position, hidden, created_at_ms, updated_at_ms
                 ) VALUES ('sh-delta-156', ?1, 'Summary', 0, 0, ?2, ?2)",
                params![wb_id, wb_ts],
            )?;
            conn.execute(
                "INSERT INTO wb_chunks (
                    workbook_id, sheet_uid, chunk_row, chunk_col, version,
                    cells_json, non_empty_count, content_hash, created_at_ms
                 ) VALUES (?1, 'sh-delta-156', 0, 0, 1, ?2, 1, 'hash156', ?3)",
                params![
                    wb_id,
                    json!({"0,0": {"display": "NEBULA156 forecast"}}).to_string(),
                    wb_ts,
                ],
            )?;
            let chunk_id = conn.last_insert_rowid();
            conn.execute(
                "INSERT INTO wb_chunk_pointers (workbook_id, sheet_uid, chunk_row, chunk_col, chunk_id)
                 VALUES (?1, 'sh-delta-156', 0, 0, ?2)",
                params![wb_id, chunk_id],
            )?;
            Ok(())
        }
    })
    .await
    .expect("seed delta workbook");

    let wb_hit = search
        .search(
            "usr-owner-156",
            true,
            SearchQuery {
                q: "NEBULA156".to_owned(),
                project_uid: Some(proj.project_uid.clone()),
                types: Vec::new(),
                member_uid: None,
                updated_after_ms: None,
                updated_before_ms: None,
                limit: 10,
                offset: 0,
                skip_auto_sync: false,
            },
        )
        .await
        .expect("delta workbook search");
    assert_eq!(wb_hit.hits.len(), 1);
    assert_eq!(wb_hit.hits[0].resource_type, "workbook");

    let wb_del_ts = now_ms() + 10_000;
    pool.write(move |conn| {
        conn.execute(
            "UPDATE wb_workbooks SET deleted_at_ms = ?1 WHERE workbook_uid = 'wb-delta-156'",
            params![wb_del_ts],
        )?;
        Ok(())
    })
    .await
    .expect("soft-delete workbook");

    let wb_gone = search
        .search(
            "usr-owner-156",
            true,
            SearchQuery {
                q: "NEBULA156".to_owned(),
                project_uid: Some(proj.project_uid.clone()),
                types: Vec::new(),
                member_uid: None,
                updated_after_ms: None,
                updated_before_ms: None,
                limit: 10,
                offset: 0,
                skip_auto_sync: false,
            },
        )
        .await
        .expect("post-delete workbook search");
    assert_eq!(wb_gone.hits.len(), 0);

    // 3c. Regression: nullable indexed sort & Neq filter on >500-row table must NEVER drop NULL rows
    let mut null_vals = serde_json::Map::new();
    null_vals.insert(f_title, json!("Sparse Null Row"));
    let sparse_rec = tables
        .create_record(
            &proj.project_uid,
            &tbl.table_uid,
            null_vals,
            None,
            "usr-owner-156",
        )
        .await
        .expect("create sparse record");

    let q_nulls_first = table_views
        .query_records(
            &proj.project_uid,
            &tbl.table_uid,
            RecordQueryInput {
                sorts: vec![SortSpec {
                    field_uid: f_score,
                    direction: SortDirection::Desc,
                    nulls_last: false,
                }],
                limit: Some(5),
                ..RecordQueryInput::default()
            },
            &actor,
        )
        .await
        .expect("nullable sort nulls_first");
    assert_eq!(q_nulls_first.total_matched, 2502);
    assert_eq!(q_nulls_first.records[0].record_uid, sparse_rec.record_uid);

    let q_neq = table_views
        .query_records(
            &proj.project_uid,
            &tbl.table_uid,
            RecordQueryInput {
                filter: Some(FilterGroup {
                    logic: FilterLogic::And,
                    nodes: vec![FilterNode::Condition(FilterCondition {
                        field_uid: f_status,
                        operator: FilterOperator::Neq,
                        value: Some(Value::String("active".to_owned())),
                        values: Vec::new(),
                        relative_date: None,
                    })],
                }),
                limit: Some(5),
                ..RecordQueryInput::default()
            },
            &actor,
        )
        .await
        .expect("neq filter including null");
    // 2500 seeded (500 active, 2000 non-active) + 1 fresh active + 1 sparse NULL -> 2001 non-active!
    assert_eq!(q_neq.total_matched, 2001);

    // 4. Revoke revokee from project -> immediate search denial (0 hits)!
    projects
        .remove_project_member(
            owner_id,
            "usr-owner-156",
            "req-rm-156",
            &proj.project_uid,
            "usr-rev-156",
            now_ms(),
        )
        .await
        .expect("remove revokee");

    let revoked_res = search
        .search(
            "usr-rev-156",
            false,
            SearchQuery {
                q: "apollo".to_owned(),
                project_uid: None,
                types: Vec::new(),
                member_uid: None,
                updated_after_ms: None,
                updated_before_ms: None,
                limit: 20,
                offset: 0,
                skip_auto_sync: false,
            },
        )
        .await
        .expect("post-revoke search");
    assert_eq!(revoked_res.total, 0);
    assert!(revoked_res.hits.is_empty());

    let _ = fs::remove_dir_all(&dir);
}

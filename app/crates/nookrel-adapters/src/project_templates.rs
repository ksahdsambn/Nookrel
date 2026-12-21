use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::authz::{agent_membership_allows_project_view, resolve_effective_membership_subject};
use crate::db::{DbError, DbPool};
use crate::observability::record_denied_audit;
use crate::projects::{HomeModuleConfig, HomeQuickLink, default_home_modules};
use crate::table_fields::register_field_dependency;
use serde_json::{Value, json};

#[derive(Debug, Error)]
pub enum TemplateError {
    #[error("database error: {0}")]
    Db(#[from] DbError),
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HomeTemplateRecord {
    pub template_uid: String,
    pub name: String,
    pub description: String,
    pub modules: Vec<HomeModuleConfig>,
    pub source_project_uid: Option<String>,
    pub created_by_uid: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuiltinProjectTemplate {
    pub template_key: String,
    pub name_zh: String,
    pub name_en: String,
    pub description_zh: String,
    pub description_en: String,
    pub tables: Vec<String>,
    pub task_lists: Vec<String>,
    pub starter_doc: String,
    pub includes_workbook: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateFromTemplateInput {
    pub template_key: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub home_template_uid: Option<String>,
    #[serde(default)]
    pub locale: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateFromTemplateResult {
    pub project_uid: String,
    pub name: String,
    pub template_key: String,
    pub created_tables: Vec<String>,
    pub created_docs: Vec<String>,
    pub created_workbooks: Vec<String>,
    pub created_task_lists: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectCopyOptionsSummary {
    pub source_project_uid: String,
    pub source_project_name: String,
    pub counts: ProjectCopyResourceCounts,
    pub defaults: ProjectCopySelection,
    pub always_excluded: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectCopyResourceCounts {
    pub home_modules: i64,
    pub tables: i64,
    pub views: i64,
    pub records: i64,
    pub task_lists: i64,
    pub docs: i64,
    pub files: i64,
    pub members: i64,
    pub has_ai_context: bool,
    pub automations: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectCopySelection {
    #[serde(default = "default_true")]
    pub include_home: bool,
    #[serde(default = "default_true")]
    pub include_fields_and_views: bool,
    #[serde(default = "default_true")]
    pub include_task_templates: bool,
    #[serde(default)]
    pub include_docs: bool,
    #[serde(default)]
    pub include_records: bool,
    #[serde(default)]
    pub include_files: bool,
    #[serde(default)]
    pub include_members: bool,
    #[serde(default)]
    pub include_ai_context: bool,
    #[serde(default)]
    pub include_automations: bool,
    #[serde(default)]
    pub selected_member_uids: Vec<String>,
    /// Explicit mapping for cross-project relation targets: source_target_table_uid -> dest_target_table_uid
    #[serde(default)]
    pub relation_target_mappings: HashMap<String, String>,
}

fn default_true() -> bool {
    true
}

impl Default for ProjectCopySelection {
    fn default() -> Self {
        Self {
            include_home: true,
            include_fields_and_views: true,
            include_task_templates: true,
            include_docs: false,
            include_records: false,
            include_files: false,
            include_members: false,
            include_ai_context: false,
            include_automations: false,
            selected_member_uids: Vec::new(),
            relation_target_mappings: HashMap::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CopyProjectInput {
    #[serde(alias = "name")]
    pub new_name: String,
    #[serde(default)]
    pub selection: ProjectCopySelection,
    #[serde(default)]
    pub include_ai_context: bool,
    #[serde(default)]
    pub include_automations: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CopyProjectResult {
    pub project_uid: String,
    pub name: String,
    pub source_project_uid: String,
    pub table_uid_map: HashMap<String, String>,
    pub view_uid_map: HashMap<String, String>,
    pub doc_uid_map: HashMap<String, String>,
    pub file_uid_map: HashMap<String, String>,
    pub automation_uid_map: HashMap<String, String>,
    pub copied_records_count: usize,
    pub copied_files_count: usize,
    pub copied_members_count: usize,
    pub copied_ai_context: bool,
    pub copied_automations_count: usize,
    pub rebuilt_references_count: usize,
    pub mapped_relations_count: usize,
    pub always_excluded: Vec<String>,
}

struct LocalizedStarterLabels {
    tables: Vec<String>,
    task_lists: Vec<String>,
    starter_doc: String,
    workbook_name: String,
    primary_field_name: String,
    status_field_name: String,
    status_options: Vec<(&'static str, &'static str)>,
    default_view_name: String,
}

fn localized_starter_labels(tpl: &BuiltinProjectTemplate, is_en: bool) -> LocalizedStarterLabels {
    if !is_en {
        return LocalizedStarterLabels {
            tables: tpl.tables.clone(),
            task_lists: tpl.task_lists.clone(),
            starter_doc: tpl.starter_doc.clone(),
            workbook_name: "月度汇总工作簿".to_owned(),
            primary_field_name: "名称".to_owned(),
            status_field_name: "状态".to_owned(),
            status_options: vec![
                ("待开始", "#64748b"),
                ("进行中", "#2563eb"),
                ("已完成", "#16a34a"),
            ],
            default_view_name: "默认网格视图".to_owned(),
        };
    }

    let (tables, task_lists, starter_doc) = match tpl.template_key.as_str() {
        "asset_management" => (
            vec!["Asset Ledger".to_owned(), "Vendor Directory".to_owned()],
            vec![
                "Inventory Plan".to_owned(),
                "Maintenance & Disposal".to_owned(),
            ],
            "Asset Management Policy".to_owned(),
        ),
        "software_dev" => (
            vec!["Requirements & Bugs".to_owned()],
            vec![
                "To Do".to_owned(),
                "In Progress".to_owned(),
                "In Review".to_owned(),
            ],
            "Architecture & Release Guide".to_owned(),
        ),
        "web_ops" => (
            vec!["Content Schedule".to_owned()],
            vec!["This Week".to_owned(), "Audits & Optimization".to_owned()],
            "Web Operations Playbook".to_owned(),
        ),
        "finance_records" => (
            vec!["Income & Expense Ledger".to_owned()],
            vec!["Monthly Reconciliation".to_owned()],
            "Accounting & Reimbursement Policy".to_owned(),
        ),
        "knowledge_base" => (
            vec!["Reference Index".to_owned()],
            vec!["Inbox to Organize".to_owned()],
            "Knowledge Base Home".to_owned(),
        ),
        "personal_todo" => (
            vec!["Personal Tasks".to_owned()],
            vec!["Today".to_owned(), "This Week".to_owned()],
            "Quick Notes".to_owned(),
        ),
        _ => (
            tpl.tables.clone(),
            tpl.task_lists.clone(),
            tpl.starter_doc.clone(),
        ),
    };

    LocalizedStarterLabels {
        tables,
        task_lists,
        starter_doc,
        workbook_name: "Monthly Summary Workbook".to_owned(),
        primary_field_name: "Name".to_owned(),
        status_field_name: "Status".to_owned(),
        status_options: vec![
            ("To Do", "#64748b"),
            ("In Progress", "#2563eb"),
            ("Done", "#16a34a"),
        ],
        default_view_name: "Default Grid View".to_owned(),
    }
}

#[derive(Clone)]
pub struct ProjectTemplateService {
    pool: Arc<DbPool>,
}

impl ProjectTemplateService {
    pub fn new(pool: Arc<DbPool>) -> Self {
        Self { pool }
    }

    pub fn builtin_templates() -> Vec<BuiltinProjectTemplate> {
        vec![
            BuiltinProjectTemplate {
                template_key: "asset_management".to_owned(),
                name_zh: "资产管理".to_owned(),
                name_en: "Asset Management".to_owned(),
                description_zh: "固定资产台账、领用与折旧跟踪、供应商关联与盘点清单".to_owned(),
                description_en: "Fixed asset ledger, vendor relations, and inventory checklists"
                    .to_owned(),
                tables: vec!["资产台账".to_owned(), "供应商名录".to_owned()],
                task_lists: vec!["盘点计划".to_owned(), "维修与报废".to_owned()],
                starter_doc: "资产管理制度说明".to_owned(),
                includes_workbook: false,
            },
            BuiltinProjectTemplate {
                template_key: "software_dev".to_owned(),
                name_zh: "软件研发".to_owned(),
                name_en: "Software Development".to_owned(),
                description_zh: "需求与缺陷跟踪表、研发规范文档、迭代任务清单".to_owned(),
                description_en:
                    "Requirements & bug tracker, engineering spec doc, sprint task lists".to_owned(),
                tables: vec!["需求与缺陷".to_owned()],
                task_lists: vec![
                    "待开发".to_owned(),
                    "进行中".to_owned(),
                    "待验收".to_owned(),
                ],
                starter_doc: "架构与发布规范".to_owned(),
                includes_workbook: false,
            },
            BuiltinProjectTemplate {
                template_key: "web_ops".to_owned(),
                name_zh: "网站运营".to_owned(),
                name_en: "Web Operations".to_owned(),
                description_zh: "内容发布排期表、运营手册与每周巡检清单".to_owned(),
                description_en: "Content publishing calendar, ops playbook, weekly checklists"
                    .to_owned(),
                tables: vec!["内容排期".to_owned()],
                task_lists: vec!["本周排期".to_owned(), "巡检与优化".to_owned()],
                starter_doc: "网站运营手册".to_owned(),
                includes_workbook: false,
            },
            BuiltinProjectTemplate {
                template_key: "finance_records".to_owned(),
                name_zh: "财务记录".to_owned(),
                name_en: "Finance Records".to_owned(),
                description_zh: "收支台账、月度试算工作簿与报销制度文档".to_owned(),
                description_en: "Income/expense ledger, monthly workbook, reimbursement policy"
                    .to_owned(),
                tables: vec!["收支台账".to_owned()],
                task_lists: vec!["月结核对".to_owned()],
                starter_doc: "财务记账与报销规范".to_owned(),
                includes_workbook: true,
            },
            BuiltinProjectTemplate {
                template_key: "knowledge_base".to_owned(),
                name_zh: "知识整理".to_owned(),
                name_en: "Knowledge Base".to_owned(),
                description_zh: "资料索引表、知识库目录文档与定期复盘清单".to_owned(),
                description_en: "Reference index table, wiki starter doc, review checklists"
                    .to_owned(),
                tables: vec!["资料索引".to_owned()],
                task_lists: vec!["待整理资料".to_owned()],
                starter_doc: "知识库导航".to_owned(),
                includes_workbook: false,
            },
            BuiltinProjectTemplate {
                template_key: "personal_todo".to_owned(),
                name_zh: "个人待办".to_owned(),
                name_en: "Personal Todo".to_owned(),
                description_zh: "轻量化日常待办表、今日/本周任务列表与随手记文档".to_owned(),
                description_en:
                    "Lightweight personal task table, Today/This Week lists, quick notes".to_owned(),
                tables: vec!["个人事项".to_owned()],
                task_lists: vec!["今日待办".to_owned(), "本周计划".to_owned()],
                starter_doc: "随手记".to_owned(),
                includes_workbook: false,
            },
        ]
    }

    /// Save a project's current home layout as a reusable home template (`project_admin` or `root_admin` only).
    pub async fn save_home_template(
        &self,
        actor_uid: &str,
        source_project_uid: &str,
        name: &str,
        description: &str,
    ) -> Result<HomeTemplateRecord, TemplateError> {
        let trimmed = name.trim();
        if trimmed.is_empty() || trimmed.len() > 80 {
            return Err(TemplateError::InvalidInput(
                "invalid template name".to_owned(),
            ));
        }
        let actor = actor_uid.to_owned();
        let src_puid = source_project_uid.to_owned();
        let tpl_name = trimmed.to_owned();
        let tpl_desc = description.trim().to_owned();

        let res: Result<HomeTemplateRecord, TemplateError> = self
            .pool
            .write(move |conn| {
                let now = now_ms();
                let pid: Option<i64> = conn
                    .query_row(
                        "SELECT id FROM projects WHERE project_uid = ?1 AND status != 'deleted'",
                        params![src_puid],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(pid) = pid else {
                    return Ok(Err(TemplateError::NotFound(
                        "source project not found".to_owned(),
                    )));
                };

                let is_root_admin: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM team_memberships tm
                     JOIN users u ON u.id = tm.user_id
                     WHERE u.user_uid = ?1 AND tm.role = 'root_admin'",
                    params![actor],
                    |r| r.get(0),
                )?;
                let (eff_subject, _) = resolve_effective_membership_subject(conn, &actor)?;
                let is_project_admin: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM project_memberships
                     WHERE project_id = ?1 AND subject_uid = ?2 AND role = 'project_admin'",
                    params![pid, eff_subject],
                    |r| r.get(0),
                )?;
                if is_root_admin == 0 && is_project_admin == 0 {
                    return Ok(Err(TemplateError::Forbidden(
                        "only project administrators can save home templates".to_owned(),
                    )));
                }

                let layout_str: Option<String> = conn
                    .query_row(
                        "SELECT layout_json FROM project_home_layouts WHERE project_id = ?1",
                        params![pid],
                        |r| r.get(0),
                    )
                    .optional()?;
                let mut modules: Vec<HomeModuleConfig> = layout_str
                    .and_then(|s| serde_json::from_str(&s).ok())
                    .unwrap_or_else(default_home_modules);
                // Strip project-specific pinned UIDs so the saved home template is cleanly reusable
                for m in &mut modules {
                    m.pinned_table_uid = None;
                    m.pinned_view_uid = None;
                }
                let sanitized_json =
                    serde_json::to_string(&modules).unwrap_or_else(|_| "[]".to_owned());
                let template_uid = gen_dash_uid("htpl");
                conn.execute(
                    "INSERT INTO project_home_templates (
                        template_uid, name, description, layout_json, source_project_uid,
                        created_by_uid, created_at_ms, updated_at_ms
                    ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    params![
                        template_uid,
                        tpl_name,
                        tpl_desc,
                        sanitized_json,
                        src_puid,
                        actor,
                        now,
                        now
                    ],
                )?;
                Ok(Ok(HomeTemplateRecord {
                    template_uid,
                    name: tpl_name,
                    description: tpl_desc,
                    modules,
                    source_project_uid: Some(src_puid),
                    created_by_uid: actor,
                    created_at_ms: now,
                    updated_at_ms: now,
                }))
            })
            .await?;
        res
    }

    /// List reusable home templates, redacting `source_project_uid` (`None`) for any source project
    /// the caller is not authorized to view.
    pub async fn list_home_templates(
        &self,
        actor_uid: &str,
        actor_is_root_admin: bool,
    ) -> Result<Vec<HomeTemplateRecord>, TemplateError> {
        let actor = actor_uid.to_owned();
        self.pool
            .read(move |conn| {
                let visible_puids: HashSet<String> = if actor_is_root_admin {
                    HashSet::new()
                } else {
                    let (eff_subject, _) = resolve_effective_membership_subject(conn, &actor)?;
                    let mut pstmt = conn.prepare(
                        "SELECT p.project_uid, pm.subject_kind, pm.role, pm.explicit_deny_actions, pm.granted_actions
                         FROM project_memberships pm
                         JOIN projects p ON p.id = pm.project_id
                         WHERE pm.subject_uid = ?1 AND p.status != 'deleted'",
                    )?;
                    let mut set = HashSet::new();
                    let prows = pstmt.query_map(params![eff_subject], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, String>(3)?,
                            r.get::<_, String>(4)?,
                        ))
                    })?;
                    for row in prows {
                        let (puid, subject_kind, role, deny_csv, granted_csv) = row?;
                        if action_csv_contains(&deny_csv, "view_project") {
                            continue;
                        }
                        if subject_kind == "agent"
                            && !agent_membership_allows_project_view(&role, &deny_csv, &granted_csv)
                        {
                            continue;
                        }
                        set.insert(puid);
                    }
                    set
                };

                let mut stmt = conn.prepare(
                    "SELECT template_uid, name, description, layout_json, source_project_uid,
                            created_by_uid, created_at_ms, updated_at_ms
                     FROM project_home_templates
                     ORDER BY updated_at_ms DESC",
                )?;
                let rows = stmt.query_map([], |r| {
                    let layout_str: String = r.get(3)?;
                    let modules = serde_json::from_str(&layout_str)
                        .unwrap_or_else(|_| default_home_modules());
                    let raw_src: Option<String> = r.get(4)?;
                    let source_project_uid = if actor_is_root_admin {
                        raw_src
                    } else {
                        raw_src.filter(|puid| visible_puids.contains(puid))
                    };
                    Ok(HomeTemplateRecord {
                        template_uid: r.get(0)?,
                        name: r.get(1)?,
                        description: r.get(2)?,
                        modules,
                        source_project_uid,
                        created_by_uid: r.get(5)?,
                        created_at_ms: r.get(6)?,
                        updated_at_ms: r.get(7)?,
                    })
                })?;
                Ok(rows.collect::<Result<Vec<_>, _>>()?)
            })
            .await
            .map_err(TemplateError::Db)
    }

    /// Create a brand-new project from one of the 6 built-in templates (optionally using a saved home template).
    /// Enforces `account_kind == 'human'` AND `(team_role == 'root_admin' || can_create_project != 0)`.
    pub async fn create_from_template(
        &self,
        actor_user_id: i64,
        actor_uid: &str,
        request_id: &str,
        input: CreateFromTemplateInput,
    ) -> Result<CreateFromTemplateResult, TemplateError> {
        let Some(tpl) = Self::builtin_templates()
            .into_iter()
            .find(|t| t.template_key == input.template_key)
        else {
            return Err(TemplateError::InvalidInput(format!(
                "unknown project template: {}",
                input.template_key
            )));
        };
        let proj_name = input.name.trim().to_owned();
        if proj_name.is_empty() || proj_name.len() > 100 {
            return Err(TemplateError::InvalidInput(
                "invalid project name".to_owned(),
            ));
        }
        let is_en = input
            .locale
            .as_deref()
            .map(|l| l.trim().to_ascii_lowercase())
            .is_some_and(|l| l == "en" || l.starts_with("en-"));
        let labels = localized_starter_labels(&tpl, is_en);
        let actor = actor_uid.to_owned();
        let rid = request_id.to_owned();
        let desc = if input.description.trim().is_empty() {
            if is_en {
                tpl.description_en.clone()
            } else {
                tpl.description_zh.clone()
            }
        } else {
            input.description.trim().to_owned()
        };
        let home_tpl_uid = input.home_template_uid.clone();

        let res: Result<CreateFromTemplateResult, TemplateError> = self
            .pool
            .write(move |conn| {
                let now = now_ms();
                let tx = conn.unchecked_transaction()?;

                if let Err(err) = check_can_create_project_tx(
                    &tx,
                    actor_user_id,
                    &actor,
                    &rid,
                    "project.create_from_template",
                )? {
                    tx.commit()?;
                    return Ok(Err(err));
                }

                // 1. Create project & grant creator project_admin
                let puid = gen_dash_uid("prj");
                tx.execute(
                    "INSERT INTO projects (
                        project_uid, name, description, icon, color, visibility, status,
                        owner_user_id, group_name, timezone,
                        created_by_user_id, created_at_ms, updated_at_ms
                    ) VALUES (?1, ?2, ?3, 'folder', '#2563eb', 'private', 'active', ?4, '', 'Asia/Shanghai', ?4, ?5, ?5)",
                    params![puid, proj_name, desc, actor_user_id, now],
                )?;
                let pid = tx.last_insert_rowid();
                tx.execute(
                    "INSERT INTO project_memberships (project_id, subject_uid, subject_kind, role, allow_export, allow_delete_own, allow_shared_layout)
                     VALUES (?1, ?2, 'human', 'project_admin', 1, 1, 1)",
                    params![pid, actor],
                )?;

                // 2. Create template structured tables, fields, and default shared views
                let mut created_tables = Vec::new();
                let mut first_table_view: Option<(String, String)> = None;
                for tname in &labels.tables {
                    let tuid = gen_underscore_uid("tbl");
                    let pf_uid = gen_underscore_uid("fld");
                    tx.execute(
                        "INSERT INTO tbl_tables (
                            table_uid, project_id, name, description, primary_field_uid,
                            schema_version, auto_number_seq, created_by_uid, updated_by_uid,
                            created_at_ms, updated_at_ms
                        ) VALUES (?1, ?2, ?3, ?4, ?5, 1, 0, ?6, ?6, ?7, ?7)",
                        params![tuid, pid, tname, desc, pf_uid, actor, now],
                    )?;
                    let tid = tx.last_insert_rowid();
                    tx.execute(
                        "INSERT INTO tbl_fields (
                            field_uid, table_id, name, field_type, position, is_primary,
                            is_required, config_json, created_at_ms, updated_at_ms
                        ) VALUES (?1, ?2, ?3, 'text', 0, 1, 1, '{}', ?4, ?4)",
                        params![pf_uid, tid, labels.primary_field_name, now],
                    )?;
                    let status_fuid = gen_underscore_uid("fld");
                    let status_options: Vec<serde_json::Value> = labels
                        .status_options
                        .iter()
                        .enumerate()
                        .map(|(idx, (opt_label, color))| {
                            serde_json::json!({
                                "id": gen_underscore_uid("opt"),
                                "label": opt_label,
                                "color": color,
                                "order": idx as i64
                            })
                        })
                        .collect();
                    let status_cfg = serde_json::json!({ "options": status_options }).to_string();
                    tx.execute(
                        "INSERT INTO tbl_fields (
                            field_uid, table_id, name, field_type, position, is_primary,
                            is_required, config_json, created_at_ms, updated_at_ms
                        ) VALUES (?1, ?2, ?3, 'single_select', 1, 0, 0, ?4, ?5, ?5)",
                        params![status_fuid, tid, labels.status_field_name, status_cfg, now],
                    )?;
                    let vuid = gen_underscore_uid("vw");
                    tx.execute(
                        "INSERT INTO tbl_views (
                            view_uid, project_id, table_id, name, view_type, scope, owner_uid,
                            is_default, config_json, created_by_uid, updated_by_uid,
                            created_at_ms, updated_at_ms
                        ) VALUES (?1, ?2, ?3, ?4, 'grid', 'shared', ?5, 1, '{}', ?5, ?5, ?6, ?6)",
                        params![vuid, pid, tid, labels.default_view_name, actor, now],
                    )?;
                    if first_table_view.is_none() {
                        first_table_view = Some((tuid.clone(), vuid));
                    }
                    created_tables.push(tuid);
                }

                // 3. Create starter workbook if template includes one (e.g., finance_records)
                let mut created_workbooks = Vec::new();
                if tpl.includes_workbook {
                    let wb_uid = gen_underscore_uid("wb");
                    let sh_uid = gen_underscore_uid("sh");
                    tx.execute(
                        "INSERT INTO wb_workbooks (
                            workbook_uid, project_id, name, date_system, current_version,
                            active_sheet_uid, created_by_uid, created_at_ms, updated_by_uid, updated_at_ms
                        ) VALUES (?1, ?2, ?3, '1900', 1, ?4, ?5, ?6, ?5, ?6)",
                        params![wb_uid, pid, labels.workbook_name, sh_uid, actor, now],
                    )?;
                    let wb_id = tx.last_insert_rowid();
                    tx.execute(
                        "INSERT INTO wb_sheets (
                            sheet_uid, workbook_id, name, position, hidden, created_at_ms, updated_at_ms
                        ) VALUES (?1, ?2, 'Sheet1', 0, 0, ?3, ?3)",
                        params![sh_uid, wb_id, now],
                    )?;
                    created_workbooks.push(wb_uid);
                }

                // 4. Create task lists
                let mut created_task_lists = Vec::new();
                for (pos, lname) in labels.task_lists.iter().enumerate() {
                    let luid = gen_underscore_uid("tlist");
                    tx.execute(
                        "INSERT INTO task_lists (list_uid, project_id, name, sort_order, created_by_uid, created_at_ms, updated_at_ms)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
                        params![luid, pid, lname, pos as i64, actor, now],
                    )?;
                    created_task_lists.push(luid);
                }

                // 5. Create starter document
                let doc_uid = gen_dash_uid("doc");
                let blk_uid = gen_dash_uid("blk");
                let block_order = format!("[\"{}\"]", blk_uid);
                tx.execute(
                    "INSERT INTO doc_documents (
                        doc_uid, project_id, title, current_version, plain_text, block_order_json,
                        created_by_uid, updated_by_uid, created_at_ms, updated_at_ms
                    ) VALUES (?1, ?2, ?3, 1, ?4, ?5, ?6, ?6, ?7, ?7)",
                    params![doc_uid, pid, labels.starter_doc, desc, block_order, actor, now],
                )?;
                let doc_id = tx.last_insert_rowid();
                let starter_content_json =
                    serde_json::json!([{ "type": "text", "text": desc }]).to_string();
                let starter_hash = crate::documents::canonical_block_hash(
                    "paragraph",
                    "{}",
                    &starter_content_json,
                );
                tx.execute(
                    "INSERT INTO doc_blocks (
                        doc_id, block_uid, block_type, attrs_json, content_json, plain_text,
                        position, content_hash, created_version, updated_version
                    ) VALUES (?1, ?2, 'paragraph', '{}', ?3, ?4, 0, ?5, 1, 1)",
                    params![doc_id, blk_uid, starter_content_json, desc, starter_hash],
                )?;
                crate::documents::record_doc_version_tx(
                    &tx,
                    doc_id,
                    1,
                    0,
                    &actor,
                    "initial",
                    None,
                    true,
                    now,
                )?;

                // 6. Initialize home layout (from custom home_template_uid if specified, else default + pinned first table)
                let mut modules: Vec<HomeModuleConfig> = if let Some(ref htpl) = home_tpl_uid {
                    let raw: Option<String> = tx
                        .query_row(
                            "SELECT layout_json FROM project_home_templates WHERE template_uid = ?1",
                            params![htpl],
                            |r| r.get(0),
                        )
                        .optional()?;
                    raw.and_then(|s| serde_json::from_str(&s).ok())
                        .unwrap_or_else(default_home_modules)
                } else {
                    default_home_modules()
                };
                if let Some((ref tuid, ref vuid)) = first_table_view
                    && let Some(tmod) = modules.iter_mut().find(|m| m.kind == "tables")
                {
                    tmod.pinned_table_uid = Some(tuid.clone());
                    tmod.pinned_view_uid = Some(vuid.clone());
                }
                let layout_json =
                    serde_json::to_string(&modules).unwrap_or_else(|_| "[]".to_owned());
                tx.execute(
                    "INSERT INTO project_home_layouts (project_id, layout_json, version, updated_by, updated_at_ms)
                     VALUES (?1, ?2, 1, ?3, ?4)",
                    params![pid, layout_json, actor, now],
                )?;

                tx.commit()?;
                Ok(Ok(CreateFromTemplateResult {
                    project_uid: puid,
                    name: proj_name,
                    template_key: tpl.template_key,
                    created_tables,
                    created_docs: vec![doc_uid],
                    created_workbooks,
                    created_task_lists,
                }))
            })
            .await?;
        res
    }

    /// Inspect a project to list all copyable resource counts & default structure-only selection before copying.
    pub async fn get_copy_options(
        &self,
        source_project_uid: &str,
    ) -> Result<ProjectCopyOptionsSummary, TemplateError> {
        let puid = source_project_uid.to_owned();
        self.pool
            .read(move |conn| {
                let row: Option<(i64, String)> = conn
                    .query_row(
                        "SELECT id, name FROM projects WHERE project_uid = ?1 AND status != 'deleted'",
                        params![puid],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((pid, pname)) = row else {
                    return Err(DbError::Sqlite(rusqlite::Error::QueryReturnedNoRows));
                };
                let layout_str: Option<String> = conn
                    .query_row(
                        "SELECT layout_json FROM project_home_layouts WHERE project_id = ?1",
                        params![pid],
                        |r| r.get(0),
                    )
                    .optional()?;
                let home_modules = layout_str
                    .and_then(|s| serde_json::from_str::<Vec<HomeModuleConfig>>(&s).ok())
                    .map(|v| v.len() as i64)
                    .unwrap_or(7);
                let tables: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM tbl_tables WHERE project_id = ?1 AND deleted_at_ms IS NULL",
                    params![pid],
                    |r| r.get(0),
                )?;
                let views: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM tbl_views v JOIN tbl_tables t ON t.id = v.table_id
                     WHERE t.project_id = ?1 AND t.deleted_at_ms IS NULL AND v.deleted_at_ms IS NULL",
                    params![pid],
                    |r| r.get(0),
                )?;
                let records: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM tbl_records r JOIN tbl_tables t ON t.id = r.table_id
                     WHERE t.project_id = ?1 AND t.deleted_at_ms IS NULL AND r.deleted_at_ms IS NULL",
                    params![pid],
                    |r| r.get(0),
                )?;
                let task_lists: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM task_lists WHERE project_id = ?1",
                    params![pid],
                    |r| r.get(0),
                )?;
                let docs: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM doc_documents WHERE project_id = ?1 AND deleted_at_ms IS NULL",
                    params![pid],
                    |r| r.get(0),
                )?;
                let files: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM files WHERE project_id = ?1 AND deleted_at_ms IS NULL",
                    params![pid],
                    |r| r.get(0),
                )?;
                let members: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM project_memberships WHERE project_id = ?1",
                    params![pid],
                    |r| r.get(0),
                )?;
                let has_ai_context: bool = conn
                    .query_row(
                        "SELECT 1 FROM project_ai_configs WHERE project_id = ?1",
                        params![pid],
                        |_| Ok(true),
                    )
                    .optional()?
                    .unwrap_or(false);
                let automations: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM automation_rules WHERE project_id = ?1",
                    params![pid],
                    |r| r.get(0),
                )?;
                Ok(ProjectCopyOptionsSummary {
                    source_project_uid: puid,
                    source_project_name: pname,
                    counts: ProjectCopyResourceCounts {
                        home_modules,
                        tables,
                        views,
                        records,
                        task_lists,
                        docs,
                        files,
                        members,
                        has_ai_context,
                        automations,
                    },
                    defaults: ProjectCopySelection::default(),
                    always_excluded: always_excluded_list(),
                })
            })
            .await
            .map_err(|e| match e {
                DbError::Sqlite(rusqlite::Error::QueryReturnedNoRows) => {
                    TemplateError::NotFound("source project not found".to_owned())
                }
                other => TemplateError::Db(other),
            })
    }

    /// Selectively copy a project: default structure-only, brand-new UIDs, rebuilt internal references,
    /// cross-project relation target mapping, and strict exclusion of credentials/sessions/audit/automations.
    /// Enforces `account_kind == 'human'` AND `(team_role == 'root_admin' || can_create_project != 0)`.
    pub async fn copy_project(
        &self,
        actor_user_id: i64,
        actor_uid: &str,
        request_id: &str,
        source_project_uid: &str,
        input: CopyProjectInput,
    ) -> Result<CopyProjectResult, TemplateError> {
        let new_name = input.new_name.trim().to_owned();
        if new_name.is_empty() || new_name.len() > 100 {
            return Err(TemplateError::InvalidInput(
                "invalid new project name".to_owned(),
            ));
        }
        let actor = actor_uid.to_owned();
        let rid = request_id.to_owned();
        let src_puid = source_project_uid.to_owned();
        let mut sel = input.selection;
        if input.include_ai_context {
            sel.include_ai_context = true;
        }
        if input.include_automations {
            sel.include_automations = true;
        }

        let res: Result<CopyProjectResult, TemplateError> = self
            .pool
            .write(move |conn| {
                let now = now_ms();
                let tx = conn.unchecked_transaction()?;

                if let Err(err) = check_can_create_project_tx(
                    &tx,
                    actor_user_id,
                    &actor,
                    &rid,
                    "project.copy",
                )? {
                    tx.commit()?;
                    return Ok(Err(err));
                }

                let src_pid: Option<i64> = tx
                    .query_row(
                        "SELECT id FROM projects WHERE project_uid = ?1 AND status != 'deleted'",
                        params![src_puid],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(src_pid) = src_pid else {
                    return Ok(Err(TemplateError::NotFound(
                        "source project not found".to_owned(),
                    )));
                };

                // 1. Create destination project with brand-new UID
                let new_puid = gen_dash_uid("prj");
                tx.execute(
                    "INSERT INTO projects (
                        project_uid, name, description, icon, color, visibility, status,
                        owner_user_id, group_name, timezone,
                        created_by_user_id, created_at_ms, updated_at_ms
                    ) VALUES (?1, ?2, '', 'folder', '#2563eb', 'private', 'active', ?3, '', 'Asia/Shanghai', ?3, ?4, ?4)",
                    params![new_puid, new_name, actor_user_id, now],
                )?;
                let new_pid = tx.last_insert_rowid();
                tx.execute(
                    "INSERT INTO project_memberships (project_id, subject_uid, subject_kind, role, allow_export, allow_delete_own, allow_shared_layout)
                     VALUES (?1, ?2, 'human', 'project_admin', 1, 1, 1)",
                    params![new_pid, actor],
                )?;

                // 2. Optional members copy (strictly only when explicitly opted in; never copies agent tokens or sessions)
                let mut copied_members_count = 1usize;
                if sel.include_members {
                    let mut mstmt = tx.prepare(
                        "SELECT subject_uid, subject_kind, role, allow_export, allow_delete_own, allow_shared_layout
                         FROM project_memberships
                         WHERE project_id = ?1 AND subject_kind = 'human'",
                    )?;
                    type MemRow = (String, String, String, i64, i64, i64);
                    let members: Vec<MemRow> = mstmt
                        .query_map(params![src_pid], |r| {
                            Ok((
                                r.get(0)?,
                                r.get(1)?,
                                r.get(2)?,
                                r.get(3)?,
                                r.get(4)?,
                                r.get(5)?,
                            ))
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    for (suid, skind, role, ae, ado, asl) in members {
                        if suid == actor {
                            continue;
                        }
                        if !sel.selected_member_uids.is_empty()
                            && !sel.selected_member_uids.contains(&suid)
                        {
                            continue;
                        }
                        tx.execute(
                            "INSERT OR IGNORE INTO project_memberships (
                                project_id, subject_uid, subject_kind, role,
                                allow_export, allow_delete_own, allow_shared_layout
                            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                            params![new_pid, suid, skind, role, ae, ado, asl],
                        )?;
                        copied_members_count += 1;
                    }
                }

                // 3. Copy structured tables, fields, views, relations, formulas (and optionally non-sensitive records)
                let mut table_uid_map: HashMap<String, String> = HashMap::new();
                let mut table_id_map: HashMap<i64, i64> = HashMap::new();
                let mut field_uid_map: HashMap<String, String> = HashMap::new();
                let mut field_id_map: HashMap<i64, i64> = HashMap::new();
                let mut view_uid_map: HashMap<String, String> = HashMap::new();
                let mut copied_records_count = 0usize;
                let mut mapped_relations_count = 0usize;
                let mut rebuilt_references_count = 0usize;

                if sel.include_fields_and_views {
                    let mut tstmt = tx.prepare(
                        "SELECT id, table_uid, name, description, primary_field_uid
                         FROM tbl_tables
                         WHERE project_id = ?1 AND deleted_at_ms IS NULL
                         ORDER BY id ASC",
                    )?;
                    type TblRow = (i64, String, String, String, String);
                    let tables: Vec<TblRow> = tstmt
                        .query_map(params![src_pid], |r| {
                            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    drop(tstmt);

                    type FldRow = (
                        i64,
                        String,
                        String,
                        String,
                        String,
                        i64,
                        i64,
                        i64,
                        i64,
                        i64,
                        Option<String>,
                        String,
                    );
                    let mut fields_by_table: HashMap<i64, Vec<FldRow>> = HashMap::new();
                    let mut sensitive_fields: HashSet<String> = HashSet::new();
                    let mut relation_field_uids: HashSet<String> = HashSet::new();

                    // Pass 1: pre-generate ALL table_uid and field_uid mappings across the project
                    // so cross-table references inside config_json and formulas remap cleanly.
                    {
                        let mut fstmt = tx.prepare(
                            "SELECT id, field_uid, name, field_type, description, position, is_primary,
                                    is_required, is_unique, is_indexed, default_value_json, config_json
                             FROM tbl_fields
                             WHERE table_id = ?1 AND deleted_at_ms IS NULL
                             ORDER BY position ASC, id ASC",
                        )?;
                        for (old_tid, old_tuid, ..) in &tables {
                            table_uid_map.insert(old_tuid.clone(), gen_underscore_uid("tbl"));
                            let fields: Vec<FldRow> = fstmt
                                .query_map(params![old_tid], |r| {
                                    Ok((
                                        r.get(0)?,
                                        r.get(1)?,
                                        r.get(2)?,
                                        r.get(3)?,
                                        r.get(4)?,
                                        r.get(5)?,
                                        r.get(6)?,
                                        r.get(7)?,
                                        r.get(8)?,
                                        r.get(9)?,
                                        r.get(10)?,
                                        r.get(11)?,
                                    ))
                                })?
                                .collect::<Result<Vec<_>, _>>()?;
                            for (_old_fid, old_fuid, _fname, ftype, .., cfg) in &fields {
                                field_uid_map.insert(old_fuid.clone(), gen_underscore_uid("fld"));
                                if is_field_sensitive(cfg) {
                                    sensitive_fields.insert(old_fuid.clone());
                                }
                                if ftype == "relation" {
                                    relation_field_uids.insert(old_fuid.clone());
                                }
                            }
                            fields_by_table.insert(*old_tid, fields);
                        }
                    }

                    // Build effective table UID map for relation configs incorporating relation_target_mappings
                    let mut field_cfg_table_map = table_uid_map.clone();
                    for (src_tgt, mapped_tgt) in &sel.relation_target_mappings {
                        let resolved = table_uid_map
                            .get(mapped_tgt)
                            .cloned()
                            .unwrap_or_else(|| mapped_tgt.clone());
                        field_cfg_table_map.insert(src_tgt.clone(), resolved);
                    }

                    // Pass 2: insert tables, fields (with remapped config_json), and views (with remapped config_json)
                    for (old_tid, old_tuid, tname, tdesc, old_primary) in &tables {
                        let Some(new_tuid) = table_uid_map.get(old_tuid) else {
                            continue;
                        };
                        let new_primary = field_uid_map
                            .get(old_primary)
                            .cloned()
                            .unwrap_or_default();

                        tx.execute(
                            "INSERT INTO tbl_tables (
                                table_uid, project_id, name, description, primary_field_uid,
                                schema_version, auto_number_seq, created_by_uid, updated_by_uid,
                                created_at_ms, updated_at_ms
                            ) VALUES (?1, ?2, ?3, ?4, ?5, 1, 0, ?6, ?6, ?7, ?7)",
                            params![new_tuid, new_pid, tname, tdesc, new_primary, actor, now],
                        )?;
                        let new_tid = tx.last_insert_rowid();
                        table_id_map.insert(*old_tid, new_tid);

                        if let Some(fields) = fields_by_table.get(old_tid) {
                            for (
                                old_fid,
                                old_fuid,
                                fname,
                                ftype,
                                fdesc,
                                pos,
                                is_p,
                                is_req,
                                is_uniq,
                                is_idx,
                                def_val,
                                cfg,
                            ) in fields
                            {
                                let Some(new_fuid) = field_uid_map.get(old_fuid) else {
                                    continue;
                                };
                                let remapped_cfg = remap_json_str(
                                    cfg,
                                    &[&field_cfg_table_map, &field_uid_map],
                                );
                                tx.execute(
                                    "INSERT INTO tbl_fields (
                                        field_uid, table_id, name, field_type, description, position,
                                        is_primary, is_required, is_unique, is_indexed,
                                        default_value_json, config_json, created_at_ms, updated_at_ms
                                    ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?13)",
                                    params![
                                        new_fuid,
                                        new_tid,
                                        fname,
                                        ftype,
                                        fdesc,
                                        pos,
                                        is_p,
                                        is_req,
                                        is_uniq,
                                        is_idx,
                                        def_val,
                                        remapped_cfg,
                                        now
                                    ],
                                )?;
                                field_id_map.insert(*old_fid, tx.last_insert_rowid());
                            }
                        }

                        // Copy shared views with brand-new view_uid and remapped table/field UIDs in config_json
                        let mut vstmt = tx.prepare(
                            "SELECT view_uid, name, view_type, scope, is_default, config_json
                             FROM tbl_views
                             WHERE table_id = ?1 AND deleted_at_ms IS NULL AND scope = 'shared'",
                        )?;
                        type VwRow = (String, String, String, String, i64, String);
                        let views: Vec<VwRow> = vstmt
                            .query_map(params![old_tid], |r| {
                                Ok((
                                    r.get(0)?,
                                    r.get(1)?,
                                    r.get(2)?,
                                    r.get(3)?,
                                    r.get(4)?,
                                    r.get(5)?,
                                ))
                            })?
                            .collect::<Result<Vec<_>, _>>()?;
                        drop(vstmt);
                        for (old_vuid, vname, vtype, scope, is_def, vcfg) in views {
                            let new_vuid = gen_underscore_uid("vw");
                            view_uid_map.insert(old_vuid, new_vuid.clone());
                            let remapped_vcfg =
                                remap_json_str(&vcfg, &[&table_uid_map, &field_uid_map]);
                            tx.execute(
                                "INSERT INTO tbl_views (
                                    view_uid, project_id, table_id, name, view_type, scope, owner_uid,
                                    is_default, config_json, created_by_uid, updated_by_uid,
                                    created_at_ms, updated_at_ms
                                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?7, ?7, ?10, ?10)",
                                params![
                                    new_vuid,
                                    new_pid,
                                    new_tid,
                                    vname,
                                    vtype,
                                    scope,
                                    actor,
                                    is_def,
                                    remapped_vcfg,
                                    now
                                ],
                            )?;
                        }
                    }

                    // Rebuild table relations (intra-project auto-remapped; explicit relation_target_mappings
                    // resolved through table_uid_map first so mapped tables in new project work cleanly)
                    let mut rel_stmt = tx.prepare(
                        "SELECT rd.relation_field_id, rd.relation_field_uid, rd.source_table_id,
                                rd.target_table_id, t_tgt.table_uid, rd.cardinality,
                                rd.is_bidirectional, rd.inverse_field_id, rd.inverse_field_uid
                         FROM tbl_relation_defs rd
                         JOIN tbl_tables t_src ON t_src.id = rd.source_table_id
                         JOIN tbl_tables t_tgt ON t_tgt.id = rd.target_table_id
                         WHERE t_src.project_id = ?1 AND t_src.deleted_at_ms IS NULL",
                    )?;
                    type RelRow = (
                        i64,
                        String,
                        i64,
                        i64,
                        String,
                        String,
                        i64,
                        Option<i64>,
                        Option<String>,
                    );
                    let rels: Vec<RelRow> = rel_stmt
                        .query_map(params![src_pid], |r| {
                            Ok((
                                r.get(0)?,
                                r.get(1)?,
                                r.get(2)?,
                                r.get(3)?,
                                r.get(4)?,
                                r.get(5)?,
                                r.get(6)?,
                                r.get(7)?,
                                r.get(8)?,
                            ))
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    drop(rel_stmt);

                    for (
                        old_rel_fid,
                        old_rel_fuid,
                        old_src_tid,
                        old_tgt_tid,
                        old_tgt_tuid,
                        card,
                        is_bidir,
                        old_inv_fid,
                        old_inv_fuid,
                    ) in rels
                    {
                        let Some(&new_rel_fid) = field_id_map.get(&old_rel_fid) else {
                            continue;
                        };
                        let Some(new_rel_fuid) = field_uid_map.get(&old_rel_fuid) else {
                            continue;
                        };
                        let Some(&new_src_tid) = table_id_map.get(&old_src_tid) else {
                            continue;
                        };
                        let new_tgt_tid_opt = if let Some(mapped_tuid) =
                            sel.relation_target_mappings.get(&old_tgt_tuid)
                        {
                            let resolved_tuid = table_uid_map
                                .get(mapped_tuid)
                                .map(String::as_str)
                                .unwrap_or(mapped_tuid.as_str());
                            tx.query_row(
                                "SELECT id FROM tbl_tables WHERE table_uid = ?1 AND project_id = ?2 AND deleted_at_ms IS NULL",
                                params![resolved_tuid, new_pid],
                                |r| r.get::<_, i64>(0),
                            )
                            .optional()?
                        } else {
                            table_id_map.get(&old_tgt_tid).copied()
                        };
                        let Some(new_tgt_tid) = new_tgt_tid_opt else {
                            continue;
                        };
                        let new_inv_fid =
                            old_inv_fid.and_then(|id| field_id_map.get(&id).copied());
                        let new_inv_fuid = old_inv_fuid
                            .as_ref()
                            .and_then(|u| field_uid_map.get(u).cloned());
                        tx.execute(
                            "INSERT INTO tbl_relation_defs (
                                relation_field_id, relation_field_uid, project_id, source_table_id,
                                target_table_id, cardinality, is_bidirectional, inverse_field_id,
                                inverse_field_uid, created_at_ms, updated_at_ms
                            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)",
                            params![
                                new_rel_fid,
                                new_rel_fuid,
                                new_pid,
                                new_src_tid,
                                new_tgt_tid,
                                card,
                                is_bidir,
                                new_inv_fid,
                                new_inv_fuid,
                                now
                            ],
                        )?;
                        mapped_relations_count += 1;
                        rebuilt_references_count += 1;
                    }

                    // Copy tbl_formula_defs with remapped table/field UIDs
                    {
                        let mut fd_stmt = tx.prepare(
                            "SELECT formula_field_id, formula_field_uid, table_id,
                                    expression_canonical, expression_display, ast_json,
                                    inferred_type, currency_code, depends_on_sensitive
                             FROM tbl_formula_defs
                             WHERE project_id = ?1",
                        )?;
                        type FormulaDefRow = (
                            i64,
                            String,
                            i64,
                            String,
                            String,
                            String,
                            String,
                            Option<String>,
                            i64,
                        );
                        let fdefs: Vec<FormulaDefRow> = fd_stmt
                            .query_map(params![src_pid], |r| {
                                Ok((
                                    r.get(0)?,
                                    r.get(1)?,
                                    r.get(2)?,
                                    r.get(3)?,
                                    r.get(4)?,
                                    r.get(5)?,
                                    r.get(6)?,
                                    r.get(7)?,
                                    r.get(8)?,
                                ))
                            })?
                            .collect::<Result<Vec<_>, _>>()?;
                        drop(fd_stmt);

                        for (
                            old_ffid,
                            old_ffuid,
                            old_tid,
                            expr_canon,
                            expr_disp,
                            ast_json,
                            inferred_type,
                            currency_code,
                            dep_sens,
                        ) in fdefs
                        {
                            let (Some(&new_ffid), Some(new_ffuid), Some(&new_tid)) = (
                                field_id_map.get(&old_ffid),
                                field_uid_map.get(&old_ffuid),
                                table_id_map.get(&old_tid),
                            ) else {
                                continue;
                            };
                            let new_expr_canon = remap_str_with_maps(
                                &expr_canon,
                                &[&field_uid_map, &table_uid_map],
                            );
                            let new_expr_disp = remap_str_with_maps(
                                &expr_disp,
                                &[&field_uid_map, &table_uid_map],
                            );
                            let new_ast =
                                remap_json_str(&ast_json, &[&field_uid_map, &table_uid_map]);
                            tx.execute(
                                "INSERT INTO tbl_formula_defs (
                                    formula_field_id, formula_field_uid, project_id, table_id,
                                    expression_canonical, expression_display, ast_json,
                                    inferred_type, currency_code, depends_on_sensitive,
                                    schema_version, updated_by_uid, created_at_ms, updated_at_ms
                                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 1, ?11, ?12, ?12)",
                                params![
                                    new_ffid,
                                    new_ffuid,
                                    new_pid,
                                    new_tid,
                                    new_expr_canon,
                                    new_expr_disp,
                                    new_ast,
                                    inferred_type,
                                    currency_code,
                                    dep_sens,
                                    actor,
                                    now
                                ],
                            )?;
                            rebuilt_references_count += 1;
                        }
                    }

                    // Copy tbl_formula_deps with remapped table/field IDs & UIDs
                    {
                        let mut dep_stmt = tx.prepare(
                            "SELECT consumer_table_id, consumer_field_id, consumer_field_uid,
                                    dependency_table_id, dependency_field_id, dependency_field_uid,
                                    dep_kind, via_relation_field_id
                             FROM tbl_formula_deps
                             WHERE project_id = ?1",
                        )?;
                        type DepRow = (
                            i64,
                            i64,
                            String,
                            i64,
                            i64,
                            String,
                            String,
                            Option<i64>,
                        );
                        let deps: Vec<DepRow> = dep_stmt
                            .query_map(params![src_pid], |r| {
                                Ok((
                                    r.get(0)?,
                                    r.get(1)?,
                                    r.get(2)?,
                                    r.get(3)?,
                                    r.get(4)?,
                                    r.get(5)?,
                                    r.get(6)?,
                                    r.get(7)?,
                                ))
                            })?
                            .collect::<Result<Vec<_>, _>>()?;
                        drop(dep_stmt);

                        for (
                            old_ctid,
                            old_cfid,
                            old_cfuid,
                            old_dtid,
                            old_dfid,
                            old_dfuid,
                            dep_kind,
                            old_via_fid,
                        ) in deps
                        {
                            let (
                                Some(&new_ctid),
                                Some(&new_cfid),
                                Some(new_cfuid),
                                Some(&new_dtid),
                                Some(&new_dfid),
                                Some(new_dfuid),
                            ) = (
                                table_id_map.get(&old_ctid),
                                field_id_map.get(&old_cfid),
                                field_uid_map.get(&old_cfuid),
                                table_id_map.get(&old_dtid),
                                field_id_map.get(&old_dfid),
                                field_uid_map.get(&old_dfuid),
                            )
                            else {
                                continue;
                            };
                            let new_via_fid =
                                old_via_fid.and_then(|id| field_id_map.get(&id).copied());
                            tx.execute(
                                "INSERT OR IGNORE INTO tbl_formula_deps (
                                    project_id, consumer_table_id, consumer_field_id, consumer_field_uid,
                                    dependency_table_id, dependency_field_id, dependency_field_uid,
                                    dep_kind, via_relation_field_id, created_at_ms
                                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                                params![
                                    new_pid,
                                    new_ctid,
                                    new_cfid,
                                    new_cfuid,
                                    new_dtid,
                                    new_dfid,
                                    new_dfuid,
                                    dep_kind,
                                    new_via_fid,
                                    now
                                ],
                            )?;
                        }
                    }

                    // Optionally copy non-sensitive record values ONLY when include_records == true,
                    // remapping record_uids in relation field values and copying tbl_relation_links.
                    if sel.include_records {
                        let mut record_uid_map: HashMap<String, String> = HashMap::new();
                        let mut record_id_map: HashMap<i64, i64> = HashMap::new();
                        let mut staged_records: Vec<(i64, String, i64, i64, String)> = Vec::new();
                        {
                            let mut rstmt = tx.prepare(
                                "SELECT id, record_uid, position, values_json
                                 FROM tbl_records
                                 WHERE table_id = ?1 AND deleted_at_ms IS NULL
                                 ORDER BY position ASC, id ASC",
                            )?;
                            for (old_tid, ..) in &tables {
                                let recs: Vec<(i64, String, i64, String)> = rstmt
                                    .query_map(params![old_tid], |r| {
                                        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                                    })?
                                    .collect::<Result<Vec<_>, _>>()?;
                                for (old_rid, old_ruid, pos, vj) in recs {
                                    record_uid_map
                                        .insert(old_ruid.clone(), gen_underscore_uid("rec"));
                                    staged_records.push((old_rid, old_ruid, *old_tid, pos, vj));
                                }
                            }
                        }

                        // Preload cloned table field definitions and field_uid -> field_id maps
                        // so tbl_typed_indexes stays synchronized for every copied record.
                        let mut cloned_table_index_meta: HashMap<
                            i64,
                            (Vec<crate::tables::FieldDef>, HashMap<String, i64>),
                        > = HashMap::new();
                        for &new_tid in table_id_map.values() {
                            let tbl_fields =
                                match crate::tables::load_fields_for_table(&tx, new_tid) {
                                    Ok(fs) => fs,
                                    Err(crate::tables::TableError::Sql(err)) => {
                                        return Ok(Err(TemplateError::Sqlite(err)));
                                    }
                                    Err(crate::tables::TableError::Db(err)) => {
                                        return Ok(Err(TemplateError::Db(err)));
                                    }
                                    Err(other) => {
                                        return Ok(Err(TemplateError::InvalidInput(
                                            other.to_string(),
                                        )));
                                    }
                                };
                            let mut fid_stmt = tx.prepare(
                                "SELECT field_uid, id FROM tbl_fields WHERE table_id = ?1",
                            )?;
                            let tbl_field_ids: HashMap<String, i64> = fid_stmt
                                .query_map(params![new_tid], |r| {
                                    Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
                                })?
                                .collect::<Result<HashMap<_, _>, _>>()?;
                            cloned_table_index_meta.insert(new_tid, (tbl_fields, tbl_field_ids));
                        }

                        for (old_rid, old_ruid, old_tid, pos, vj) in staged_records {
                            let Some(&new_tid) = table_id_map.get(&old_tid) else {
                                continue;
                            };
                            let Some(new_ruid) = record_uid_map.get(&old_ruid) else {
                                continue;
                            };
                            let mut remapped = serde_json::Map::new();
                            if let Ok(serde_json::Value::Object(map)) =
                                serde_json::from_str::<serde_json::Value>(&vj)
                            {
                                for (old_k, val) in map {
                                    // Never copy sensitive field values across project clones
                                    if sensitive_fields.contains(&old_k) {
                                        continue;
                                    }
                                    let Some(new_k) = field_uid_map.get(&old_k) else {
                                        continue;
                                    };
                                    if relation_field_uids.contains(&old_k) {
                                        if let Some(mapped_val) =
                                            remap_relation_field_value(val, &record_uid_map)
                                        {
                                            remapped.insert(new_k.clone(), mapped_val);
                                        }
                                    } else {
                                        remapped.insert(new_k.clone(), val);
                                    }
                                }
                            }
                            let remapped_json = serde_json::to_string(&remapped)
                                .unwrap_or_else(|_| "{}".to_owned());
                            tx.execute(
                                "INSERT INTO tbl_records (
                                    record_uid, table_id, version, position, values_json,
                                    created_by_uid, updated_by_uid, created_at_ms, updated_at_ms
                                ) VALUES (?1, ?2, 1, ?3, ?4, ?5, ?5, ?6, ?6)",
                                params![new_ruid, new_tid, pos, remapped_json, actor, now],
                            )?;
                            let new_rid = tx.last_insert_rowid();
                            if let Some((tbl_fields, tbl_field_ids)) =
                                cloned_table_index_meta.get(&new_tid)
                                && let Err(e) = crate::table_fields::sync_record_typed_indexes_v2(
                                    &tx,
                                    new_tid,
                                    new_rid,
                                    tbl_fields,
                                    tbl_field_ids,
                                    &remapped,
                                )
                            {
                                return Ok(Err(match e {
                                    crate::tables::TableError::Sql(err) => {
                                        TemplateError::Sqlite(err)
                                    }
                                    crate::tables::TableError::Db(err) => TemplateError::Db(err),
                                    other => TemplateError::InvalidInput(other.to_string()),
                                }));
                            }
                            record_id_map.insert(old_rid, new_rid);
                            copied_records_count += 1;
                        }

                        // Copy active tbl_relation_links between copied records
                        let mut link_stmt = tx.prepare(
                            "SELECT relation_field_id, relation_field_uid, source_table_id,
                                    source_record_id, source_record_uid, target_table_id,
                                    target_record_id, target_record_uid, position
                             FROM tbl_relation_links
                             WHERE project_id = ?1 AND stale_flag = 0
                             ORDER BY position ASC, id ASC",
                        )?;
                        type LinkRow = (
                            i64,
                            String,
                            i64,
                            i64,
                            String,
                            i64,
                            i64,
                            String,
                            i64,
                        );
                        let links: Vec<LinkRow> = link_stmt
                            .query_map(params![src_pid], |r| {
                                Ok((
                                    r.get(0)?,
                                    r.get(1)?,
                                    r.get(2)?,
                                    r.get(3)?,
                                    r.get(4)?,
                                    r.get(5)?,
                                    r.get(6)?,
                                    r.get(7)?,
                                    r.get(8)?,
                                ))
                            })?
                            .collect::<Result<Vec<_>, _>>()?;
                        drop(link_stmt);

                        for (
                            old_rfid,
                            old_rfuid,
                            old_stid,
                            old_srid,
                            old_sruid,
                            old_ttid,
                            old_trid,
                            old_truid,
                            pos,
                        ) in links
                        {
                            let (
                                Some(&new_rfid),
                                Some(new_rfuid),
                                Some(&new_stid),
                                Some(&new_srid),
                                Some(new_sruid),
                                Some(&new_ttid),
                                Some(&new_trid),
                                Some(new_truid),
                            ) = (
                                field_id_map.get(&old_rfid),
                                field_uid_map.get(&old_rfuid),
                                table_id_map.get(&old_stid),
                                record_id_map.get(&old_srid),
                                record_uid_map.get(&old_sruid),
                                table_id_map.get(&old_ttid),
                                record_id_map.get(&old_trid),
                                record_uid_map.get(&old_truid),
                            )
                            else {
                                continue;
                            };
                            tx.execute(
                                "INSERT OR IGNORE INTO tbl_relation_links (
                                    project_id, relation_field_id, relation_field_uid,
                                    source_table_id, source_record_id, source_record_uid,
                                    target_table_id, target_record_id, target_record_uid,
                                    stale_flag, stale_reason, position,
                                    created_by_uid, created_at_ms, updated_at_ms
                                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, '', ?10, ?11, ?12, ?12)",
                                params![
                                    new_pid,
                                    new_rfid,
                                    new_rfuid,
                                    new_stid,
                                    new_srid,
                                    new_sruid,
                                    new_ttid,
                                    new_trid,
                                    new_truid,
                                    pos,
                                    actor,
                                    now
                                ],
                            )?;
                            rebuilt_references_count += 1;
                        }
                    }
                }

                // 4. Copy task list templates (structure only)
                if sel.include_task_templates {
                    let mut lstmt = tx.prepare(
                        "SELECT name, sort_order FROM task_lists WHERE project_id = ?1 ORDER BY sort_order ASC, id ASC",
                    )?;
                    let lists: Vec<(String, i64)> = lstmt
                        .query_map(params![src_pid], |r| Ok((r.get(0)?, r.get(1)?)))?
                        .collect::<Result<Vec<_>, _>>()?;
                    drop(lstmt);
                    for (lname, sort_order) in lists {
                        let luid = gen_underscore_uid("tlist");
                        tx.execute(
                            "INSERT INTO task_lists (list_uid, project_id, name, sort_order, created_by_uid, created_at_ms, updated_at_ms)
                             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
                            params![luid, new_pid, lname, sort_order, actor, now],
                        )?;
                    }
                }

                // 5. Optional files metadata copy pointing to existing immutable blob_id with fresh fil_/fv_ UIDs
                let mut file_uid_map: HashMap<String, String> = HashMap::new();
                let mut copied_files_count = 0usize;
                if sel.include_files {
                    let mut folder_id_map: HashMap<i64, i64> = HashMap::new();
                    {
                        let mut fl_stmt = tx.prepare(
                            "SELECT id, parent_folder_id, name
                             FROM file_folders
                             WHERE project_id = ?1 AND deleted_at_ms IS NULL
                             ORDER BY id ASC",
                        )?;
                        let folders: Vec<(i64, Option<i64>, String)> = fl_stmt
                            .query_map(params![src_pid], |r| {
                                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                            })?
                            .collect::<Result<Vec<_>, _>>()?;
                        drop(fl_stmt);
                        for (old_fid, _old_parent, fname) in &folders {
                            let new_fuid = gen_underscore_uid("fld");
                            tx.execute(
                                "INSERT INTO file_folders (
                                    folder_uid, project_id, parent_folder_id, name,
                                    created_by_uid, created_at_ms, updated_at_ms
                                ) VALUES (?1, ?2, NULL, ?3, ?4, ?5, ?5)",
                                params![new_fuid, new_pid, fname, actor, now],
                            )?;
                            folder_id_map.insert(*old_fid, tx.last_insert_rowid());
                        }
                        for (old_fid, old_parent, _fname) in &folders {
                            if let Some(old_parent_id) = old_parent
                                && let (Some(&new_fid), Some(&new_parent_id)) = (
                                    folder_id_map.get(old_fid),
                                    folder_id_map.get(old_parent_id),
                                )
                            {
                                tx.execute(
                                    "UPDATE file_folders SET parent_folder_id = ?1 WHERE id = ?2",
                                    params![new_parent_id, new_fid],
                                )?;
                            }
                        }
                    }

                    let mut fstmt = tx.prepare(
                        "SELECT id, file_uid, folder_id, name, current_version, current_version_uid
                         FROM files
                         WHERE project_id = ?1 AND deleted_at_ms IS NULL
                         ORDER BY id ASC",
                    )?;
                    type FileRow = (i64, String, Option<i64>, String, i64, String);
                    let src_files: Vec<FileRow> = fstmt
                        .query_map(params![src_pid], |r| {
                            Ok((
                                r.get(0)?,
                                r.get(1)?,
                                r.get(2)?,
                                r.get(3)?,
                                r.get(4)?,
                                r.get(5)?,
                            ))
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    drop(fstmt);

                    let mut fv_stmt = tx.prepare(
                        "SELECT version_uid, version_no, blob_id, original_name,
                                declared_mime, detected_mime, size_bytes, blake3_hex, sha256_hex,
                                storage_status, parse_status, parse_error_reason, preview_meta_json
                         FROM file_versions
                         WHERE file_id = ?1
                         ORDER BY version_no ASC, id ASC",
                    )?;
                    type FvRow = (
                        String,
                        i64,
                        i64,
                        String,
                        String,
                        String,
                        i64,
                        String,
                        String,
                        String,
                        String,
                        String,
                        String,
                    );
                    for (old_fid, old_fuid, old_folder_id, fname, cur_ver, old_cur_vuid) in
                        src_files
                    {
                        let versions: Vec<FvRow> = fv_stmt
                            .query_map(params![old_fid], |r| {
                                Ok((
                                    r.get(0)?,
                                    r.get(1)?,
                                    r.get(2)?,
                                    r.get(3)?,
                                    r.get(4)?,
                                    r.get(5)?,
                                    r.get(6)?,
                                    r.get(7)?,
                                    r.get(8)?,
                                    r.get(9)?,
                                    r.get(10)?,
                                    r.get(11)?,
                                    r.get(12)?,
                                ))
                            })?
                            .collect::<Result<Vec<_>, _>>()?;
                        if versions.is_empty() {
                            continue;
                        }
                        let mut vuid_map: HashMap<String, String> = HashMap::new();
                        for (old_vuid, ..) in &versions {
                            vuid_map.insert(old_vuid.clone(), gen_underscore_uid("fv"));
                        }
                        let new_cur_vuid = vuid_map
                            .get(&old_cur_vuid)
                            .cloned()
                            .or_else(|| versions.last().and_then(|v| vuid_map.get(&v.0).cloned()))
                            .unwrap_or_else(|| gen_underscore_uid("fv"));
                        let new_fuid = gen_underscore_uid("fil");
                        let new_folder_id =
                            old_folder_id.and_then(|id| folder_id_map.get(&id).copied());

                        tx.execute(
                            "INSERT INTO files (
                                file_uid, project_id, folder_id, name, current_version, current_version_uid,
                                created_by_uid, updated_by_uid, created_at_ms, updated_at_ms
                            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, ?8, ?8)",
                            params![
                                new_fuid,
                                new_pid,
                                new_folder_id,
                                fname,
                                cur_ver,
                                new_cur_vuid,
                                actor,
                                now
                            ],
                        )?;
                        let new_file_id = tx.last_insert_rowid();

                        for (
                            old_vuid,
                            ver_no,
                            blob_id,
                            orig_name,
                            decl_mime,
                            det_mime,
                            size_bytes,
                            b3_hex,
                            sha256_hex,
                            storage_status,
                            parse_status,
                            parse_err,
                            preview_meta,
                        ) in versions
                        {
                            let Some(new_vuid) = vuid_map.get(&old_vuid) else {
                                continue;
                            };
                            tx.execute(
                                "INSERT INTO file_versions (
                                    version_uid, file_id, version_no, blob_id, original_name,
                                    declared_mime, detected_mime, size_bytes, blake3_hex, sha256_hex,
                                    storage_status, parse_status, parse_error_reason, preview_meta_json,
                                    uploaded_by_uid, created_at_ms
                                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
                                params![
                                    new_vuid,
                                    new_file_id,
                                    ver_no,
                                    blob_id,
                                    orig_name,
                                    decl_mime,
                                    det_mime,
                                    size_bytes,
                                    b3_hex,
                                    sha256_hex,
                                    storage_status,
                                    parse_status,
                                    parse_err,
                                    preview_meta,
                                    actor,
                                    now
                                ],
                            )?;
                        }
                        file_uid_map.insert(old_fuid, new_fuid);
                        copied_files_count += 1;
                    }
                }

                // 6. Optional docs copy with new doc-/blk- UIDs, real doc_blocks preservation,
                //    and remapping of internal project/doc/table/view/file UIDs.
                let mut doc_uid_map: HashMap<String, String> = HashMap::new();
                if sel.include_docs {
                    let mut dstmt = tx.prepare(
                        "SELECT id, doc_uid, title, is_pinned, is_template, sort_order,
                                plain_text, block_order_json
                         FROM doc_documents
                         WHERE project_id = ?1 AND deleted_at_ms IS NULL
                         ORDER BY id ASC",
                    )?;
                    type DocRow = (i64, String, String, i64, i64, i64, String, String);
                    let docs: Vec<DocRow> = dstmt
                        .query_map(params![src_pid], |r| {
                            Ok((
                                r.get(0)?,
                                r.get(1)?,
                                r.get(2)?,
                                r.get(3)?,
                                r.get(4)?,
                                r.get(5)?,
                                r.get(6)?,
                                r.get(7)?,
                            ))
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    drop(dstmt);

                    // Pass 1: pre-generate doc_uid_map for cross-doc links
                    for (_old_did, old_duid, ..) in &docs {
                        doc_uid_map.insert(old_duid.clone(), gen_dash_uid("doc"));
                    }

                    let mut proj_map: HashMap<String, String> = HashMap::new();
                    proj_map.insert(src_puid.clone(), new_puid.clone());
                    let ref_maps: [&HashMap<String, String>; 5] = [
                        &proj_map,
                        &table_uid_map,
                        &view_uid_map,
                        &doc_uid_map,
                        &file_uid_map,
                    ];

                    let mut bstmt = tx.prepare(
                        "SELECT block_uid, block_type, attrs_json, content_json, plain_text,
                                position, content_hash
                         FROM doc_blocks
                         WHERE doc_id = ?1 AND deleted_at_version IS NULL
                         ORDER BY position ASC, id ASC",
                    )?;
                    type BlkRow = (String, String, String, String, String, i64, String);

                    // Pass 2: insert docs and their real active doc_blocks
                    for (
                        old_did,
                        old_duid,
                        dtitle,
                        is_pinned,
                        is_template,
                        sort_order,
                        dplain,
                        old_block_order_json,
                    ) in docs
                    {
                        let Some(new_duid) = doc_uid_map.get(&old_duid) else {
                            continue;
                        };
                        let blocks: Vec<BlkRow> = bstmt
                            .query_map(params![old_did], |r| {
                                Ok((
                                    r.get(0)?,
                                    r.get(1)?,
                                    r.get(2)?,
                                    r.get(3)?,
                                    r.get(4)?,
                                    r.get(5)?,
                                    r.get(6)?,
                                ))
                            })?
                            .collect::<Result<Vec<_>, _>>()?;

                        let mut blk_uid_map: HashMap<String, String> = HashMap::new();
                        let mut ordered_new_blks: Vec<String> = Vec::with_capacity(blocks.len());
                        for (old_buid, ..) in &blocks {
                            let new_buid = gen_dash_uid("blk");
                            blk_uid_map.insert(old_buid.clone(), new_buid.clone());
                            ordered_new_blks.push(new_buid);
                        }

                        let new_block_order: Vec<String> = if blocks.is_empty() {
                            Vec::new()
                        } else if let Ok(src_order) =
                            serde_json::from_str::<Vec<String>>(&old_block_order_json)
                        {
                            let mut mapped: Vec<String> = src_order
                                .iter()
                                .filter_map(|old_b| blk_uid_map.get(old_b).cloned())
                                .collect();
                            for nb in &ordered_new_blks {
                                if !mapped.contains(nb) {
                                    mapped.push(nb.clone());
                                }
                            }
                            mapped
                        } else {
                            ordered_new_blks
                        };

                        let new_dplain = remap_str_with_maps(&dplain, &ref_maps);
                        if new_dplain != dplain {
                            rebuilt_references_count += 1;
                        }
                        let new_border_json = serde_json::to_string(&new_block_order)
                            .unwrap_or_else(|_| "[]".to_owned());

                        tx.execute(
                            "INSERT INTO doc_documents (
                                doc_uid, project_id, title, is_pinned, is_template, sort_order,
                                current_version, plain_text, block_order_json,
                                created_by_uid, updated_by_uid, created_at_ms, updated_at_ms
                            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7, ?8, ?9, ?9, ?10, ?10)",
                            params![
                                new_duid,
                                new_pid,
                                dtitle,
                                is_pinned,
                                is_template,
                                sort_order,
                                new_dplain,
                                new_border_json,
                                actor,
                                now
                            ],
                        )?;
                        let new_did = tx.last_insert_rowid();

                        for (old_buid, btype, attrs_json, content_json, bplain, pos, chash) in
                            blocks
                        {
                            let Some(new_buid) = blk_uid_map.get(&old_buid) else {
                                continue;
                            };
                            let new_attrs = remap_json_str(&attrs_json, &ref_maps);
                            let new_content = remap_json_str(&content_json, &ref_maps);
                            let new_bplain = remap_str_with_maps(&bplain, &ref_maps);
                            if new_attrs != attrs_json || new_content != content_json {
                                rebuilt_references_count += 1;
                            }
                            let new_hash = crate::documents::canonical_block_hash(
                                &btype,
                                &new_attrs,
                                &new_content,
                            );
                            tx.execute(
                                "INSERT INTO doc_blocks (
                                    doc_id, block_uid, block_type, attrs_json, content_json, plain_text,
                                    position, content_hash, created_version, updated_version
                                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1, 1)",
                                params![
                                    new_did,
                                    new_buid,
                                    btype,
                                    new_attrs,
                                    new_content,
                                    new_bplain,
                                    pos,
                                    new_hash
                                ],
                            )?;
                            let _ = chash;
                        }
                        crate::documents::record_doc_version_tx(
                            &tx,
                            new_did,
                            1,
                            0,
                            &actor,
                            "initial",
                            None,
                            true,
                            now,
                        )?;
                    }
                }

                // 7. Copy & rebuild Home Layout references (pinned_table_uid, pinned_view_uid, quick_links)
                if sel.include_home {
                    let layout_str: Option<String> = tx
                        .query_row(
                            "SELECT layout_json FROM project_home_layouts WHERE project_id = ?1",
                            params![src_pid],
                            |r| r.get(0),
                        )
                        .optional()?;
                    let mut modules: Vec<HomeModuleConfig> = layout_str
                        .and_then(|s| serde_json::from_str(&s).ok())
                        .unwrap_or_else(default_home_modules);
                    for m in &mut modules {
                        if let Some(ref old_t) = m.pinned_table_uid {
                            if let Some(new_t) = table_uid_map.get(old_t) {
                                m.pinned_table_uid = Some(new_t.clone());
                                rebuilt_references_count += 1;
                            } else {
                                m.pinned_table_uid = None;
                            }
                        }
                        if let Some(ref old_v) = m.pinned_view_uid {
                            if let Some(new_v) = view_uid_map.get(old_v) {
                                m.pinned_view_uid = Some(new_v.clone());
                                rebuilt_references_count += 1;
                            } else {
                                m.pinned_view_uid = None;
                            }
                        }
                        for link in &mut m.quick_links {
                            let mut rebuilt = link.url.clone();
                            if rebuilt.contains(&src_puid) {
                                rebuilt = rebuilt.replace(&src_puid, &new_puid);
                            }
                            for (ot, nt) in &table_uid_map {
                                if rebuilt.contains(ot.as_str()) {
                                    rebuilt = rebuilt.replace(ot, nt);
                                }
                            }
                            for (ov, nv) in &view_uid_map {
                                if rebuilt.contains(ov.as_str()) {
                                    rebuilt = rebuilt.replace(ov, nv);
                                }
                            }
                            for (od, nd) in &doc_uid_map {
                                if rebuilt.contains(od.as_str()) {
                                    rebuilt = rebuilt.replace(od, nd);
                                }
                            }
                            for (of, nf) in &file_uid_map {
                                if rebuilt.contains(of.as_str()) {
                                    rebuilt = rebuilt.replace(of, nf);
                                }
                            }
                            if rebuilt != link.url {
                                link.url = rebuilt;
                                rebuilt_references_count += 1;
                            }
                        }
                    }
                    let rebuilt_json =
                        serde_json::to_string(&modules).unwrap_or_else(|_| "[]".to_owned());
                    tx.execute(
                        "INSERT INTO project_home_layouts (project_id, layout_json, version, updated_by, updated_at_ms)
                         VALUES (?1, ?2, 1, ?3, ?4)",
                        params![new_pid, rebuilt_json, actor, now],
                    )?;
                }

                // 8. Optional AI project context copy (NON-SECRET fields only; NEVER copies provider
                //    secrets, default_model_uid bindings, or private AI sessions/messages!).
                let mut copied_ai_context = false;
                if sel.include_ai_context {
                    type AiCfgRow = (
                        String,
                        String,
                        String,
                        String,
                        String,
                        String,
                        String,
                        String,
                        String,
                    );
                    let src_cfg: Option<AiCfgRow> = tx
                        .query_row(
                            "SELECT background, role_prompt, glossary_json, reference_doc_uids_json,
                                    prompt_templates_json, project_rules, allowed_content_policy_json,
                                    allowed_actions_policy_json, outbound_data_policy_json
                             FROM project_ai_configs
                             WHERE project_id = ?1",
                            params![src_pid],
                            |r| {
                                Ok((
                                    r.get(0)?,
                                    r.get(1)?,
                                    r.get(2)?,
                                    r.get(3)?,
                                    r.get(4)?,
                                    r.get(5)?,
                                    r.get(6)?,
                                    r.get(7)?,
                                    r.get(8)?,
                                ))
                            },
                        )
                        .optional()?;
                    if let Some((
                        background,
                        role_prompt,
                        glossary_json,
                        ref_doc_uids_json,
                        prompt_templates_json,
                        project_rules,
                        allowed_content_policy_json,
                        allowed_actions_policy_json,
                        outbound_data_policy_json,
                    )) = src_cfg
                    {
                        let remapped_ref_docs = if sel.include_docs && !doc_uid_map.is_empty() {
                            let old_docs: Vec<String> =
                                serde_json::from_str(&ref_doc_uids_json).unwrap_or_default();
                            let mapped: Vec<String> = old_docs
                                .into_iter()
                                .filter_map(|d| doc_uid_map.get(&d).cloned())
                                .collect();
                            serde_json::to_string(&mapped).unwrap_or_else(|_| "[]".to_owned())
                        } else {
                            "[]".to_owned()
                        };
                        tx.execute(
                            "INSERT INTO project_ai_configs (
                                project_id, project_uid, background, role_prompt, glossary_json,
                                default_model_uid, reference_doc_uids_json, prompt_templates_json,
                                project_rules, allowed_content_policy_json, allowed_actions_policy_json,
                                outbound_data_policy_json, updated_by_uid, updated_at_ms, version
                             ) VALUES (?1, ?2, ?3, ?4, ?5, NULL, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, 1)",
                            params![
                                new_pid,
                                new_puid,
                                background,
                                role_prompt,
                                glossary_json,
                                remapped_ref_docs,
                                prompt_templates_json,
                                project_rules,
                                allowed_content_policy_json,
                                allowed_actions_policy_json,
                                outbound_data_policy_json,
                                actor,
                                now
                            ],
                        )?;
                        copied_ai_context = true;
                    }
                }

                // 9. Optional automation rules structure copy: ALWAYS created disabled (enabled = 0),
                //    fresh rule_uid, remapped table/field/doc/view UIDs, zero preauth/webhook/run history!
                let mut automation_uid_map: HashMap<String, String> = HashMap::new();
                let mut copied_automations_count = 0usize;
                if sel.include_automations {
                    type AutoRow = (
                        String,
                        String,
                        String,
                        Option<String>,
                        String,
                        String,
                        String,
                        String,
                        String,
                        String,
                        String,
                        i64,
                        i64,
                    );
                    let mut astmt = tx.prepare(
                        "SELECT rule_uid, name, description, template_key, trigger_type,
                                schedule_spec_json, timezone, filter_json, action_type,
                                action_config_json, approval_threshold, max_runs_per_day,
                                max_trigger_depth
                         FROM automation_rules
                         WHERE project_id = ?1
                         ORDER BY created_at_ms ASC",
                    )?;
                    let rules: Vec<AutoRow> = astmt
                        .query_map(params![src_pid], |r| {
                            Ok((
                                r.get(0)?,
                                r.get(1)?,
                                r.get(2)?,
                                r.get(3)?,
                                r.get(4)?,
                                r.get(5)?,
                                r.get(6)?,
                                r.get(7)?,
                                r.get(8)?,
                                r.get(9)?,
                                r.get(10)?,
                                r.get(11)?,
                                r.get(12)?,
                            ))
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    drop(astmt);

                    let mut proj_map: HashMap<String, String> = HashMap::new();
                    proj_map.insert(src_puid.clone(), new_puid.clone());
                    let ref_maps: [&HashMap<String, String>; 6] = [
                        &proj_map,
                        &table_uid_map,
                        &field_uid_map,
                        &view_uid_map,
                        &doc_uid_map,
                        &file_uid_map,
                    ];

                    for (
                        old_ruid,
                        rname,
                        rdesc,
                        tpl_key,
                        ttype,
                        sched_json,
                        tz,
                        filter_json,
                        atype,
                        acfg_json,
                        appr_th,
                        max_runs,
                        max_depth,
                    ) in rules
                    {
                        let new_ruid = gen_underscore_uid("aut");
                        let new_filter = remap_json_str(&filter_json, &ref_maps);
                        let new_acfg = remap_json_str(&acfg_json, &ref_maps);
                        if new_filter != filter_json || new_acfg != acfg_json {
                            rebuilt_references_count += 1;
                        }
                        tx.execute(
                            "INSERT INTO automation_rules (
                                rule_uid, project_id, project_uid, name, description, template_key,
                                enabled, paused_by_archive, trigger_type, schedule_spec_json,
                                timezone, filter_json, action_type, action_config_json,
                                executor_kind, executor_uid, approval_threshold, preauth_uid,
                                max_runs_per_day, max_trigger_depth, notify_on_failure_uid,
                                next_run_at_ms, last_run_at_ms, created_by_uid,
                                created_at_ms, updated_at_ms
                             ) VALUES (
                                ?1, ?2, ?3, ?4, ?5, ?6,
                                0, 0, ?7, ?8,
                                ?9, ?10, ?11, ?12,
                                'human', ?13, ?14, NULL,
                                ?15, ?16, ?13,
                                NULL, NULL, ?13,
                                ?17, ?17
                             )",
                            params![
                                new_ruid,
                                new_pid,
                                new_puid,
                                rname,
                                rdesc,
                                tpl_key,
                                ttype,
                                sched_json,
                                tz,
                                new_filter,
                                atype,
                                new_acfg,
                                actor,
                                appr_th,
                                max_runs,
                                max_depth,
                                now
                            ],
                        )?;

                        // Register field dependencies in destination project if fields were copied
                        if sel.include_fields_and_views {
                            let f_val: Value =
                                serde_json::from_str(&new_filter).unwrap_or_else(|_| json!({}));
                            let a_val: Value =
                                serde_json::from_str(&new_acfg).unwrap_or_else(|_| json!({}));
                            let dep_tuid = a_val
                                .get("table_uid")
                                .and_then(Value::as_str)
                                .or_else(|| f_val.get("table_uid").and_then(Value::as_str))
                                .map(str::trim)
                                .filter(|s| !s.is_empty());
                            if let Some(dtuid) = dep_tuid {
                                let dest_tid: Option<i64> = tx
                                    .query_row(
                                        "SELECT id FROM tbl_tables
                                         WHERE project_id = ?1 AND table_uid = ?2 AND deleted_at_ms IS NULL",
                                        params![new_pid, dtuid],
                                        |r| r.get(0),
                                    )
                                    .optional()?;
                                if let Some(tid) = dest_tid {
                                    let mut ref_fields: HashSet<String> = HashSet::new();
                                    for arr in [
                                        a_val.get("input_field_uids").and_then(Value::as_array),
                                        f_val.get("watched_field_uids").and_then(Value::as_array),
                                        a_val.get("referenced_field_uids").and_then(Value::as_array),
                                    ]
                                    .into_iter()
                                    .flatten()
                                    {
                                        for item in arr {
                                            if let Some(s) =
                                                item.as_str().map(str::trim).filter(|s| !s.is_empty())
                                            {
                                                ref_fields.insert(s.to_owned());
                                            }
                                        }
                                    }
                                    for s in [
                                        a_val.get("target_field_uid").and_then(Value::as_str),
                                        a_val.get("field_uid").and_then(Value::as_str),
                                    ]
                                    .into_iter()
                                    .flatten()
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty())
                                    {
                                        ref_fields.insert(s.to_owned());
                                    }
                                    for fuid in ref_fields {
                                        let _ = register_field_dependency(
                                            &tx,
                                            tid,
                                            &fuid,
                                            "automation",
                                            &new_ruid,
                                            &rname,
                                            &json!({
                                                "kind": "automation_rule",
                                                "dep_type": "automation_rule",
                                                "rule_uid": new_ruid,
                                                "table_uid": dtuid,
                                                "action_type": atype,
                                            }),
                                            now,
                                        );
                                    }
                                }
                            }
                        }

                        automation_uid_map.insert(old_ruid, new_ruid);
                        copied_automations_count += 1;
                    }
                }

                tx.commit()?;
                Ok(Ok(CopyProjectResult {
                    project_uid: new_puid,
                    name: new_name,
                    source_project_uid: src_puid,
                    table_uid_map,
                    view_uid_map,
                    doc_uid_map,
                    file_uid_map,
                    automation_uid_map,
                    copied_records_count,
                    copied_files_count,
                    copied_members_count,
                    copied_ai_context,
                    copied_automations_count,
                    rebuilt_references_count,
                    mapped_relations_count,
                    always_excluded: always_excluded_list(),
                }))
            })
            .await?;
        res
    }
}

fn check_can_create_project_tx(
    tx: &rusqlite::Transaction<'_>,
    actor_user_id: i64,
    actor_uid: &str,
    request_id: &str,
    action: &str,
) -> Result<Result<(), TemplateError>, DbError> {
    let perm: Option<(String, i64, String)> = tx
        .query_row(
            "SELECT tm.role, tm.can_create_project, u.account_kind
             FROM users u
             JOIN team_memberships tm ON tm.user_id = u.id
             WHERE u.id = ?1 AND u.status = 'active'",
            [actor_user_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((team_role, can_create, kind)) = perm else {
        record_denied_audit(
            tx,
            request_id,
            actor_uid,
            action,
            "inactive or missing user",
        )?;
        return Ok(Err(TemplateError::Forbidden(
            "lacks permission to create project".to_owned(),
        )));
    };
    if kind != "human" || (team_role != "root_admin" && can_create == 0) {
        record_denied_audit(
            tx,
            request_id,
            actor_uid,
            action,
            "lacks team create_project permission",
        )?;
        return Ok(Err(TemplateError::Forbidden(
            "lacks team create_project permission".to_owned(),
        )));
    }
    Ok(Ok(()))
}

fn action_csv_contains(csv: &str, target: &str) -> bool {
    csv.split(',').any(|tok| tok.trim() == target)
}

fn always_excluded_list() -> Vec<String> {
    vec![
        "credentials".to_owned(),
        "provider_secrets".to_owned(),
        "webhooks".to_owned(),
        "private_sessions".to_owned(),
        "audit_history".to_owned(),
        "enabled_automations".to_owned(),
    ]
}

fn is_field_sensitive(config_json: &str) -> bool {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(config_json) else {
        return false;
    };
    if v.get("sensitive_policy")
        .and_then(|sp| sp.get("enabled"))
        .and_then(|b| b.as_bool())
        .unwrap_or(false)
    {
        return true;
    }
    if v.get("sensitivity")
        .and_then(|s| s.get("sensitive"))
        .and_then(|b| b.as_bool())
        .unwrap_or(false)
    {
        return true;
    }
    v.get("sensitive")
        .and_then(|b| b.as_bool())
        .unwrap_or(false)
}

fn remap_str_with_maps(input: &str, maps: &[&HashMap<String, String>]) -> String {
    let mut out = input.to_owned();
    for map in maps {
        for (old, new) in *map {
            if !old.is_empty() && out.contains(old.as_str()) {
                out = out.replace(old.as_str(), new.as_str());
            }
        }
    }
    out
}

fn remap_json_value(val: &mut serde_json::Value, maps: &[&HashMap<String, String>]) {
    match val {
        serde_json::Value::String(s) => {
            let replaced = remap_str_with_maps(s, maps);
            if replaced != *s {
                *s = replaced;
            }
        }
        serde_json::Value::Array(arr) => {
            for item in arr {
                remap_json_value(item, maps);
            }
        }
        serde_json::Value::Object(obj) => {
            let entries: Vec<(String, serde_json::Value)> =
                std::mem::take(obj).into_iter().collect();
            for (k, mut v) in entries {
                let new_k = remap_str_with_maps(&k, maps);
                remap_json_value(&mut v, maps);
                obj.insert(new_k, v);
            }
        }
        _ => {}
    }
}

fn remap_json_str(raw: &str, maps: &[&HashMap<String, String>]) -> String {
    if let Ok(mut parsed) = serde_json::from_str::<serde_json::Value>(raw) {
        remap_json_value(&mut parsed, maps);
        serde_json::to_string(&parsed).unwrap_or_else(|_| raw.to_owned())
    } else {
        remap_str_with_maps(raw, maps)
    }
}

fn remap_relation_field_value(
    val: serde_json::Value,
    record_uid_map: &HashMap<String, String>,
) -> Option<serde_json::Value> {
    match val {
        serde_json::Value::Array(arr) => {
            let mapped: Vec<serde_json::Value> = arr
                .into_iter()
                .filter_map(|item| match item {
                    serde_json::Value::String(s) => record_uid_map
                        .get(&s)
                        .map(|new_uid| serde_json::Value::String(new_uid.clone())),
                    mut other => {
                        remap_json_value(&mut other, &[record_uid_map]);
                        Some(other)
                    }
                })
                .collect();
            if mapped.is_empty() {
                None
            } else {
                Some(serde_json::Value::Array(mapped))
            }
        }
        serde_json::Value::String(s) => record_uid_map
            .get(&s)
            .map(|new_uid| serde_json::Value::String(new_uid.clone())),
        serde_json::Value::Null => None,
        mut other => {
            remap_json_value(&mut other, &[record_uid_map]);
            Some(other)
        }
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn gen_dash_uid(prefix: &str) -> String {
    let mut buf = [0u8; 8];
    let _ = crate::fill_random(&mut buf);
    let hex: String = buf.iter().map(|b| format!("{b:02x}")).collect();
    format!("{prefix}-{hex}")
}

fn gen_underscore_uid(prefix: &str) -> String {
    let mut buf = [0u8; 8];
    let _ = crate::fill_random(&mut buf);
    let hex: String = buf.iter().map(|b| format!("{b:02x}")).collect();
    format!("{prefix}_{hex}")
}

#[allow(dead_code)]
fn _keep_quick_link_import(_: HomeQuickLink) {}

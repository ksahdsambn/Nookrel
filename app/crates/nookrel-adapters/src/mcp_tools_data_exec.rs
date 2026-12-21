//! T138 Remote MCP Data, Workbooks, Files & Execution/Recovery Tools (45 tools aligning 1:1
//! with T132 + T133 + T134 REST operations via shared `ExternalOpsService`):
//! - Tables (15): `nookrel.tables.{list,create,schema.get,fields.create,fields.update,
//!   relations.create,formulas.validate,formulas.set,views.list,views.create,
//!   records.query,records.aggregate,records.batch,autofill.run,export}`
//! - Workbooks (14): `nookrel.workbooks.{list,create,sheets.list,sheets.create,
//!   ranges.read,ranges.write,ranges.append,ranges.format,ranges.formula,
//!   recalc,verify,versions.list,versions.save,export}`
//! - Files (7): `nookrel.files.{list,versions,upload.create,upload.chunk,upload.complete,
//!   download,parse_status}`
//! - Execution & Recovery (9): `nookrel.plans.{create,submit}`, `nookrel.approvals.get`,
//!   `nookrel.runs.{get,cancel,retry,request_restore}`, `nookrel.resources.versions`,
//!   `nookrel.result_refs.get`

use crate::external_ops::{
    CreateFieldInput, ExtAggregateRecordsInput, ExtAppendRowsInput, ExtBatchMutateRecordsInput,
    ExtBatchRecordOp, ExtCellWriteItem, ExtCreateChangePlanInput, ExtCreateRelationInput,
    ExtCreateSheetInput, ExtCreateTableFieldInput, ExtCreateTableInput, ExtCreateTableViewInput,
    ExtCreateUploadSessionInput, ExtCreateWorkbookInput, ExtExportWorkbookInput,
    ExtFormatRangeInput, ExtFormulaCellInput, ExtFormulaValidateInput, ExtGetRunQuery,
    ExtPlanItemInput, ExtQueryRecordsInput, ExtReadRangeInput, ExtRecalcWorkbookInput,
    ExtRestoreRequestInput, ExtRetryRunInput, ExtRunAutofillInput, ExtSaveVersionInput,
    ExtSetFieldFormulaInput, ExtSetFormulasInput, ExtTableFilter, ExtTableSort,
    ExtUpdateTableFieldInput, ExtVerifyWorkbookInput, ExtWorkbookReadbackCheck, ExtWriteRangeInput,
    ExternalCaller, ExternalOpsError, ExternalOpsService,
};
use crate::mcp_server::{LiveAgentCapabilities, McpCallToolOutput, McpToolSpec};
use nookrel_contracts::Locale;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;

pub(crate) const DATA_EXEC_MCP_TOOLS: &[McpToolSpec] = &[
    // =========================================================================
    // Structured Tables (15)
    // =========================================================================
    McpToolSpec {
        name: "nookrel.tables.list",
        title_zh: "列出项目数据表",
        title_en: "List Project Tables",
        desc_zh: "按游标分页列出已授权项目内的结构化数据表与当前 schema_version。",
        desc_en: "Cursor-paginated list of structured tables and schema versions in an authorized project.",
        required_categories: &["table_schema", "table_records"],
        read_only: true,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.tables.create",
        title_zh: "创建结构化数据表",
        title_en: "Create Structured Table",
        desc_zh: "在已授权项目内创建结构化数据表（需要 table_schema 权限及审批或预授权）。",
        desc_en: "Create a structured table in an authorized project (requires table_schema grant and approval or pre-authorization).",
        required_categories: &["table_schema"],
        read_only: false,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.tables.schema.get",
        title_zh: "读取数据表结构",
        title_en: "Get Table Schema",
        desc_zh: "读取数据表字段定义、关联关系及受 Agent 策略脱敏的敏感列清单。",
        desc_en: "Read table field definitions, relations, and sensitive column UIDs redacted for Agent access.",
        required_categories: &["table_schema", "table_records"],
        read_only: true,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.tables.fields.create",
        title_zh: "新增数据表字段",
        title_en: "Create Table Field",
        desc_zh: "向指定数据表新增字段定义并校验 expected_schema_version 与审批门禁。",
        desc_en: "Add a field to a table with expected_schema_version optimistic locking and approval gating.",
        required_categories: &["table_schema"],
        read_only: false,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.tables.fields.update",
        title_zh: "更新数据表字段",
        title_en: "Update Table Field",
        desc_zh: "更新指定数据表字段元数据与约束（受 expected_schema_version 与审批门禁约束）。",
        desc_en: "Update table field metadata and constraints under expected_schema_version and approval governance.",
        required_categories: &["table_schema"],
        read_only: false,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.tables.relations.create",
        title_zh: "创建表间关联关系",
        title_en: "Create Table Relation",
        desc_zh: "在两张已授权数据表之间创建单向或双向关联字段（需 table_schema 与审批门禁）。",
        desc_en: "Create a unidirectional or bidirectional relation between authorized tables (requires table_schema and approval).",
        required_categories: &["table_schema"],
        read_only: false,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.tables.formulas.validate",
        title_zh: "校验数据表公式",
        title_en: "Validate Table Formula",
        desc_zh: "只读校验公式语法、类型推断、敏感列依赖与循环引用检测。",
        desc_en: "Read-only validation of table formula syntax, type inference, sensitive dependencies, and circular reference detection.",
        required_categories: &["table_schema", "table_records"],
        read_only: true,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.tables.formulas.set",
        title_zh: "设置字段公式",
        title_en: "Set Field Formula",
        desc_zh: "保存校验通过的数据表字段公式并重算受影响记录（循环引用将被拒绝）。",
        desc_en: "Persist a validated table field formula and recalculate affected records (circular formulas are rejected).",
        required_categories: &["table_schema"],
        read_only: false,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.tables.views.list",
        title_zh: "列出数据表视图",
        title_en: "List Table Views",
        desc_zh: "只读返回指定数据表下的所有视图定义。",
        desc_en: "Read-only list of view definitions on a specified table.",
        required_categories: &["table_schema", "table_records"],
        read_only: true,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.tables.views.create",
        title_zh: "创建数据表视图",
        title_en: "Create Table View",
        desc_zh: "为指定数据表创建表格/看板/日历/画廊/表单视图（需 table_schema 与审批门禁）。",
        desc_en: "Create a grid/kanban/calendar/gallery/form view on a table (requires table_schema and approval).",
        required_categories: &["table_schema"],
        read_only: false,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.tables.records.query",
        title_zh: "查询数据表记录",
        title_en: "Query Table Records",
        desc_zh: "按稳定 field_uid 筛选、排序与分页查询记录，强制应用 Agent 通道敏感列脱敏。",
        desc_en: "Filter, sort, and cursor-paginate table records by stable field_uid with strict Agent-channel sensitive column redaction.",
        required_categories: &["table_records"],
        read_only: true,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.tables.records.aggregate",
        title_zh: "聚合统计数据表记录",
        title_en: "Aggregate Table Records",
        desc_zh: "对非敏感列执行 count/sum/avg/min/max 聚合与分组统计（敏感列自动脱敏拒绝泄露）。",
        desc_en: "Compute count/sum/avg/min/max and grouped aggregations across non-sensitive columns with strict sensitive-column protection.",
        required_categories: &["table_records"],
        read_only: true,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.tables.records.batch",
        title_zh: "批量写入数据表记录",
        title_en: "Batch Mutate Table Records",
        desc_zh: "仅基于稳定 field_uid/record_uid 执行批量新增/更新/删除，强制字段校验、唯一性与乐观锁。",
        desc_en: "Batch create/update/delete table records strictly by stable field_uid/record_uid with validation, uniqueness, and version checks.",
        required_categories: &["table_records"],
        read_only: false,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.tables.autofill.run",
        title_zh: "执行数据表 AI 自动填充",
        title_en: "Run Table AI Autofill",
        desc_zh: "严格在人类审批后对指定字段执行受控 AI 自动填充并记录字段来源。",
        desc_en: "Execute governed AI autofill on a target field strictly after human approval, tracking field provenance.",
        required_categories: &["table_records"],
        read_only: false,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.tables.export",
        title_zh: "导出数据表",
        title_en: "Export Table Data",
        desc_zh: "导出 CSV 或 JSON（自动剔除 Agent 受限敏感列并防 CSV 公式注入）。",
        desc_en: "Export table as CSV or JSON (automatically strips agent-restricted sensitive columns and neutralizes CSV formula injection).",
        required_categories: &["table_records"],
        read_only: true,
        destructive: false,
    },
    // =========================================================================
    // Headless Workbooks (14)
    // =========================================================================
    McpToolSpec {
        name: "nookrel.workbooks.list",
        title_zh: "列出项目工作簿",
        title_en: "List Project Workbooks",
        desc_zh: "无头按游标分页列出已授权项目内的工作簿列表。",
        desc_en: "Headless cursor-paginated list of workbooks in an authorized project.",
        required_categories: &["workbooks"],
        read_only: true,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.workbooks.create",
        title_zh: "创建无头工作簿",
        title_en: "Create Headless Workbook",
        desc_zh: "无需浏览器会话即可创建新工作簿（受审批或预授权门禁约束）。",
        desc_en: "Create a new workbook headlessly with zero browser session (governed by approval or pre-authorization).",
        required_categories: &["workbooks"],
        read_only: false,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.workbooks.sheets.list",
        title_zh: "列出工作表标签",
        title_en: "List Workbook Sheets",
        desc_zh: "只读返回工作簿内所有工作表摘要及当前版本号。",
        desc_en: "Read-only list of sheets and current version in a workbook.",
        required_categories: &["workbooks"],
        read_only: true,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.workbooks.sheets.create",
        title_zh: "新增工作表",
        title_en: "Create Workbook Sheet",
        desc_zh: "无头为工作簿新增工作表标签（短暂持有 Agent 编辑租约并在完成后立即释放）。",
        desc_en: "Headlessly add a new sheet tab to a workbook using a short-lived Agent edit lease.",
        required_categories: &["workbooks"],
        read_only: false,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.workbooks.ranges.read",
        title_zh: "读取工作簿选区",
        title_en: "Read Workbook Range",
        desc_zh: "只读按 A1 选区读取单元格值、公式、数字格式与样式。",
        desc_en: "Read cell values, formulas, number formats, and styles from an A1 range.",
        required_categories: &["workbooks"],
        read_only: true,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.workbooks.ranges.write",
        title_zh: "写入工作簿选区",
        title_en: "Write Workbook Range",
        desc_zh: "无头写入选区二维矩阵或单元格列表（强制 expected_version 乐观锁与编辑租约）。",
        desc_en: "Headlessly write a 2D value matrix or cell patches with expected_version locking and Agent edit lease.",
        required_categories: &["workbooks"],
        read_only: false,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.workbooks.ranges.append",
        title_zh: "追加工作簿行",
        title_en: "Append Workbook Rows",
        desc_zh: "在工作表末尾无头追加多行数据并返回追加范围与新版本号。",
        desc_en: "Headlessly append rows to the end of a sheet and return the appended range and new version.",
        required_categories: &["workbooks"],
        read_only: false,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.workbooks.ranges.format",
        title_zh: "设置工作簿选区格式",
        title_en: "Format Workbook Range",
        desc_zh: "无头应用单元格数字格式（number_format）与样式（style）。",
        desc_en: "Headlessly apply number formats and cell styles to an A1 range.",
        required_categories: &["workbooks"],
        read_only: false,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.workbooks.ranges.formula",
        title_zh: "写入工作簿公式",
        title_en: "Set Workbook Formulas",
        desc_zh: "无头批量写入并实时求值工作簿单元格公式，同时返回循环依赖诊断。",
        desc_en: "Headlessly write and evaluate workbook cell formulas while reporting any dependency cycles.",
        required_categories: &["workbooks"],
        read_only: false,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.workbooks.recalc",
        title_zh: "无头重算工作簿",
        title_en: "Recalculate Workbook",
        desc_zh: "通过 WorkbookJobService 触发确定性无头重算并发布重算版本。",
        desc_en: "Run deterministic headless workbook recalculation via WorkbookJobService and publish the recalculated version.",
        required_categories: &["workbooks"],
        read_only: false,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.workbooks.verify",
        title_zh: "回读校验工作簿",
        title_en: "Verify Workbook Readback",
        desc_zh: "只读执行单元格显示值/数值/公式/格式断言及全表公式错误扫描。",
        desc_en: "Read-only readback verification of cell displays, numbers, formulas, formats, and formula error scanning.",
        required_categories: &["workbooks"],
        read_only: true,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.workbooks.versions.list",
        title_zh: "列出工作簿版本",
        title_en: "List Workbook Versions",
        desc_zh: "只读返回工作簿历史版本快照清单。",
        desc_en: "Read-only list of workbook version snapshots.",
        required_categories: &["workbooks"],
        read_only: true,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.workbooks.versions.save",
        title_zh: "保存工作簿命名版本",
        title_en: "Save Workbook Version",
        desc_zh: "无头保存当前工作簿状态为命名版本快照。",
        desc_en: "Headlessly save the current workbook state as a labeled version snapshot.",
        required_categories: &["workbooks"],
        read_only: false,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.workbooks.export",
        title_zh: "导出工作簿 XLSX/PDF",
        title_en: "Export Workbook XLSX/PDF",
        desc_zh: "无头导出可编辑 XLSX（经 calamine 校验保留公式与格式）或双语 A4 PDF（base64 返回）。",
        desc_en: "Headlessly export editable XLSX (calamine-verified with formulas and formatting) or bilingual A4 PDF encoded as base64.",
        required_categories: &["workbooks"],
        read_only: true,
        destructive: false,
    },
    // =========================================================================
    // Files & Parse Progress (7)
    // =========================================================================
    McpToolSpec {
        name: "nookrel.files.list",
        title_zh: "列出项目文件",
        title_en: "List Project Files",
        desc_zh: "按游标分页列出已授权项目文件及解析状态摘要。",
        desc_en: "Cursor-paginated list of files and parse status summaries in an authorized project.",
        required_categories: &["files", "files_read", "files_download", "files_upload"],
        read_only: true,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.files.versions",
        title_zh: "列出文件版本历史",
        title_en: "List File Versions",
        desc_zh: "只读返回指定文件的全部不可变历史版本与哈希摘要。",
        desc_en: "Read-only list of all immutable versions and cryptographic hashes for a file.",
        required_categories: &["files", "files_read", "files_download", "files_upload"],
        read_only: true,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.files.upload.create",
        title_zh: "创建分片上传会话",
        title_en: "Create File Upload Session",
        desc_zh: "为新文件或现有文件的新版本创建分片上传会话（受审批或预授权门禁约束）。",
        desc_en: "Create a chunked upload session for a new file or new immutable version (governed by approval or pre-authorization).",
        required_categories: &["files_upload", "files"],
        read_only: false,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.files.upload.chunk",
        title_zh: "上传文件分片",
        title_en: "Upload File Chunk",
        desc_zh: "向已创建的上传会话提交 base64 编码分片并实时校验令牌吊销状态。",
        desc_en: "Upload a base64-encoded chunk to an open upload session with live token revocation verification.",
        required_categories: &["files_upload", "files"],
        read_only: false,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.files.upload.complete",
        title_zh: "完成分片上传",
        title_en: "Complete File Upload",
        desc_zh: "原子化合并分片并发布文件 v1 或下一不可变版本（v2+）。",
        desc_en: "Atomically assemble uploaded chunks and publish file v1 or next immutable version (v2+).",
        required_categories: &["files_upload", "files"],
        read_only: false,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.files.download",
        title_zh: "下载授权文件",
        title_en: "Download Authorized File",
        desc_zh: "每次调用均实时校验令牌/委托吊销与下载授权后返回 base64 文件内容与哈希。",
        desc_en: "Download base64-encoded file bytes and hashes after live token/delegation revocation and download authorization checks.",
        required_categories: &["files_download", "files"],
        read_only: true,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.files.parse_status",
        title_zh: "查询文件解析进度",
        title_en: "Get File Parse Status",
        desc_zh: "只读查询指定文件或版本的存储状态、解析进度与预览元数据。",
        desc_en: "Read-only query of file storage status, parse progress, and preview metadata.",
        required_categories: &["files", "files_read", "files_download", "files_upload"],
        read_only: true,
        destructive: false,
    },
    // =========================================================================
    // Execution, Approvals, Runs & Recovery (9)
    // =========================================================================
    McpToolSpec {
        name: "nookrel.plans.create",
        title_zh: "创建变更计划草案",
        title_en: "Create Draft Change Plan",
        desc_zh: "创建待审变更计划草案（严格零业务表写入）。",
        desc_en: "Create a draft change plan with strictly zero business table mutations.",
        required_categories: &["__any_project__"],
        read_only: false,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.plans.submit",
        title_zh: "提交变更计划审批",
        title_en: "Submit Change Plan for Approval",
        desc_zh: "将草案计划提交为待人类审批单（Agent 永不可自批）。",
        desc_en: "Submit a draft change plan for human approval (external Agents can never self-approve).",
        required_categories: &["__any_project__"],
        read_only: false,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.approvals.get",
        title_zh: "只读查询审批状态",
        title_en: "Get Approval Status",
        desc_zh: "严格只读查询审批单状态、绑定计划哈希与过期状态。",
        desc_en: "Strictly read-only query of an approval's status, bound plan hash, and expiration.",
        required_categories: &["__any_project__"],
        read_only: true,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.runs.get",
        title_zh: "查询执行批次与步骤",
        title_en: "Get Execution Run Status",
        desc_zh: "按游标分页查询执行批次步骤，并可按需签发受控过期的大结果引用（ext_result_refs）。",
        desc_en: "Query execution run status with cursor-paginated steps and optional controlled expiring result reference.",
        required_categories: &["__any_project__"],
        read_only: true,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.runs.cancel",
        title_zh: "幂等取消执行批次",
        title_en: "Cancel Execution Run",
        desc_zh: "幂等取消执行中批次的未完成步骤（重复取消返回 already_canceled=true）。",
        desc_en: "Idempotently cancel pending steps of an execution run (repeat calls return already_canceled=true).",
        required_categories: &["__any_project__"],
        read_only: false,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.runs.retry",
        title_zh: "幂等重试失败步骤",
        title_en: "Retry Failed Run Steps",
        desc_zh: "仅重试失败步骤（已成功步骤绝不重复执行或重复发布，支持 idempotency_key 幂等重放）。",
        desc_en: "Idempotently retry failed run steps only; already-succeeded steps are never re-executed or duplicate-published.",
        required_categories: &["__any_project__"],
        read_only: false,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.runs.request_restore",
        title_zh: "提交回滚恢复申请",
        title_en: "Request Run Restore (Approval-Gated)",
        desc_zh: "创建待人类审批的恢复变更计划（direct_mutation_performed 恒为 false，绝不绕过审批直接修改业务数据）。",
        desc_en: "Create an approval-gated restore change plan (direct_mutation_performed is always false; never mutates business tables directly).",
        required_categories: &["__any_project__"],
        read_only: false,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.resources.versions",
        title_zh: "查询资源统一版本历史",
        title_en: "List Resource Versions",
        desc_zh: "统一只读查看任务、文档、数据表、工作簿或文件的历史版本清单。",
        desc_en: "Unified read-only version history lookup across tasks, documents, tables, workbooks, and files.",
        required_categories: &["__any_project__"],
        read_only: true,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.result_refs.get",
        title_zh: "读取受控大结果引用",
        title_en: "Get Controlled Result Reference",
        desc_zh: "按 ref_uid 读取未过期的受控大结果引用（过期返回 410 RESULT_REF_EXPIRED）。",
        desc_en: "Retrieve a non-expired controlled large-result reference by ref_uid (expired references return 410 RESULT_REF_EXPIRED).",
        required_categories: &["__any_project__"],
        read_only: true,
        destructive: false,
    },
];

pub(crate) fn data_exec_tool_input_schema(name: &str) -> Option<Value> {
    let schema = match name {
        // --- Tables (15) ---
        "nookrel.tables.list" => json!({
            "type": "object",
            "required": ["project_uid"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "cursor": { "type": "string" },
                "limit": { "type": "integer", "minimum": 1, "maximum": 100 }
            },
            "additionalProperties": false
        }),
        "nookrel.tables.create" => json!({
            "type": "object",
            "required": ["project_uid", "name"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "name": { "type": "string", "minLength": 1, "maxLength": 120 },
                "description": { "type": "string" },
                "initial_fields": { "type": "array", "items": { "type": "object" } },
                "fields": { "type": "array", "items": { "type": "object" } },
                "approval_uid": { "type": "string" },
                "preauth_uid": { "type": "string" }
            },
            "additionalProperties": false
        }),
        "nookrel.tables.schema.get" | "nookrel.tables.views.list" => json!({
            "type": "object",
            "required": ["project_uid", "table_uid"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "table_uid": { "type": "string", "minLength": 1 }
            },
            "additionalProperties": false
        }),
        "nookrel.tables.fields.create" => json!({
            "type": "object",
            "required": ["project_uid", "table_uid", "name"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "table_uid": { "type": "string", "minLength": 1 },
                "name": { "type": "string", "minLength": 1 },
                "field_type": { "type": "string" },
                "description": { "type": "string" },
                "is_primary": { "type": "boolean" },
                "is_required": { "type": "boolean" },
                "is_unique": { "type": "boolean" },
                "is_indexed": { "type": "boolean" },
                "default_value": {},
                "config": {},
                "expected_schema_version": { "type": "integer", "minimum": 1 },
                "approval_uid": { "type": "string" },
                "preauth_uid": { "type": "string" }
            },
            "additionalProperties": false
        }),
        "nookrel.tables.fields.update" => json!({
            "type": "object",
            "required": ["project_uid", "table_uid", "field_uid"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "table_uid": { "type": "string", "minLength": 1 },
                "field_uid": { "type": "string", "minLength": 1 },
                "name": { "type": "string" },
                "description": { "type": "string" },
                "is_indexed": { "type": "boolean" },
                "is_required": { "type": "boolean" },
                "is_unique": { "type": "boolean" },
                "default_value": {},
                "config": {},
                "expected_schema_version": { "type": "integer", "minimum": 1 },
                "approval_uid": { "type": "string" },
                "preauth_uid": { "type": "string" }
            },
            "additionalProperties": false
        }),
        "nookrel.tables.relations.create" => json!({
            "type": "object",
            "required": ["project_uid", "table_uid", "name", "target_table_uid", "cardinality"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "table_uid": { "type": "string", "minLength": 1 },
                "name": { "type": "string", "minLength": 1 },
                "target_table_uid": { "type": "string", "minLength": 1 },
                "cardinality": { "type": "string" },
                "is_bidirectional": { "type": "boolean" },
                "inverse_field_name": { "type": "string" },
                "reverse_field_name": { "type": "string" },
                "description": { "type": "string" },
                "approval_uid": { "type": "string" },
                "preauth_uid": { "type": "string" }
            },
            "additionalProperties": false
        }),
        "nookrel.tables.formulas.validate" => json!({
            "type": "object",
            "required": ["project_uid", "table_uid", "expression"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "table_uid": { "type": "string", "minLength": 1 },
                "expression": { "type": "string", "minLength": 1 },
                "field_uid": { "type": "string" }
            },
            "additionalProperties": false
        }),
        "nookrel.tables.formulas.set" => json!({
            "type": "object",
            "required": ["project_uid", "table_uid", "field_uid", "expression"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "table_uid": { "type": "string", "minLength": 1 },
                "field_uid": { "type": "string", "minLength": 1 },
                "expression": { "type": "string", "minLength": 1 },
                "expected_schema_version": { "type": "integer", "minimum": 1 },
                "approval_uid": { "type": "string" },
                "preauth_uid": { "type": "string" }
            },
            "additionalProperties": false
        }),
        "nookrel.tables.views.create" => json!({
            "type": "object",
            "required": ["project_uid", "table_uid", "name"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "table_uid": { "type": "string", "minLength": 1 },
                "name": { "type": "string", "minLength": 1 },
                "view_type": { "type": "string" },
                "scope": { "type": "string" },
                "config": {},
                "is_default": { "type": "boolean" },
                "approval_uid": { "type": "string" },
                "preauth_uid": { "type": "string" }
            },
            "additionalProperties": false
        }),
        "nookrel.tables.records.query" => json!({
            "type": "object",
            "required": ["project_uid", "table_uid"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "table_uid": { "type": "string", "minLength": 1 },
                "filters": { "type": "array", "items": { "type": "object" } },
                "filter_logic": { "type": "string", "enum": ["and", "or"] },
                "sorts": { "type": "array", "items": { "type": "object" } },
                "field_uids": { "type": "array", "items": { "type": "string" } },
                "cursor": { "type": "string" },
                "limit": { "type": "integer", "minimum": 1, "maximum": 100 }
            },
            "additionalProperties": false
        }),
        "nookrel.tables.records.aggregate" => json!({
            "type": "object",
            "required": ["project_uid", "table_uid"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "table_uid": { "type": "string", "minLength": 1 },
                "op": { "type": "string" },
                "field_uid": { "type": "string" },
                "agg_field_uids": { "type": "array", "items": { "type": "string" } },
                "group_by_field_uid": { "type": "string" },
                "filters": { "type": "array", "items": { "type": "object" } },
                "filter_logic": { "type": "string", "enum": ["and", "or"] }
            },
            "additionalProperties": false
        }),
        "nookrel.tables.records.batch" => json!({
            "type": "object",
            "required": ["project_uid", "table_uid", "ops"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "table_uid": { "type": "string", "minLength": 1 },
                "ops": { "type": "array", "minItems": 1, "items": { "type": "object" } },
                "approval_uid": { "type": "string" },
                "preauth_uid": { "type": "string" }
            },
            "additionalProperties": false
        }),
        "nookrel.tables.autofill.run" => json!({
            "type": "object",
            "required": ["project_uid", "table_uid", "field_uid"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "table_uid": { "type": "string", "minLength": 1 },
                "field_uid": { "type": "string", "minLength": 1 },
                "record_uids": { "type": "array", "items": { "type": "string" } },
                "mode": { "type": "string", "enum": ["manual", "regenerate"] },
                "approval_uid": { "type": "string" }
            },
            "additionalProperties": false
        }),
        "nookrel.tables.export" => json!({
            "type": "object",
            "required": ["project_uid", "table_uid"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "table_uid": { "type": "string", "minLength": 1 },
                "format": { "type": "string", "enum": ["csv", "json"] }
            },
            "additionalProperties": false
        }),
        // --- Workbooks (14) ---
        "nookrel.workbooks.list" => json!({
            "type": "object",
            "required": ["project_uid"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "cursor": { "type": "string" },
                "limit": { "type": "integer", "minimum": 1, "maximum": 100 }
            },
            "additionalProperties": false
        }),
        "nookrel.workbooks.create" => json!({
            "type": "object",
            "required": ["project_uid", "name"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "name": { "type": "string", "minLength": 1, "maxLength": 120 },
                "date_system": { "type": "string", "enum": ["1900", "1904"] },
                "approval_uid": { "type": "string" },
                "preauth_uid": { "type": "string" }
            },
            "additionalProperties": false
        }),
        "nookrel.workbooks.sheets.list" | "nookrel.workbooks.versions.list" => json!({
            "type": "object",
            "required": ["project_uid", "workbook_uid"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "workbook_uid": { "type": "string", "minLength": 1 }
            },
            "additionalProperties": false
        }),
        "nookrel.workbooks.sheets.create" => json!({
            "type": "object",
            "required": ["project_uid", "workbook_uid"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "workbook_uid": { "type": "string", "minLength": 1 },
                "name": { "type": "string" },
                "tab_color": { "type": "string" },
                "approval_uid": { "type": "string" },
                "preauth_uid": { "type": "string" }
            },
            "additionalProperties": false
        }),
        "nookrel.workbooks.ranges.read" => json!({
            "type": "object",
            "required": ["project_uid", "workbook_uid", "range"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "workbook_uid": { "type": "string", "minLength": 1 },
                "sheet_uid": { "type": "string" },
                "sheet_name": { "type": "string" },
                "range": { "type": "string", "minLength": 1 }
            },
            "additionalProperties": false
        }),
        "nookrel.workbooks.ranges.write" => json!({
            "type": "object",
            "required": ["project_uid", "workbook_uid"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "workbook_uid": { "type": "string", "minLength": 1 },
                "sheet_uid": { "type": "string" },
                "sheet_name": { "type": "string" },
                "range": { "type": "string" },
                "values": { "type": "array", "items": { "type": "array" } },
                "cells": { "type": "array", "items": { "type": "object" } },
                "expected_version": { "type": "integer", "minimum": 1 },
                "label": { "type": "string" },
                "approval_uid": { "type": "string" },
                "preauth_uid": { "type": "string" }
            },
            "additionalProperties": false
        }),
        "nookrel.workbooks.ranges.append" => json!({
            "type": "object",
            "required": ["project_uid", "workbook_uid", "rows"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "workbook_uid": { "type": "string", "minLength": 1 },
                "sheet_uid": { "type": "string" },
                "sheet_name": { "type": "string" },
                "start_col": { "type": "integer", "minimum": 0 },
                "rows": { "type": "array", "minItems": 1, "items": { "type": "array" } },
                "expected_version": { "type": "integer", "minimum": 1 },
                "label": { "type": "string" },
                "approval_uid": { "type": "string" },
                "preauth_uid": { "type": "string" }
            },
            "additionalProperties": false
        }),
        "nookrel.workbooks.ranges.format" => json!({
            "type": "object",
            "required": ["project_uid", "workbook_uid", "range"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "workbook_uid": { "type": "string", "minLength": 1 },
                "sheet_uid": { "type": "string" },
                "sheet_name": { "type": "string" },
                "range": { "type": "string", "minLength": 1 },
                "number_format": { "type": "string" },
                "style": { "type": "object" },
                "expected_version": { "type": "integer", "minimum": 1 },
                "label": { "type": "string" },
                "approval_uid": { "type": "string" },
                "preauth_uid": { "type": "string" }
            },
            "additionalProperties": false
        }),
        "nookrel.workbooks.ranges.formula" => json!({
            "type": "object",
            "required": ["project_uid", "workbook_uid", "formulas"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "workbook_uid": { "type": "string", "minLength": 1 },
                "sheet_uid": { "type": "string" },
                "sheet_name": { "type": "string" },
                "formulas": { "type": "array", "minItems": 1, "items": { "type": "object" } },
                "expected_version": { "type": "integer", "minimum": 1 },
                "label": { "type": "string" },
                "approval_uid": { "type": "string" },
                "preauth_uid": { "type": "string" }
            },
            "additionalProperties": false
        }),
        "nookrel.workbooks.recalc" => json!({
            "type": "object",
            "required": ["project_uid", "workbook_uid"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "workbook_uid": { "type": "string", "minLength": 1 },
                "expected_version": { "type": "integer", "minimum": 1 },
                "idempotency_key": { "type": "string" },
                "approval_uid": { "type": "string" },
                "preauth_uid": { "type": "string" }
            },
            "additionalProperties": false
        }),
        "nookrel.workbooks.verify" => json!({
            "type": "object",
            "required": ["project_uid", "workbook_uid"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "workbook_uid": { "type": "string", "minLength": 1 },
                "checks": { "type": "array", "items": { "type": "object" } },
                "fail_on_formula_errors": { "type": "boolean" }
            },
            "additionalProperties": false
        }),
        "nookrel.workbooks.versions.save" => json!({
            "type": "object",
            "required": ["project_uid", "workbook_uid"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "workbook_uid": { "type": "string", "minLength": 1 },
                "label": { "type": "string" },
                "expected_version": { "type": "integer", "minimum": 1 },
                "approval_uid": { "type": "string" },
                "preauth_uid": { "type": "string" }
            },
            "additionalProperties": false
        }),
        "nookrel.workbooks.export" => json!({
            "type": "object",
            "required": ["project_uid", "workbook_uid"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "workbook_uid": { "type": "string", "minLength": 1 },
                "format": { "type": "string", "enum": ["xlsx", "pdf"] },
                "sheet_uid": { "type": "string" },
                "print_area": { "type": "string" },
                "locale": { "type": "string" }
            },
            "additionalProperties": false
        }),
        // --- Files (7) ---
        "nookrel.files.list" => json!({
            "type": "object",
            "required": ["project_uid"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "folder_uid": { "type": "string" },
                "cursor": { "type": "string" },
                "limit": { "type": "integer", "minimum": 1, "maximum": 100 }
            },
            "additionalProperties": false
        }),
        "nookrel.files.versions" => json!({
            "type": "object",
            "required": ["project_uid", "file_uid"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "file_uid": { "type": "string", "minLength": 1 }
            },
            "additionalProperties": false
        }),
        "nookrel.files.upload.create" => json!({
            "type": "object",
            "required": ["project_uid", "file_name", "total_size_bytes"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "folder_uid": { "type": "string" },
                "target_file_uid": { "type": "string" },
                "file_name": { "type": "string", "minLength": 1 },
                "declared_mime": { "type": "string" },
                "total_size_bytes": { "type": "integer", "minimum": 1 },
                "chunk_size_bytes": { "type": "integer", "minimum": 1 },
                "expected_blake3": { "type": "string" },
                "idempotency_key": { "type": "string" },
                "approval_uid": { "type": "string" },
                "preauth_uid": { "type": "string" }
            },
            "additionalProperties": false
        }),
        "nookrel.files.upload.chunk" => json!({
            "type": "object",
            "required": ["project_uid", "session_uid", "chunk_index", "content_base64"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "session_uid": { "type": "string", "minLength": 1 },
                "chunk_index": { "type": "integer", "minimum": 0 },
                "content_base64": { "type": "string" }
            },
            "additionalProperties": false
        }),
        "nookrel.files.upload.complete" => json!({
            "type": "object",
            "required": ["project_uid", "session_uid"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "session_uid": { "type": "string", "minLength": 1 }
            },
            "additionalProperties": false
        }),
        "nookrel.files.download" | "nookrel.files.parse_status" => json!({
            "type": "object",
            "required": ["project_uid", "file_uid"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "file_uid": { "type": "string", "minLength": 1 },
                "version_uid": { "type": "string" }
            },
            "additionalProperties": false
        }),
        // --- Execution & Recovery (9) ---
        "nookrel.plans.create" => json!({
            "type": "object",
            "required": ["project_uid", "title", "items"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "title": { "type": "string", "minLength": 1, "maxLength": 200 },
                "scope": { "type": "object" },
                "expires_in_secs": { "type": "integer", "minimum": 1 },
                "items": { "type": "array", "minItems": 1, "items": { "type": "object" } }
            },
            "additionalProperties": false
        }),
        "nookrel.plans.submit" => json!({
            "type": "object",
            "required": ["project_uid", "plan_uid"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "plan_uid": { "type": "string", "minLength": 1 }
            },
            "additionalProperties": false
        }),
        "nookrel.approvals.get" => json!({
            "type": "object",
            "required": ["project_uid", "approval_uid"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "approval_uid": { "type": "string", "minLength": 1 }
            },
            "additionalProperties": false
        }),
        "nookrel.runs.get" => json!({
            "type": "object",
            "required": ["project_uid", "run_uid"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "run_uid": { "type": "string", "minLength": 1 },
                "step_cursor": { "type": "string" },
                "step_limit": { "type": "integer", "minimum": 1, "maximum": 100 },
                "create_result_ref": { "type": "boolean" },
                "result_ref_ttl_secs": { "type": "integer", "minimum": 1, "maximum": 3600 }
            },
            "additionalProperties": false
        }),
        "nookrel.runs.cancel" => json!({
            "type": "object",
            "required": ["project_uid", "run_uid"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "run_uid": { "type": "string", "minLength": 1 }
            },
            "additionalProperties": false
        }),
        "nookrel.runs.retry" => json!({
            "type": "object",
            "required": ["project_uid", "run_uid"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "run_uid": { "type": "string", "minLength": 1 },
                "idempotency_key": { "type": "string" },
                "step_uids": { "type": "array", "items": { "type": "string" } }
            },
            "additionalProperties": false
        }),
        "nookrel.runs.request_restore" => json!({
            "type": "object",
            "required": ["project_uid", "run_uid"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "run_uid": { "type": "string", "minLength": 1 },
                "reason": { "type": "string" },
                "step_uids": { "type": "array", "items": { "type": "string" } }
            },
            "additionalProperties": false
        }),
        "nookrel.resources.versions" => json!({
            "type": "object",
            "required": ["project_uid", "kind", "resource_uid"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "kind": { "type": "string", "minLength": 1 },
                "resource_uid": { "type": "string", "minLength": 1 }
            },
            "additionalProperties": false
        }),
        "nookrel.result_refs.get" => json!({
            "type": "object",
            "required": ["ref_uid"],
            "properties": {
                "ref_uid": { "type": "string", "minLength": 1 }
            },
            "additionalProperties": false
        }),
        _ => return None,
    };
    Some(schema)
}

// ============================================================================
// Zero-Dependency Base64 Codec (Standard RFC 4648)
// ============================================================================

const B64_TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub(crate) fn encode_base64_std(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64_TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(B64_TABLE[((n >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(B64_TABLE[((n >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(B64_TABLE[(n & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

pub(crate) fn decode_base64_std(raw: &str) -> Result<Vec<u8>, ExternalOpsError> {
    let clean: Vec<u8> = raw.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if clean.is_empty() {
        return Ok(Vec::new());
    }
    if !clean.len().is_multiple_of(4) {
        return Err(ExternalOpsError::Validation(
            "invalid content_base64 length".to_owned(),
        ));
    }
    let mut out = Vec::with_capacity((clean.len() / 4) * 3);
    for chunk in clean.as_chunks::<4>().0 {
        let mut vals = [0u32; 4];
        let mut pad = 0usize;
        for (idx, &ch) in chunk.iter().enumerate() {
            if ch == b'=' {
                if idx < 2 || (idx == 2 && chunk[3] != b'=') {
                    return Err(ExternalOpsError::Validation(
                        "invalid content_base64 padding".to_owned(),
                    ));
                }
                pad += 1;
                vals[idx] = 0;
            } else {
                vals[idx] = match ch {
                    b'A'..=b'Z' => (ch - b'A') as u32,
                    b'a'..=b'z' => (ch - b'a' + 26) as u32,
                    b'0'..=b'9' => (ch - b'0' + 52) as u32,
                    b'+' => 62,
                    b'/' => 63,
                    _ => {
                        return Err(ExternalOpsError::Validation(
                            "invalid content_base64 character".to_owned(),
                        ));
                    }
                };
            }
        }
        let n = (vals[0] << 18) | (vals[1] << 12) | (vals[2] << 6) | vals[3];
        out.push(((n >> 16) & 0xff) as u8);
        if pad < 2 {
            out.push(((n >> 8) & 0xff) as u8);
        }
        if pad == 0 {
            out.push((n & 0xff) as u8);
        }
    }
    Ok(out)
}

// ============================================================================
// Strongly-Typed Input Parsers (`deny_unknown_fields`)
// ============================================================================

fn default_text_type() -> String {
    "text".to_owned()
}
fn default_grid_view() -> String {
    "grid".to_owned()
}
fn default_shared_scope() -> String {
    "shared".to_owned()
}
fn default_and_logic() -> String {
    "and".to_owned()
}
fn default_count_op() -> String {
    "count".to_owned()
}
fn default_manual_mode() -> String {
    "manual".to_owned()
}
fn default_csv_fmt() -> String {
    "csv".to_owned()
}
fn default_xlsx_fmt() -> String {
    "xlsx".to_owned()
}
fn default_true() -> bool {
    true
}
fn default_json_obj() -> Value {
    json!({})
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TablesListArgs {
    project_uid: String,
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TablesCreateArgs {
    project_uid: String,
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default, alias = "fields")]
    initial_fields: Option<Vec<CreateFieldInput>>,
    #[serde(default)]
    approval_uid: Option<String>,
    #[serde(default)]
    preauth_uid: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TableRefArgs {
    project_uid: String,
    table_uid: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TableFieldCreateArgs {
    project_uid: String,
    table_uid: String,
    name: String,
    #[serde(default = "default_text_type")]
    field_type: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    is_primary: bool,
    #[serde(default)]
    is_required: bool,
    #[serde(default)]
    is_unique: bool,
    #[serde(default)]
    is_indexed: bool,
    #[serde(default)]
    default_value: Option<Value>,
    #[serde(default)]
    config: Option<Value>,
    #[serde(default)]
    expected_schema_version: Option<i64>,
    #[serde(default)]
    approval_uid: Option<String>,
    #[serde(default)]
    preauth_uid: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TableFieldUpdateArgs {
    project_uid: String,
    table_uid: String,
    field_uid: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    is_indexed: Option<bool>,
    #[serde(default)]
    is_required: Option<bool>,
    #[serde(default)]
    is_unique: Option<bool>,
    #[serde(default)]
    default_value: Option<Value>,
    #[serde(default)]
    config: Option<Value>,
    #[serde(default)]
    expected_schema_version: Option<i64>,
    #[serde(default)]
    approval_uid: Option<String>,
    #[serde(default)]
    preauth_uid: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TableRelationCreateArgs {
    project_uid: String,
    table_uid: String,
    name: String,
    target_table_uid: String,
    cardinality: String,
    #[serde(default)]
    is_bidirectional: bool,
    #[serde(default, alias = "reverse_field_name")]
    inverse_field_name: Option<String>,
    #[serde(default)]
    description: String,
    #[serde(default)]
    approval_uid: Option<String>,
    #[serde(default)]
    preauth_uid: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TableFormulaValidateArgs {
    project_uid: String,
    table_uid: String,
    expression: String,
    #[serde(default)]
    field_uid: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TableFormulaSetArgs {
    project_uid: String,
    table_uid: String,
    field_uid: String,
    expression: String,
    #[serde(default)]
    expected_schema_version: Option<i64>,
    #[serde(default)]
    approval_uid: Option<String>,
    #[serde(default)]
    preauth_uid: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TableViewCreateArgs {
    project_uid: String,
    table_uid: String,
    name: String,
    #[serde(default = "default_grid_view")]
    view_type: String,
    #[serde(default = "default_shared_scope")]
    scope: String,
    #[serde(default)]
    config: Option<Value>,
    #[serde(default)]
    is_default: bool,
    #[serde(default)]
    approval_uid: Option<String>,
    #[serde(default)]
    preauth_uid: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TableRecordsQueryArgs {
    project_uid: String,
    table_uid: String,
    #[serde(default)]
    filters: Vec<ExtTableFilter>,
    #[serde(default = "default_and_logic")]
    filter_logic: String,
    #[serde(default)]
    sorts: Vec<ExtTableSort>,
    #[serde(default)]
    field_uids: Option<Vec<String>>,
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TableRecordsAggregateArgs {
    project_uid: String,
    table_uid: String,
    #[serde(default = "default_count_op")]
    op: String,
    #[serde(default)]
    field_uid: Option<String>,
    #[serde(default)]
    agg_field_uids: Vec<String>,
    #[serde(default)]
    group_by_field_uid: Option<String>,
    #[serde(default)]
    filters: Vec<ExtTableFilter>,
    #[serde(default = "default_and_logic")]
    filter_logic: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TableRecordsBatchArgs {
    project_uid: String,
    table_uid: String,
    ops: Vec<ExtBatchRecordOp>,
    #[serde(default)]
    approval_uid: Option<String>,
    #[serde(default)]
    preauth_uid: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TableAutofillRunArgs {
    project_uid: String,
    table_uid: String,
    field_uid: String,
    #[serde(default)]
    record_uids: Vec<String>,
    #[serde(default = "default_manual_mode")]
    mode: String,
    #[serde(default)]
    approval_uid: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TableExportArgs {
    project_uid: String,
    table_uid: String,
    #[serde(default = "default_csv_fmt")]
    format: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkbooksListArgs {
    project_uid: String,
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkbooksCreateArgs {
    project_uid: String,
    name: String,
    #[serde(default)]
    date_system: Option<String>,
    #[serde(default)]
    approval_uid: Option<String>,
    #[serde(default)]
    preauth_uid: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkbookRefArgs {
    project_uid: String,
    workbook_uid: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkbookSheetCreateArgs {
    project_uid: String,
    workbook_uid: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    tab_color: Option<String>,
    #[serde(default)]
    approval_uid: Option<String>,
    #[serde(default)]
    preauth_uid: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkbookRangeReadArgs {
    project_uid: String,
    workbook_uid: String,
    #[serde(default)]
    sheet_uid: Option<String>,
    #[serde(default)]
    sheet_name: Option<String>,
    range: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkbookRangeWriteArgs {
    project_uid: String,
    workbook_uid: String,
    #[serde(default)]
    sheet_uid: Option<String>,
    #[serde(default)]
    sheet_name: Option<String>,
    #[serde(default)]
    range: Option<String>,
    #[serde(default)]
    values: Option<Vec<Vec<Value>>>,
    #[serde(default)]
    cells: Option<Vec<ExtCellWriteItem>>,
    #[serde(default)]
    expected_version: Option<i64>,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    approval_uid: Option<String>,
    #[serde(default)]
    preauth_uid: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkbookRangeAppendArgs {
    project_uid: String,
    workbook_uid: String,
    #[serde(default)]
    sheet_uid: Option<String>,
    #[serde(default)]
    sheet_name: Option<String>,
    #[serde(default)]
    start_col: Option<u32>,
    rows: Vec<Vec<Value>>,
    #[serde(default)]
    expected_version: Option<i64>,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    approval_uid: Option<String>,
    #[serde(default)]
    preauth_uid: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkbookRangeFormatArgs {
    project_uid: String,
    workbook_uid: String,
    #[serde(default)]
    sheet_uid: Option<String>,
    #[serde(default)]
    sheet_name: Option<String>,
    range: String,
    #[serde(default)]
    number_format: Option<String>,
    #[serde(default)]
    style: Option<Value>,
    #[serde(default)]
    expected_version: Option<i64>,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    approval_uid: Option<String>,
    #[serde(default)]
    preauth_uid: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkbookRangeFormulaArgs {
    project_uid: String,
    workbook_uid: String,
    #[serde(default)]
    sheet_uid: Option<String>,
    #[serde(default)]
    sheet_name: Option<String>,
    formulas: Vec<ExtFormulaCellInput>,
    #[serde(default)]
    expected_version: Option<i64>,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    approval_uid: Option<String>,
    #[serde(default)]
    preauth_uid: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkbookRecalcArgs {
    project_uid: String,
    workbook_uid: String,
    #[serde(default)]
    expected_version: Option<i64>,
    #[serde(default)]
    idempotency_key: Option<String>,
    #[serde(default)]
    approval_uid: Option<String>,
    #[serde(default)]
    preauth_uid: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkbookVerifyArgs {
    project_uid: String,
    workbook_uid: String,
    #[serde(default)]
    checks: Vec<ExtWorkbookReadbackCheck>,
    #[serde(default = "default_true")]
    fail_on_formula_errors: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkbookVersionSaveArgs {
    project_uid: String,
    workbook_uid: String,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    expected_version: Option<i64>,
    #[serde(default)]
    approval_uid: Option<String>,
    #[serde(default)]
    preauth_uid: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkbookExportArgs {
    project_uid: String,
    workbook_uid: String,
    #[serde(default = "default_xlsx_fmt")]
    format: String,
    #[serde(default)]
    sheet_uid: Option<String>,
    #[serde(default)]
    print_area: Option<String>,
    #[serde(default)]
    locale: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FilesListArgs {
    project_uid: String,
    #[serde(default)]
    folder_uid: Option<String>,
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileVersionsArgs {
    project_uid: String,
    file_uid: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileUploadCreateArgs {
    project_uid: String,
    #[serde(default)]
    folder_uid: Option<String>,
    #[serde(default)]
    target_file_uid: Option<String>,
    file_name: String,
    #[serde(default)]
    declared_mime: String,
    total_size_bytes: i64,
    #[serde(default)]
    chunk_size_bytes: Option<i64>,
    #[serde(default)]
    expected_blake3: Option<String>,
    #[serde(default)]
    idempotency_key: Option<String>,
    #[serde(default)]
    approval_uid: Option<String>,
    #[serde(default)]
    preauth_uid: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileUploadChunkArgs {
    project_uid: String,
    session_uid: String,
    chunk_index: i64,
    content_base64: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileUploadCompleteArgs {
    project_uid: String,
    session_uid: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileVersionRefArgs {
    project_uid: String,
    file_uid: String,
    #[serde(default)]
    version_uid: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PlanCreateArgs {
    project_uid: String,
    title: String,
    #[serde(default = "default_json_obj")]
    scope: Value,
    #[serde(default)]
    expires_in_secs: Option<i64>,
    items: Vec<ExtPlanItemInput>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PlanSubmitArgs {
    project_uid: String,
    plan_uid: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ApprovalGetArgs {
    project_uid: String,
    approval_uid: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RunGetArgs {
    project_uid: String,
    run_uid: String,
    #[serde(default)]
    step_cursor: Option<String>,
    #[serde(default)]
    step_limit: Option<usize>,
    #[serde(default)]
    create_result_ref: Option<bool>,
    #[serde(default)]
    result_ref_ttl_secs: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RunRefArgs {
    project_uid: String,
    run_uid: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RunRetryArgs {
    project_uid: String,
    run_uid: String,
    #[serde(default)]
    idempotency_key: Option<String>,
    #[serde(default)]
    step_uids: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RunRestoreRequestArgs {
    project_uid: String,
    run_uid: String,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    step_uids: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ResourceVersionsArgs {
    project_uid: String,
    kind: String,
    resource_uid: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ResultRefGetArgs {
    ref_uid: String,
}

fn parse_args<T: for<'de> Deserialize<'de>>(
    tool_name: &str,
    raw: Value,
) -> Result<T, ExternalOpsError> {
    serde_json::from_value(raw).map_err(|e| {
        ExternalOpsError::Validation(format!("invalid arguments for {tool_name}: {e}"))
    })
}

fn serialize_data<T: serde::Serialize>(val: &T) -> Result<Value, ExternalOpsError> {
    serde_json::to_value(val)
        .map_err(|e| ExternalOpsError::Internal(format!("serialize MCP tool output failed: {e}")))
}

fn wrap_ok(
    tool_name: &str,
    caller: &ExternalCaller,
    request_id: &str,
    text_zh: String,
    text_en: String,
    data: Value,
) -> McpCallToolOutput {
    let text = if matches!(caller.effective_locale, Locale::En) {
        text_en
    } else {
        text_zh
    };
    McpCallToolOutput {
        tool_name: tool_name.to_owned(),
        is_error: false,
        cancelled: false,
        text,
        structured_content: json!({
            "tool": tool_name,
            "channel": "mcp",
            "identity_mode": caller.identity_mode,
            "delegated_user_uid": caller.delegated_user_uid,
            "request_id": request_id,
            "data": data,
        }),
        progress_events_emitted: 0,
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn dispatch_data_exec_tool(
    external_ops: &ExternalOpsService,
    caller: &ExternalCaller,
    caps: &LiveAgentCapabilities,
    request_id: &str,
    tool_name: &str,
    arguments: Value,
    now_override: Option<i64>,
) -> Option<Result<McpCallToolOutput, ExternalOpsError>> {
    let res: Result<McpCallToolOutput, ExternalOpsError> =
        match tool_name {
            // =====================================================================
            // Tables (15)
            // =====================================================================
            "nookrel.tables.list" => {
                async {
                    let args: TablesListArgs = parse_args(tool_name, arguments)?;
                    caps.enforce_delegated_project_access(caller, &args.project_uid, false)?;
                    let page = external_ops
                        .list_tables(
                            caller,
                            &args.project_uid,
                            args.cursor.as_deref(),
                            args.limit,
                        )
                        .await?;
                    let n = page.items.len();
                    Ok(wrap_ok(
                        tool_name,
                        caller,
                        request_id,
                        format!("已返回 {n} 张数据表"),
                        format!("Returned {n} table(s)"),
                        serialize_data(&page)?,
                    ))
                }
                .await
            }
            "nookrel.tables.create" => {
                async {
                    let args: TablesCreateArgs = parse_args(tool_name, arguments)?;
                    caps.enforce_delegated_project_access(caller, &args.project_uid, true)?;
                    let tbl = external_ops
                        .create_table(
                            caller,
                            request_id,
                            &args.project_uid,
                            ExtCreateTableInput {
                                name: args.name,
                                description: args.description,
                                initial_fields: args.initial_fields,
                                approval_uid: args.approval_uid,
                                preauth_uid: args.preauth_uid,
                            },
                            now_override,
                        )
                        .await?;
                    let uid = tbl.table_uid.clone();
                    Ok(wrap_ok(
                        tool_name,
                        caller,
                        request_id,
                        format!("已创建数据表：{uid}"),
                        format!("Created table: {uid}"),
                        serialize_data(&tbl)?,
                    ))
                }
                .await
            }
            "nookrel.tables.schema.get" => {
                async {
                    let args: TableRefArgs = parse_args(tool_name, arguments)?;
                    caps.enforce_delegated_project_access(caller, &args.project_uid, false)?;
                    let schema = external_ops
                        .get_table_schema(caller, &args.project_uid, &args.table_uid)
                        .await?;
                    let fc = schema.fields.len();
                    Ok(wrap_ok(
                        tool_name,
                        caller,
                        request_id,
                        format!("已获取数据表 {} 结构（{fc} 个字段）", args.table_uid),
                        format!(
                            "Fetched schema for table {} ({fc} field(s))",
                            args.table_uid
                        ),
                        serialize_data(&schema)?,
                    ))
                }
                .await
            }
            "nookrel.tables.fields.create" => async {
                let args: TableFieldCreateArgs = parse_args(tool_name, arguments)?;
                caps.enforce_delegated_project_access(caller, &args.project_uid, true)?;
                let (field, schema_version) = external_ops
                    .create_table_field(
                        caller,
                        request_id,
                        &args.project_uid,
                        &args.table_uid,
                        ExtCreateTableFieldInput {
                            name: args.name,
                            field_type: args.field_type,
                            description: args.description,
                            is_primary: args.is_primary,
                            is_required: args.is_required,
                            is_unique: args.is_unique,
                            is_indexed: args.is_indexed,
                            default_value: args.default_value,
                            config: args.config,
                            expected_schema_version: args.expected_schema_version,
                            approval_uid: args.approval_uid,
                            preauth_uid: args.preauth_uid,
                        },
                        now_override,
                    )
                    .await?;
                let fuid = field.field_uid.clone();
                Ok(wrap_ok(
                    tool_name,
                    caller,
                    request_id,
                    format!("已新增字段 {fuid}（schema v{schema_version}）"),
                    format!("Created field {fuid} (schema v{schema_version})"),
                    json!({ "field": serialize_data(&field)?, "schema_version": schema_version }),
                ))
            }
            .await,
            "nookrel.tables.fields.update" => async {
                let args: TableFieldUpdateArgs = parse_args(tool_name, arguments)?;
                caps.enforce_delegated_project_access(caller, &args.project_uid, true)?;
                let (field, schema_version) = external_ops
                    .update_table_field(
                        caller,
                        request_id,
                        &args.project_uid,
                        &args.table_uid,
                        &args.field_uid,
                        ExtUpdateTableFieldInput {
                            name: args.name,
                            description: args.description,
                            is_indexed: args.is_indexed,
                            is_required: args.is_required,
                            is_unique: args.is_unique,
                            default_value: args.default_value,
                            config: args.config,
                            expected_schema_version: args.expected_schema_version,
                            approval_uid: args.approval_uid,
                            preauth_uid: args.preauth_uid,
                        },
                        now_override,
                    )
                    .await?;
                let fuid = field.field_uid.clone();
                Ok(wrap_ok(
                    tool_name,
                    caller,
                    request_id,
                    format!("已更新字段 {fuid}（schema v{schema_version}）"),
                    format!("Updated field {fuid} (schema v{schema_version})"),
                    json!({ "field": serialize_data(&field)?, "schema_version": schema_version }),
                ))
            }
            .await,
            "nookrel.tables.relations.create" => {
                async {
                    let args: TableRelationCreateArgs = parse_args(tool_name, arguments)?;
                    caps.enforce_delegated_project_access(caller, &args.project_uid, true)?;
                    let rel = external_ops
                        .create_table_relation(
                            caller,
                            request_id,
                            &args.project_uid,
                            &args.table_uid,
                            ExtCreateRelationInput {
                                name: args.name,
                                target_table_uid: args.target_table_uid,
                                cardinality: args.cardinality,
                                is_bidirectional: args.is_bidirectional,
                                inverse_field_name: args.inverse_field_name,
                                description: args.description,
                                approval_uid: args.approval_uid,
                                preauth_uid: args.preauth_uid,
                            },
                            now_override,
                        )
                        .await?;
                    let ruid = rel.relation_field_uid.clone();
                    Ok(wrap_ok(
                        tool_name,
                        caller,
                        request_id,
                        format!("已创建表间关联：{ruid}"),
                        format!("Created table relation: {ruid}"),
                        serialize_data(&rel)?,
                    ))
                }
                .await
            }
            "nookrel.tables.formulas.validate" => {
                async {
                    let args: TableFormulaValidateArgs = parse_args(tool_name, arguments)?;
                    caps.enforce_delegated_project_access(caller, &args.project_uid, false)?;
                    let res = external_ops
                        .validate_table_formula(
                            caller,
                            &args.project_uid,
                            &args.table_uid,
                            ExtFormulaValidateInput {
                                expression: args.expression,
                                field_uid: args.field_uid,
                            },
                        )
                        .await?;
                    let ok = res.valid;
                    Ok(wrap_ok(
                        tool_name,
                        caller,
                        request_id,
                        format!("公式校验完成（valid={ok}）"),
                        format!("Formula validation finished (valid={ok})"),
                        serialize_data(&res)?,
                    ))
                }
                .await
            }
            "nookrel.tables.formulas.set" => {
                async {
                    let args: TableFormulaSetArgs = parse_args(tool_name, arguments)?;
                    caps.enforce_delegated_project_access(caller, &args.project_uid, true)?;
                    let res = external_ops
                        .set_table_field_formula(
                            caller,
                            request_id,
                            &args.project_uid,
                            &args.table_uid,
                            &args.field_uid,
                            ExtSetFieldFormulaInput {
                                expression: args.expression,
                                expected_schema_version: args.expected_schema_version,
                                approval_uid: args.approval_uid,
                                preauth_uid: args.preauth_uid,
                            },
                            now_override,
                        )
                        .await?;
                    Ok(wrap_ok(
                        tool_name,
                        caller,
                        request_id,
                        format!("已保存字段 {} 公式", args.field_uid),
                        format!("Saved formula on field {}", args.field_uid),
                        serialize_data(&res)?,
                    ))
                }
                .await
            }
            "nookrel.tables.views.list" => {
                async {
                    let args: TableRefArgs = parse_args(tool_name, arguments)?;
                    caps.enforce_delegated_project_access(caller, &args.project_uid, false)?;
                    let views = external_ops
                        .list_table_views(caller, &args.project_uid, &args.table_uid)
                        .await?;
                    let n = views.len();
                    Ok(wrap_ok(
                        tool_name,
                        caller,
                        request_id,
                        format!("已返回 {n} 个数据表视图"),
                        format!("Returned {n} table view(s)"),
                        json!({ "views": serialize_data(&views)? }),
                    ))
                }
                .await
            }
            "nookrel.tables.views.create" => {
                async {
                    let args: TableViewCreateArgs = parse_args(tool_name, arguments)?;
                    caps.enforce_delegated_project_access(caller, &args.project_uid, true)?;
                    let view = external_ops
                        .create_table_view(
                            caller,
                            request_id,
                            &args.project_uid,
                            &args.table_uid,
                            ExtCreateTableViewInput {
                                name: args.name,
                                view_type: args.view_type,
                                scope: args.scope,
                                config: args.config,
                                is_default: args.is_default,
                                approval_uid: args.approval_uid,
                                preauth_uid: args.preauth_uid,
                            },
                            now_override,
                        )
                        .await?;
                    let vuid = view.view_uid.clone();
                    Ok(wrap_ok(
                        tool_name,
                        caller,
                        request_id,
                        format!("已创建数据表视图：{vuid}"),
                        format!("Created table view: {vuid}"),
                        serialize_data(&view)?,
                    ))
                }
                .await
            }
            "nookrel.tables.records.query" => {
                async {
                    let args: TableRecordsQueryArgs = parse_args(tool_name, arguments)?;
                    caps.enforce_delegated_project_access(caller, &args.project_uid, false)?;
                    let page = external_ops
                        .query_table_records(
                            caller,
                            &args.project_uid,
                            &args.table_uid,
                            ExtQueryRecordsInput {
                                filters: args.filters,
                                filter_logic: args.filter_logic,
                                sorts: args.sorts,
                                field_uids: args.field_uids,
                                cursor: args.cursor,
                                limit: args.limit,
                            },
                        )
                        .await?;
                    let n = page.items.len();
                    Ok(wrap_ok(
                        tool_name,
                        caller,
                        request_id,
                        format!("已查询返回 {n} 条记录"),
                        format!("Queried {n} table record(s)"),
                        serialize_data(&page)?,
                    ))
                }
                .await
            }
            "nookrel.tables.records.aggregate" => {
                async {
                    let args: TableRecordsAggregateArgs = parse_args(tool_name, arguments)?;
                    caps.enforce_delegated_project_access(caller, &args.project_uid, false)?;
                    let agg = external_ops
                        .aggregate_table_records(
                            caller,
                            &args.project_uid,
                            &args.table_uid,
                            ExtAggregateRecordsInput {
                                op: args.op,
                                field_uid: args.field_uid,
                                agg_field_uids: args.agg_field_uids,
                                group_by_field_uid: args.group_by_field_uid,
                                filters: args.filters,
                                filter_logic: args.filter_logic,
                            },
                        )
                        .await?;
                    let matched = agg.total_matched;
                    Ok(wrap_ok(
                        tool_name,
                        caller,
                        request_id,
                        format!("已完成记录聚合（匹配 {matched} 条）"),
                        format!("Completed record aggregation ({matched} matched)"),
                        serialize_data(&agg)?,
                    ))
                }
                .await
            }
            "nookrel.tables.records.batch" => {
                async {
                    let args: TableRecordsBatchArgs = parse_args(tool_name, arguments)?;
                    caps.enforce_delegated_project_access(caller, &args.project_uid, true)?;
                    let res = external_ops
                        .batch_mutate_table_records(
                            caller,
                            request_id,
                            &args.project_uid,
                            &args.table_uid,
                            ExtBatchMutateRecordsInput {
                                ops: args.ops,
                                approval_uid: args.approval_uid,
                                preauth_uid: args.preauth_uid,
                            },
                            now_override,
                        )
                        .await?;
                    let c = res.created.len();
                    let u = res.updated.len();
                    let d = res.deleted_record_uids.len();
                    Ok(wrap_ok(
                        tool_name,
                        caller,
                        request_id,
                        format!("批量记录操作完成（新增 {c} / 更新 {u} / 删除 {d}）"),
                        format!("Batch mutation complete (created {c}, updated {u}, deleted {d})"),
                        serialize_data(&res)?,
                    ))
                }
                .await
            }
            "nookrel.tables.autofill.run" => {
                async {
                    let args: TableAutofillRunArgs = parse_args(tool_name, arguments)?;
                    caps.enforce_delegated_project_access(caller, &args.project_uid, true)?;
                    let res = external_ops
                        .run_table_autofill(
                            caller,
                            request_id,
                            &args.project_uid,
                            &args.table_uid,
                            &args.field_uid,
                            ExtRunAutofillInput {
                                record_uids: args.record_uids,
                                mode: args.mode,
                                approval_uid: args.approval_uid,
                                mock_outputs: HashMap::new(),
                            },
                            now_override,
                        )
                        .await?;
                    let filled = res.succeeded_count;
                    Ok(wrap_ok(
                        tool_name,
                        caller,
                        request_id,
                        format!("AI 自动填充完成（填充 {filled} 条）"),
                        format!("AI autofill completed ({filled} filled)"),
                        serialize_data(&res)?,
                    ))
                }
                .await
            }
            "nookrel.tables.export" => {
                async {
                    let args: TableExportArgs = parse_args(tool_name, arguments)?;
                    caps.enforce_delegated_project_access(caller, &args.project_uid, false)?;
                    let res = external_ops
                        .export_table(
                            caller,
                            request_id,
                            &args.project_uid,
                            &args.table_uid,
                            &args.format,
                            now_override,
                        )
                        .await?;
                    let rows = res.row_count;
                    let fmt = res.format.clone();
                    Ok(wrap_ok(
                        tool_name,
                        caller,
                        request_id,
                        format!("已导出 {rows} 行数据表（{fmt}）"),
                        format!("Exported {rows} table row(s) as {fmt}"),
                        serialize_data(&res)?,
                    ))
                }
                .await
            }
            // =====================================================================
            // Workbooks (14)
            // =====================================================================
            "nookrel.workbooks.list" => {
                async {
                    let args: WorkbooksListArgs = parse_args(tool_name, arguments)?;
                    caps.enforce_delegated_project_access(caller, &args.project_uid, false)?;
                    let page = external_ops
                        .list_workbooks(
                            caller,
                            &args.project_uid,
                            args.cursor.as_deref(),
                            args.limit,
                        )
                        .await?;
                    let n = page.items.len();
                    Ok(wrap_ok(
                        tool_name,
                        caller,
                        request_id,
                        format!("已返回 {n} 个工作簿"),
                        format!("Returned {n} workbook(s)"),
                        serialize_data(&page)?,
                    ))
                }
                .await
            }
            "nookrel.workbooks.create" => {
                async {
                    let args: WorkbooksCreateArgs = parse_args(tool_name, arguments)?;
                    caps.enforce_delegated_project_access(caller, &args.project_uid, true)?;
                    let wb = external_ops
                        .create_workbook(
                            caller,
                            request_id,
                            &args.project_uid,
                            ExtCreateWorkbookInput {
                                name: args.name,
                                date_system: args.date_system,
                                approval_uid: args.approval_uid,
                                preauth_uid: args.preauth_uid,
                            },
                            now_override,
                        )
                        .await?;
                    let uid = wb.workbook_uid.clone();
                    Ok(wrap_ok(
                        tool_name,
                        caller,
                        request_id,
                        format!("已无头创建工作簿：{uid}"),
                        format!("Headlessly created workbook: {uid}"),
                        serialize_data(&wb)?,
                    ))
                }
                .await
            }
            "nookrel.workbooks.sheets.list" => {
                async {
                    let args: WorkbookRefArgs = parse_args(tool_name, arguments)?;
                    caps.enforce_delegated_project_access(caller, &args.project_uid, false)?;
                    let res = external_ops
                        .list_workbook_sheets(caller, &args.project_uid, &args.workbook_uid)
                        .await?;
                    let n = res.sheets.len();
                    Ok(wrap_ok(
                        tool_name,
                        caller,
                        request_id,
                        format!("已返回 {n} 张工作表"),
                        format!("Returned {n} workbook sheet(s)"),
                        serialize_data(&res)?,
                    ))
                }
                .await
            }
            "nookrel.workbooks.sheets.create" => {
                async {
                    let args: WorkbookSheetCreateArgs = parse_args(tool_name, arguments)?;
                    caps.enforce_delegated_project_access(caller, &args.project_uid, true)?;
                    let res = external_ops
                        .create_workbook_sheet(
                            caller,
                            request_id,
                            &args.project_uid,
                            &args.workbook_uid,
                            ExtCreateSheetInput {
                                name: args.name,
                                tab_color: args.tab_color,
                                approval_uid: args.approval_uid,
                                preauth_uid: args.preauth_uid,
                            },
                            now_override,
                        )
                        .await?;
                    let sname = res.sheet.name.clone();
                    Ok(wrap_ok(
                        tool_name,
                        caller,
                        request_id,
                        format!("已新增工作表：{sname}"),
                        format!("Created workbook sheet: {sname}"),
                        serialize_data(&res)?,
                    ))
                }
                .await
            }
            "nookrel.workbooks.ranges.read" => {
                async {
                    let args: WorkbookRangeReadArgs = parse_args(tool_name, arguments)?;
                    caps.enforce_delegated_project_access(caller, &args.project_uid, false)?;
                    let res = external_ops
                        .read_workbook_range(
                            caller,
                            &args.project_uid,
                            &args.workbook_uid,
                            ExtReadRangeInput {
                                sheet_uid: args.sheet_uid,
                                sheet_name: args.sheet_name,
                                range: args.range,
                            },
                        )
                        .await?;
                    let n = res.cells.len();
                    Ok(wrap_ok(
                        tool_name,
                        caller,
                        request_id,
                        format!("已读取选区 {}（{n} 个单元格）", res.range),
                        format!("Read range {} ({n} cell(s))", res.range),
                        serialize_data(&res)?,
                    ))
                }
                .await
            }
            "nookrel.workbooks.ranges.write" => {
                async {
                    let args: WorkbookRangeWriteArgs = parse_args(tool_name, arguments)?;
                    caps.enforce_delegated_project_access(caller, &args.project_uid, true)?;
                    let res = external_ops
                        .write_workbook_range(
                            caller,
                            request_id,
                            &args.project_uid,
                            &args.workbook_uid,
                            ExtWriteRangeInput {
                                sheet_uid: args.sheet_uid,
                                sheet_name: args.sheet_name,
                                range: args.range,
                                values: args.values,
                                cells: args.cells,
                                expected_version: args.expected_version,
                                label: args.label,
                                approval_uid: args.approval_uid,
                                preauth_uid: args.preauth_uid,
                            },
                            now_override,
                        )
                        .await?;
                    let ver = res.version;
                    Ok(wrap_ok(
                        tool_name,
                        caller,
                        request_id,
                        format!("已写入工作簿选区（版本 v{ver}）"),
                        format!("Wrote workbook range (version v{ver})"),
                        serialize_data(&res)?,
                    ))
                }
                .await
            }
            "nookrel.workbooks.ranges.append" => {
                async {
                    let args: WorkbookRangeAppendArgs = parse_args(tool_name, arguments)?;
                    caps.enforce_delegated_project_access(caller, &args.project_uid, true)?;
                    let res = external_ops
                        .append_workbook_rows(
                            caller,
                            request_id,
                            &args.project_uid,
                            &args.workbook_uid,
                            ExtAppendRowsInput {
                                sheet_uid: args.sheet_uid,
                                sheet_name: args.sheet_name,
                                start_col: args.start_col,
                                rows: args.rows,
                                expected_version: args.expected_version,
                                label: args.label,
                                approval_uid: args.approval_uid,
                                preauth_uid: args.preauth_uid,
                            },
                            now_override,
                        )
                        .await?;
                    let rng = res.appended_range.clone();
                    Ok(wrap_ok(
                        tool_name,
                        caller,
                        request_id,
                        format!("已追加行至选区 {rng}"),
                        format!("Appended rows into range {rng}"),
                        serialize_data(&res)?,
                    ))
                }
                .await
            }
            "nookrel.workbooks.ranges.format" => {
                async {
                    let args: WorkbookRangeFormatArgs = parse_args(tool_name, arguments)?;
                    caps.enforce_delegated_project_access(caller, &args.project_uid, true)?;
                    let res = external_ops
                        .format_workbook_range(
                            caller,
                            request_id,
                            &args.project_uid,
                            &args.workbook_uid,
                            ExtFormatRangeInput {
                                sheet_uid: args.sheet_uid,
                                sheet_name: args.sheet_name,
                                range: args.range,
                                number_format: args.number_format,
                                style: args.style,
                                expected_version: args.expected_version,
                                label: args.label,
                                approval_uid: args.approval_uid,
                                preauth_uid: args.preauth_uid,
                            },
                            now_override,
                        )
                        .await?;
                    let ver = res.version;
                    Ok(wrap_ok(
                        tool_name,
                        caller,
                        request_id,
                        format!("已格式化工作簿选区（版本 v{ver}）"),
                        format!("Formatted workbook range (version v{ver})"),
                        serialize_data(&res)?,
                    ))
                }
                .await
            }
            "nookrel.workbooks.ranges.formula" => {
                async {
                    let args: WorkbookRangeFormulaArgs = parse_args(tool_name, arguments)?;
                    caps.enforce_delegated_project_access(caller, &args.project_uid, true)?;
                    let res = external_ops
                        .set_workbook_formulas(
                            caller,
                            request_id,
                            &args.project_uid,
                            &args.workbook_uid,
                            ExtSetFormulasInput {
                                sheet_uid: args.sheet_uid,
                                sheet_name: args.sheet_name,
                                formulas: args.formulas,
                                expected_version: args.expected_version,
                                label: args.label,
                                approval_uid: args.approval_uid,
                                preauth_uid: args.preauth_uid,
                            },
                            now_override,
                        )
                        .await?;
                    let ver = res.version;
                    Ok(wrap_ok(
                        tool_name,
                        caller,
                        request_id,
                        format!("已写入并计算工作簿公式（版本 v{ver}）"),
                        format!("Set and evaluated workbook formulas (version v{ver})"),
                        serialize_data(&res)?,
                    ))
                }
                .await
            }
            "nookrel.workbooks.recalc" => {
                async {
                    let args: WorkbookRecalcArgs = parse_args(tool_name, arguments)?;
                    caps.enforce_delegated_project_access(caller, &args.project_uid, true)?;
                    let res = external_ops
                        .recalc_workbook(
                            caller,
                            request_id,
                            &args.project_uid,
                            &args.workbook_uid,
                            ExtRecalcWorkbookInput {
                                expected_version: args.expected_version,
                                idempotency_key: args.idempotency_key,
                                approval_uid: args.approval_uid,
                                preauth_uid: args.preauth_uid,
                            },
                            now_override,
                        )
                        .await?;
                    let st = res.status.clone();
                    Ok(wrap_ok(
                        tool_name,
                        caller,
                        request_id,
                        format!("工作簿无头重算完成（status={st}）"),
                        format!("Headless workbook recalculation finished (status={st})"),
                        serialize_data(&res)?,
                    ))
                }
                .await
            }
            "nookrel.workbooks.verify" => {
                async {
                    let args: WorkbookVerifyArgs = parse_args(tool_name, arguments)?;
                    caps.enforce_delegated_project_access(caller, &args.project_uid, false)?;
                    let res = external_ops
                        .verify_workbook_readback(
                            caller,
                            &args.project_uid,
                            &args.workbook_uid,
                            ExtVerifyWorkbookInput {
                                checks: args.checks,
                                fail_on_formula_errors: args.fail_on_formula_errors,
                            },
                        )
                        .await?;
                    let ok = res.ok;
                    Ok(wrap_ok(
                        tool_name,
                        caller,
                        request_id,
                        format!("工作簿回读校验完成（ok={ok}）"),
                        format!("Workbook readback verification finished (ok={ok})"),
                        serialize_data(&res)?,
                    ))
                }
                .await
            }
            "nookrel.workbooks.versions.list" => {
                async {
                    let args: WorkbookRefArgs = parse_args(tool_name, arguments)?;
                    caps.enforce_delegated_project_access(caller, &args.project_uid, false)?;
                    let res = external_ops
                        .list_workbook_versions(caller, &args.project_uid, &args.workbook_uid)
                        .await?;
                    let n = res.versions.len();
                    Ok(wrap_ok(
                        tool_name,
                        caller,
                        request_id,
                        format!("已返回 {n} 条工作簿版本记录"),
                        format!("Returned {n} workbook version(s)"),
                        serialize_data(&res)?,
                    ))
                }
                .await
            }
            "nookrel.workbooks.versions.save" => {
                async {
                    let args: WorkbookVersionSaveArgs = parse_args(tool_name, arguments)?;
                    caps.enforce_delegated_project_access(caller, &args.project_uid, true)?;
                    let res = external_ops
                        .save_workbook_version(
                            caller,
                            request_id,
                            &args.project_uid,
                            &args.workbook_uid,
                            ExtSaveVersionInput {
                                label: args.label,
                                expected_version: args.expected_version,
                                approval_uid: args.approval_uid,
                                preauth_uid: args.preauth_uid,
                            },
                            now_override,
                        )
                        .await?;
                    let vno = res.version.version;
                    Ok(wrap_ok(
                        tool_name,
                        caller,
                        request_id,
                        format!("已保存工作簿版本快照 v{vno}"),
                        format!("Saved workbook version snapshot v{vno}"),
                        serialize_data(&res)?,
                    ))
                }
                .await
            }
            "nookrel.workbooks.export" => {
                async {
                    let args: WorkbookExportArgs = parse_args(tool_name, arguments)?;
                    caps.enforce_delegated_project_access(caller, &args.project_uid, false)?;
                    let res = external_ops
                        .export_workbook(
                            caller,
                            request_id,
                            &args.project_uid,
                            &args.workbook_uid,
                            ExtExportWorkbookInput {
                                format: args.format,
                                sheet_uid: args.sheet_uid,
                                print_area: args.print_area,
                                locale: args.locale,
                            },
                            now_override,
                        )
                        .await?;
                    let fmt = res.format.clone();
                    let sz = res.size_bytes;
                    Ok(wrap_ok(
                        tool_name,
                        caller,
                        request_id,
                        format!("已无头导出工作簿（{fmt}, {sz} B）"),
                        format!("Headlessly exported workbook ({fmt}, {sz} bytes)"),
                        serialize_data(&res)?,
                    ))
                }
                .await
            }
            // =====================================================================
            // Files & Parse Progress (7)
            // =====================================================================
            "nookrel.files.list" => {
                async {
                    let args: FilesListArgs = parse_args(tool_name, arguments)?;
                    caps.enforce_delegated_project_access(caller, &args.project_uid, false)?;
                    let page = external_ops
                        .list_files(
                            caller,
                            &args.project_uid,
                            args.folder_uid.as_deref(),
                            args.cursor.as_deref(),
                            args.limit,
                        )
                        .await?;
                    let n = page.items.len();
                    Ok(wrap_ok(
                        tool_name,
                        caller,
                        request_id,
                        format!("已返回 {n} 个项目文件"),
                        format!("Returned {n} project file(s)"),
                        serialize_data(&page)?,
                    ))
                }
                .await
            }
            "nookrel.files.versions" => {
                async {
                    let args: FileVersionsArgs = parse_args(tool_name, arguments)?;
                    caps.enforce_delegated_project_access(caller, &args.project_uid, false)?;
                    let res = external_ops
                        .list_file_versions(caller, &args.project_uid, &args.file_uid)
                        .await?;
                    let n = res.versions.len();
                    Ok(wrap_ok(
                        tool_name,
                        caller,
                        request_id,
                        format!("已返回 {n} 个文件版本"),
                        format!("Returned {n} file version(s)"),
                        serialize_data(&res)?,
                    ))
                }
                .await
            }
            "nookrel.files.upload.create" => {
                async {
                    let args: FileUploadCreateArgs = parse_args(tool_name, arguments)?;
                    caps.enforce_delegated_project_access(caller, &args.project_uid, true)?;
                    let sess = external_ops
                        .create_file_upload_session(
                            caller,
                            request_id,
                            &args.project_uid,
                            ExtCreateUploadSessionInput {
                                folder_uid: args.folder_uid,
                                target_file_uid: args.target_file_uid,
                                file_name: args.file_name,
                                declared_mime: args.declared_mime,
                                total_size_bytes: args.total_size_bytes,
                                chunk_size_bytes: args.chunk_size_bytes,
                                expected_blake3: args.expected_blake3,
                                idempotency_key: args.idempotency_key,
                                approval_uid: args.approval_uid,
                                preauth_uid: args.preauth_uid,
                            },
                            now_override,
                        )
                        .await?;
                    let suid = sess.session_uid.clone();
                    Ok(wrap_ok(
                        tool_name,
                        caller,
                        request_id,
                        format!("已创建上传会话：{suid}"),
                        format!("Created upload session: {suid}"),
                        serialize_data(&sess)?,
                    ))
                }
                .await
            }
            "nookrel.files.upload.chunk" => {
                async {
                    let args: FileUploadChunkArgs = parse_args(tool_name, arguments)?;
                    caps.enforce_delegated_project_access(caller, &args.project_uid, true)?;
                    let bytes = decode_base64_std(&args.content_base64)?;
                    let sess = external_ops
                        .upload_file_chunk(
                            caller,
                            request_id,
                            &args.project_uid,
                            &args.session_uid,
                            args.chunk_index,
                            &bytes,
                            now_override,
                        )
                        .await?;
                    Ok(wrap_ok(
                        tool_name,
                        caller,
                        request_id,
                        format!("已上传分片 #{}（{} B）", args.chunk_index, bytes.len()),
                        format!(
                            "Uploaded chunk #{} ({} bytes)",
                            args.chunk_index,
                            bytes.len()
                        ),
                        serialize_data(&sess)?,
                    ))
                }
                .await
            }
            "nookrel.files.upload.complete" => {
                async {
                    let args: FileUploadCompleteArgs = parse_args(tool_name, arguments)?;
                    caps.enforce_delegated_project_access(caller, &args.project_uid, true)?;
                    let stored = external_ops
                        .complete_file_upload(
                            caller,
                            request_id,
                            &args.project_uid,
                            &args.session_uid,
                            now_override,
                        )
                        .await?;
                    let fuid = stored.file_uid.clone();
                    let vno = stored.version_no;
                    Ok(wrap_ok(
                        tool_name,
                        caller,
                        request_id,
                        format!("已完成文件上传：{fuid}（v{vno}）"),
                        format!("Completed file upload: {fuid} (v{vno})"),
                        serialize_data(&stored)?,
                    ))
                }
                .await
            }
            "nookrel.files.download" => {
                async {
                    let args: FileVersionRefArgs = parse_args(tool_name, arguments)?;
                    caps.enforce_delegated_project_access(caller, &args.project_uid, false)?;
                    let dl = external_ops
                        .download_file(
                            caller,
                            request_id,
                            &args.project_uid,
                            &args.file_uid,
                            args.version_uid.as_deref(),
                            now_override,
                        )
                        .await?;
                    let b64 = encode_base64_std(&dl.bytes);
                    let sz = dl.size_bytes;
                    let name = dl.name.clone();
                    let data = json!({
                        "file_uid": dl.file_uid,
                        "version_uid": dl.version_uid,
                        "version_no": dl.version_no,
                        "name": dl.name,
                        "detected_mime": dl.detected_mime,
                        "size_bytes": dl.size_bytes,
                        "blake3_hex": dl.blake3_hex,
                        "sha256_hex": dl.sha256_hex,
                        "content_base64": b64,
                    });
                    Ok(wrap_ok(
                        tool_name,
                        caller,
                        request_id,
                        format!("已下载文件 {name}（{sz} B）"),
                        format!("Downloaded file {name} ({sz} bytes)"),
                        data,
                    ))
                }
                .await
            }
            "nookrel.files.parse_status" => {
                async {
                    let args: FileVersionRefArgs = parse_args(tool_name, arguments)?;
                    caps.enforce_delegated_project_access(caller, &args.project_uid, false)?;
                    let st = external_ops
                        .get_file_parse_status(
                            caller,
                            &args.project_uid,
                            &args.file_uid,
                            args.version_uid.as_deref(),
                        )
                        .await?;
                    let ps = st.parse_status.clone();
                    Ok(wrap_ok(
                        tool_name,
                        caller,
                        request_id,
                        format!("文件解析状态：{ps}"),
                        format!("File parse status: {ps}"),
                        serialize_data(&st)?,
                    ))
                }
                .await
            }
            // =====================================================================
            // Execution & Recovery (9)
            // =====================================================================
            "nookrel.plans.create" => {
                async {
                    let args: PlanCreateArgs = parse_args(tool_name, arguments)?;
                    caps.enforce_delegated_project_access(caller, &args.project_uid, true)?;
                    let plan = external_ops
                        .create_change_plan(
                            caller,
                            request_id,
                            &args.project_uid,
                            ExtCreateChangePlanInput {
                                title: args.title,
                                scope: args.scope,
                                expires_in_secs: args.expires_in_secs,
                                items: args.items,
                            },
                            now_override,
                        )
                        .await?;
                    let puid = plan.plan_uid.clone();
                    Ok(wrap_ok(
                        tool_name,
                        caller,
                        request_id,
                        format!("已创建变更计划草案：{puid}"),
                        format!("Created draft change plan: {puid}"),
                        serialize_data(&plan)?,
                    ))
                }
                .await
            }
            "nookrel.plans.submit" => {
                async {
                    let args: PlanSubmitArgs = parse_args(tool_name, arguments)?;
                    caps.enforce_delegated_project_access(caller, &args.project_uid, true)?;
                    let res = external_ops
                        .submit_change_plan_for_approval(
                            caller,
                            request_id,
                            &args.project_uid,
                            &args.plan_uid,
                            now_override,
                        )
                        .await?;
                    let auid = res.approval.approval_uid.clone();
                    Ok(wrap_ok(
                        tool_name,
                        caller,
                        request_id,
                        format!("已提交变更计划待人类审批：{auid}"),
                        format!("Submitted change plan for human approval: {auid}"),
                        serialize_data(&res)?,
                    ))
                }
                .await
            }
            "nookrel.approvals.get" => {
                async {
                    let args: ApprovalGetArgs = parse_args(tool_name, arguments)?;
                    caps.enforce_delegated_project_access(caller, &args.project_uid, false)?;
                    let apr = external_ops
                        .get_approval_status(
                            caller,
                            &args.project_uid,
                            &args.approval_uid,
                            now_override,
                        )
                        .await?;
                    let st = apr.status.clone();
                    Ok(wrap_ok(
                        tool_name,
                        caller,
                        request_id,
                        format!("审批单 {} 状态：{st}", args.approval_uid),
                        format!("Approval {} status: {st}", args.approval_uid),
                        serialize_data(&apr)?,
                    ))
                }
                .await
            }
            "nookrel.runs.get" => {
                async {
                    let args: RunGetArgs = parse_args(tool_name, arguments)?;
                    caps.enforce_delegated_project_access(caller, &args.project_uid, false)?;
                    let run = external_ops
                        .get_run_status(
                            caller,
                            &args.project_uid,
                            &args.run_uid,
                            ExtGetRunQuery {
                                step_cursor: args.step_cursor,
                                step_limit: args.step_limit,
                                create_result_ref: args.create_result_ref,
                                result_ref_ttl_secs: args.result_ref_ttl_secs,
                            },
                            now_override,
                        )
                        .await?;
                    let st = run.run.status.clone();
                    let sc = run.steps.len();
                    Ok(wrap_ok(
                        tool_name,
                        caller,
                        request_id,
                        format!("执行批次 {} 状态：{st}（本页 {sc} 步）", args.run_uid),
                        format!("Run {} status: {st} ({sc} step(s) in page)", args.run_uid),
                        serialize_data(&run)?,
                    ))
                }
                .await
            }
            "nookrel.runs.cancel" => {
                async {
                    let args: RunRefArgs = parse_args(tool_name, arguments)?;
                    caps.enforce_delegated_project_access(caller, &args.project_uid, true)?;
                    let res = external_ops
                        .cancel_run(
                            caller,
                            request_id,
                            &args.project_uid,
                            &args.run_uid,
                            now_override,
                        )
                        .await?;
                    let already = res.already_canceled;
                    Ok(wrap_ok(
                        tool_name,
                        caller,
                        request_id,
                        format!(
                            "已取消执行批次 {}（already_canceled={already}）",
                            args.run_uid
                        ),
                        format!("Canceled run {} (already_canceled={already})", args.run_uid),
                        serialize_data(&res)?,
                    ))
                }
                .await
            }
            "nookrel.runs.retry" => {
                async {
                    let args: RunRetryArgs = parse_args(tool_name, arguments)?;
                    caps.enforce_delegated_project_access(caller, &args.project_uid, true)?;
                    let res = external_ops
                        .retry_run(
                            caller,
                            request_id,
                            &args.project_uid,
                            &args.run_uid,
                            ExtRetryRunInput {
                                idempotency_key: args.idempotency_key,
                                step_uids: args.step_uids,
                            },
                            now_override,
                        )
                        .await?;
                    let n = res.retried_step_uids.len();
                    Ok(wrap_ok(
                        tool_name,
                        caller,
                        request_id,
                        format!("已重试执行批次 {} 的 {n} 个失败步骤", args.run_uid),
                        format!("Retried {n} failed step(s) in run {}", args.run_uid),
                        serialize_data(&res)?,
                    ))
                }
                .await
            }
            "nookrel.runs.request_restore" => async {
                let args: RunRestoreRequestArgs = parse_args(tool_name, arguments)?;
                caps.enforce_delegated_project_access(caller, &args.project_uid, true)?;
                let res = external_ops
                    .request_run_restore(
                        caller,
                        request_id,
                        &args.project_uid,
                        &args.run_uid,
                        ExtRestoreRequestInput {
                            reason: args.reason,
                            step_uids: args.step_uids,
                        },
                        now_override,
                    )
                    .await?;
                let auid = res.approval_uid.clone();
                Ok(wrap_ok(
                    tool_name,
                    caller,
                    request_id,
                    format!("已提交恢复变更计划待人类审批：{auid}（零直接写入）"),
                    format!(
                        "Submitted approval-gated restore request: {auid} (zero direct mutation)"
                    ),
                    serialize_data(&res)?,
                ))
            }
            .await,
            "nookrel.resources.versions" => {
                async {
                    let args: ResourceVersionsArgs = parse_args(tool_name, arguments)?;
                    caps.enforce_delegated_project_access(caller, &args.project_uid, false)?;
                    let res = external_ops
                        .list_resource_versions(
                            caller,
                            &args.project_uid,
                            &args.kind,
                            &args.resource_uid,
                        )
                        .await?;
                    let n = res.versions.len();
                    Ok(wrap_ok(
                        tool_name,
                        caller,
                        request_id,
                        format!("已返回 {n} 条资源版本记录"),
                        format!("Returned {n} resource version(s)"),
                        serialize_data(&res)?,
                    ))
                }
                .await
            }
            "nookrel.result_refs.get" => {
                async {
                    let args: ResultRefGetArgs = parse_args(tool_name, arguments)?;
                    let rec = external_ops
                        .get_result_ref(caller, &args.ref_uid, now_override)
                        .await?;
                    caps.enforce_delegated_project_access(caller, &rec.project_uid, false)?;
                    Ok(wrap_ok(
                        tool_name,
                        caller,
                        request_id,
                        format!("已读取大结果引用：{}", args.ref_uid),
                        format!("Fetched result reference: {}", args.ref_uid),
                        serialize_data(&rec)?,
                    ))
                }
                .await
            }
            _ => return None,
        };
    Some(res)
}

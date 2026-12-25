# 03 — 应用页面、权限矩阵、结构化字段、公式、工作簿兼容与导入指南

> 本手册是 Nookrel 交付文档（[交付总索引](./README.md)）的应用与数据能力规范，对应 PRD §3.2、§5–§9 与 §15.3，严格以当前代码库与验收证据为准。

---

## 1. 应用导航、页面可见性与完整权限矩阵

### 1.1 全局主导航与头像菜单（4 个固定主导航 + 7 个项目内部标签）

| 入口位置 | 页面 / 标签 | 中文名 (`zh-CN`) | 英文名 (`en`) | 可见角色 | 说明 |
| --- | --- | --- | --- | --- | --- |
| 顶栏主导航 1 | 项目 | 项目 | Projects | 所有已登录成员 | 仅显示所属/有权限项目，未授权项目零泄露（`404`） |
| 顶栏主导航 2 | 进展 | 进展 | Progress | 所有已登录成员 | 仅聚合有权项目的真实推进指标与里程碑 |
| 顶栏主导航 3 | 动态 | 动态 | Activity | 所有已登录成员 | 实时活动流（按查看者权限过滤，区分人/Agent/通道） |
| 顶栏主导航 4 | 我自己 | 我自己 | Me | 所有已登录成员 | 个人待办、待审批（AI/变更计划/交付审核）、通知 |
| 项目内标签 1 | 概览 / 设置 | 概览 | Overview | 项目成员（设置仅项目/根管理员） | 项目元信息、AI 上下文与出站策略配置 |
| 项目内标签 2 | 任务 | 任务 | Tasks | 项目成员 | 任务列表、评论、依赖、Agent 派发与交付验收 |
| 项目内标签 3 | 文档 | 文档 | Docs | 项目成员 | 块级富文本文档、目录、单写租约、历史版本、PDF/DOCX 导出 |
| 项目内标签 4 | 数据表 | 数据表 | Tables | 项目成员 | 网格、看板、日历、画廊、表单 5 视图；字段/公式/关联/汇总 |
| 项目内标签 5 | 工作簿 | 工作簿 | Workbooks | 项目成员 | 类 Excel 多 Sheet 网格、WASM 本地试算 + 服务端复算/导出 |
| 项目内标签 6 | 文件 | 文件 | Files | 项目成员 | 文件夹树、分片断点续传（最高 1 GiB）、安全预览、版本历史 |
| 项目内标签 7 | 自动化 / 集成 | 集成与自动化 | Integrations | 项目管理员 / 根管理员 | Webhook、项目级自动化规则、项目模板、数据导入导出 |
| 右上角头像菜单 | 个人设置 | 个人设置 | Profile & Preferences | 所有已登录成员 | 界面语言 (`zh-CN`/`en`)、密码与会话管理、个人通知 |
| 右上角头像菜单 | 团队与成员 / Agent 管理 / 备份与恢复 / 运行状态与审计 | 管理中心 | Administration | **仅根管理员**（普通成员隐藏入口，直访 API 返回 `403`） | 用户/团队治理、Agent 创建与紧急吊销、模型/出站白名单、在线备份与全站恢复、12 项运行状态与审计查询 |

### 1.2 PRD §3.2 完整角色权限矩阵

| 能力域 | 根管理员 (`root_admin`) | 项目管理员 (`project_admin`) | 项目编辑 (`editor`) | 项目只读 (`viewer`) | Agent 账号 (`agent`) |
| --- | --- | --- | --- | --- | --- |
| 首次初始化 / 全局安全策略 / 团队成员治理 | 允许（受最后一个根管理员防误锁保护） | 拒绝 (`403`) | 拒绝 (`403`) | 拒绝 (`403`) | 禁止（永远不可获取管理员权限） |
| 创建项目 | 允许 | 仅当 `can_create_project=1` | 仅当 `can_create_project=1` | 拒绝 (`403`) | 不可直接创建；仅可提交创建申请待人类审批 |
| 项目内成员与角色管理 | 允许 | 允许（限本项目） | 拒绝 (`403`) | 拒绝 (`403`) | 默认拒绝（仅允许列表内明确授权后仍需人类二次确认） |
| 读取项目任务 / 文档 / 数据表 / 工作簿 / 文件 | 允许（所属项目） | 允许 | 允许 | 允许 | 仅限显式授予的项目与资源类别（`tasks`/`docs`/`tables`/`workbooks`/`files`） |
| 新建 / 编辑任务、文档、记录、工作簿、上传文件 | 允许 | 允许 | 允许 | 拒绝 (`403`) | 仅 `editor` 角色 + 类别授权 + 有效人类 `approval_uid` 或低风险预授权（`ai_pre_authorizations`） |
| 删除内容 / 移入回收站 | 允许 | 允许 | 仅本人创建且 `allow_delete_own=1` | 拒绝 (`403`) | 高风险删除动作禁止预授权，必须逐次人类确认 |
| 彻底删除 / 回收站恢复 | 允许 | 允许（本项目） | 拒绝 (`403`) | 拒绝 (`403`) | 拒绝 (`403`) |
| 导出数据表 / 工作簿 / 文档 / 项目包 | 允许 | 允许 | 仅当 `allow_export=1` | 默认拒绝（除非显式 `allow_export=1`） | 仅当 `allow_export=1` 且满足审批/出站策略 |
| 敏感列 / 敏感字段 (`is_sensitive=1`) 访问 | 允许（显式授权角色） | 允许（按列策略） | 按列可见性策略，跨渠道统一脱敏/拦截 | 默认隐藏，搜索/汇总/公式/导出/Webhook/AI 全渠道零泄露 | 默认严格禁止出站与跨渠道泄露（T064 / T079 / T152 实测） |
| 共享视图 / 布局保存 | 允许 | 允许 | 仅当 `allow_shared_layout=1` | 拒绝 (`403`) | 拒绝 (`403`) |
| Agent 交付任务完成 (`tasks/{uid}/complete`) | 允许 | 允许 | 允许（人类指派任务） | 拒绝 (`403`) | **硬拦截 (`409 AGENT_TASK_REQUIRES_DELIVERY_FLOW`)**：必须经交付提交 -> 人类审核通过（或显式 `allow_auto_complete` 预授权且回读校验通过） |
| 在线备份 / 隔离演练 / 全站恢复 / 对象 GC / 审计 | 允许（需近期重认证） | 拒绝 (`403`) | 拒绝 (`403`) | 拒绝 (`403`) | 拒绝 (`403`) |

> 权限隔离实现参考：[app/crates/nookrel-adapters/src/projects.rs](../../crates/nookrel-adapters/src/projects.rs)、[app/crates/nookrel-adapters/src/table_fields.rs](../../crates/nookrel-adapters/src/table_fields.rs)、[app/crates/nookrel-adapters/src/external_ops.rs](../../crates/nookrel-adapters/src/external_ops.rs)；跨渠道安全回归见 [t152_cross_channel_security_audit.rs](../../crates/nookrel-web/tests/suites/t152_cross_channel_security_audit.rs)。

---

## 2. 结构化数据表字段类型规范

Nookrel 结构化数据表（`tbl_fields` / `tbl_records` / `tbl_typed_indexes`）支持完整强类型字段、唯一约束、敏感列隔离与类型转换保护（实现于 [table_fields.rs](../../crates/nookrel-adapters/src/table_fields.rs)、[table_relations.rs](../../crates/nookrel-adapters/src/table_relations.rs)、[table_formula.rs](../../crates/nookrel-adapters/src/table_formula.rs)）：

| 类别 | `field_type` 标识 | 数据规范与约束说明 | 索引 / 排序 / 汇总行为 |
| --- | --- | --- | --- |
| 基础文本 | `text` | UTF-8 字符串，**严格保留前导零与长编号**（如 `00123`、18+ 位 ID 不做数值折叠） | 写入 `tbl_typed_indexes` 文本键，支持过滤/排序/唯一索引 |
| 联络与链接 | `url`, `email`, `phone` | 协议/邮箱格式/电话规范校验，拒绝 `javascript:` 等危险协议 | 文本键索引，支持精确/包含检索 |
| 数值 | `integer`, `decimal`, `currency`, `percent` | 基于 `rust_decimal` 精确十进制运算（无浮点精度漂移）；支持舍入模式与上下界；**`currency` 分组聚合严禁在无汇率换算下混算不同币种** | 写入精确数值键，支持 `SUM`/`AVG`/`MIN`/`MAX` 与范围下推 |
| 逻辑 | `checkbox` | 布尔值 `true` / `false` | 支持等值过滤与分组 |
| 选项 | `single_select`, `multi_select` | 受控选项表生命周期管理（新建/重命名/归档不破坏历史记录值） | 选项 ID 索引，支持看板/分组视图 |
| 时间与时长 | `date`, `datetime`, `duration` | `date` 为纯日历日（时区无关 `YYYY-MM-DD`）；`datetime` 存储规范 UTC RFC3339 毫秒并按查看者时区渲染；`duration` 为规范时长值 | 时间键索引，支持日历视图与相对日期过滤（今天/本周/近 7 天） |
| 人员与引用 | `member`, `agent`, `task`, `document`, `attachment` | 仅可引用当前项目内有权对象；删除后引用自动脱敏，不泄露已删除标题 | 引用表联动（`resource_references` / `file_references`） |
| 关系与派生 | `relation`, `lookup`, `rollup`, `formula` | `relation` 支持同项目 1-1 / 1-N / N-M（严禁跨项目关联）；软删除保留失效链接标记，恢复后无重复重连；`lookup`/`rollup`/`formula` 继承敏感列保护策略 | 变更依赖图单调 `recalc_seq` 重算，支持循环依赖检测与冲突回滚 |
| 系统与自动 | `auto_number`, `created_at`, `created_by`, `updated_at`, `updated_by` | 数据库事务级单调自增编号与只读审计时间戳/操作者字段 | 只读，写入/导入自动忽略外部伪造值 |
| AI 派生 | `ai_autofill` | 受项目 AI 策略、敏感列拦截与人类审批/预授权管控的自动填充列 | 结果带来源版本与变更审计 |

---

## 3. 确定性公式函数目录

### 3.1 结构化数据表公式函数（[table_formula.rs](../../crates/nookrel-adapters/src/table_formula.rs)）

支持 8 大类确定性求值函数（编译期静态 AST 检查、循环引用完整环路诊断、字段重命名自动保活、严格区分 `null` / `0` / `""` / 错误值、精确币种数学运算）：

| 类别 | 支持函数 | 说明 |
| --- | --- | --- |
| 1. 算术与舍入 | `SUM`, `ABS`, `MOD`, `POW`, `ROUND`, `ROUNDUP`, `ROUNDDOWN`, `FLOOR`, `CEIL` | 基于 `rust_decimal` 精确十进制运算；除零与溢出返回规范错误态 |
| 2. 逻辑与条件 | `AND`, `OR`, `NOT`, `IF`, `SWITCH`, `COALESCE`, `IFERROR` | 短路求值，`IFERROR` 捕获错误并返回安全兜底值 |
| 3. 空值与类型判断 | `ISBLANK`, `BLANK` | 严格区分空值 `BLANK()` 与数字 `0` 或空字符串 `""` |
| 4. 文本处理 | `CONCAT`, `LEN`, `LEFT`, `RIGHT`, `MID`, `UPPER`, `LOWER`, `TRIM`, `CONTAINS`, `REPLACE` | Unicode 字符边界安全（CJK 字符按 `char` 计数而非字节） |
| 5. 日期与时间 | `TODAY`, `NOW`, `YEAR`, `MONTH`, `DAY`, `DATE_ADD`, `DATE_DIFF`, `FORMAT_DATE` | 确定性时钟基准，避免服务端/客户端跨时区漂移 |
| 6. 关联聚合与查找 | `REL_COUNT`, `REL_SUM`, `REL_AVG`, `REL_MIN`, `REL_MAX`, `LOOKUP` | 仅聚合未删除的关联记录；若源列为敏感列自动继承敏感策略并防跨渠道泄露 |
| 7. 比较与运算符 | `+`, `-`, `*`, `/`, `=`, `!=`, `<`, `<=`, `>`, `>=`, `&` | 强类型检查，非法跨币种运算明确报错而非静默截断 |
| 8. 重算与依赖保障 | 单调 `recalc_seq`、依赖图检查、字段类型转换前置冲突校验 | 字段删除/改类型前强制输出完整公式与关系影响清单（T077–T079） |

### 3.2 工作簿公式引擎（[workbook_calc.rs](../../crates/nookrel-domain/src/workbook_calc.rs)，61 个函数）

工作簿在浏览器 WASM 侧与服务端 Rust 共用**同一套** `nookrel-domain` 纯 Rust 确定性引擎（零分叉实现）：

- **聚合与条件统计**：`SUM`, `AVERAGE`, `MIN`, `MAX`, `COUNT`, `COUNTA`, `SUMIF`, `COUNTIF`, `AVERAGEIF`, `SUMIFS`, `COUNTIFS`, `AVERAGEIFS`, `SUMPRODUCT`, `SUBTOTAL`
- **逻辑与错误处理**：`TRUE`, `FALSE`, `IF`, `IFS`, `AND`, `OR`, `NOT`, `ISBLANK`, `ISERROR`, `IFERROR`, `IFNA`, `LET`
- **查找、引用与动态数组**：`VLOOKUP`, `XLOOKUP`, `INDEX`, `MATCH`, `FILTER`, `SORT`, `UNIQUE`, `SEQUENCE`
- **数学与财务**：`ABS`, `ROUND`, `ROUNDDOWN`, `PMT`, `NPV`, `IRR`
- **文本**：`TEXT`, `TEXTJOIN`, `CONCATENATE`, `LEN`, `RIGHT`, `MID`, `TRIM`, `LOWER`
- **日期与工作日**：`DATE`, `YEAR`, `MONTH`, `DAY`, `TODAY`, `DAYS`, `DATEDIF` (`YM`/`MD`/`YD`), `EOMONTH`, `WORKDAY`, `NETWORKDAYS`

> 工作簿 10 万单元格 / 1 万公式跨 5 Sheet 实测：服务端复算 `1.10s–1.14s`，前端 WASM 首开可交互 `1.29s–1.38s`（`<= 15s` 预算，见 [t157_streaming_files_workbook.rs](../../crates/nookrel-adapters/tests/suites/t157_streaming_files_workbook.rs)）。

---

## 4. 工作簿兼容性清单与 Excel 16.0 参考边界

工作簿检查器（[workbook_xlsx_inspect.rs](../../crates/nookrel-adapters/src/workbook_xlsx_inspect.rs)）对所有上传的 `.xlsx` 文件**永久保留原始不可变文件副本**（SHA-256 校验），并在转换前生成结构化 `XlsxCompatReport`：

### 4.1 明确支持 vs 不支持 / 降级边界

| 能力项 | 支持级别 | 行为说明与兼容性报告标记 |
| --- | --- | --- |
| 多 Sheet、单元格值（数值/文本/布尔/日期/公式）、行列宽高、冻结窗格 | **完全支持** | 双向 `.xlsx` 读写往返保真（Excel 16.0 参考样本验证见 T095–T096） |
| 常用单元格样式（字体、加粗/斜体、颜色、填充、边框、对齐、数字/日期格式） | **完全支持** | 保留视觉格式与数字格式码 |
| 61 个内置公式与跨 Sheet 引用、命名区域 (`named_ranges`) | **完全支持** | 支持多 Sheet 依赖图复算与 `1900`/`1904` 日期系统识别 (`date_system`) |
| 合并单元格 (`merged_cells`)、隐藏工作表 (`hidden_sheet`)、隐藏行列 (`hidden_rows_cols`) | **受控支持（显式提示）** | 报告中标注 `findings`；转换为可编辑工作簿时保留或按规则提示 |
| 嵌入图片 (`image` / `embedded_images`)、图表 (`chart`)、数据透视表 (`pivot_table`) | **只读保留原件 / 显式降级** | 报告列出 `images`/`charts`/`pivots` 清单，**不静默丢失**，默认推荐原件只读查看并可独立下载原始 `.xlsx` |
| VBA 宏 (`macro_vba` / `.xlsm`)、外部数据连接 (`external_connection`)、ActiveX / 未知扩展对象 (`unsupported_element` / `unsupported_object`) | **安全拦截 / 禁止执行** | 绝不执行宏与外部连接；清晰标注原因代码，保持原件不可变存档 |
| ZIP 炸弹 / 过深 XML 嵌套 / 超大工作簿 (`oversize_workbook`) | **硬限额保护** | 单条目解压上限 `128 MiB`、总解压上限 `256 MiB`、非空单元格上限 `200,000`；超过 `64 MiB` 或 `100,000` 单元格输出 `oversize_warning`（大于 `2 MiB` 的原件引用 `FileStore` 不可变 Blob，不内联 SQLite） |

---

## 5. 数据导入（CSV / XLSX）错误说明与测试样本目录

### 5.1 CSV / XLSX 导入流程与核心限额

- 支持编码：UTF-8（含/不含 BOM）、GB18030 / GBK 自动检测与流式解码（[workbook_csv.rs](../../crates/nookrel-adapters/src/workbook_csv.rs)）。
- 载荷与流式阈值：CSV 上限 `128 MiB`；超过 `2,000` 行自动切换 O(1) 内存流式模式（预览上限 `200` 条，流式 BLAKE3 `plan_hash`，`1,000` 行/批提交并实时同步 `tbl_typed_indexes`）。
- 导入模式：新建表 (`new_table`)、追加 (`append`)、按键更新 (`upsert`，支持空白单元格清空/保留策略)、**零写入演练预览 (`plan`)**、失败行局部重试 (`retry`) 与完整回滚 (`rollback`)。
- CSV 公式注入防护：导出时自动中和 `=`, `+`, `-`, `@`, `\t`, `\r` 开头单元格（`table_views::tests::csv_formula_injection_is_neutralized`）。

### 5.2 导入与导出错误码速查表（[exchange_api.rs](../../crates/nookrel-web/src/exchange_api.rs) / [import_plan.rs](../../crates/nookrel-adapters/src/import_plan.rs)）

| HTTP 状态 | 错误码 (`code`) | 触发条件 | 建议处理方式 |
| --- | --- | --- | --- |
| `400` | `INVALID_INPUT` | 文件格式损坏、编码无法解码、必填映射缺失、列类型冲突、ZIP 炸弹或超限 | 检查 `errors.csv` 行级错误明细或修正列映射后重新生成计划 |
| `403` | `FORBIDDEN` | 缺少项目 `editor` 权限、无导出授权 (`allow_export=0`) 或敏感列共享已暂停 | 由项目管理员核查成员权限与敏感列策略 |
| `404` | `NOT_FOUND` | 项目、目标数据表或导入会话不存在（或无权访问） | 确认 `project_uid`/`table_uid`/`session_uid` |
| `409` | `CONFLICT` | 计划哈希过期、并发架构变更、唯一约束冲突或 `UNVERIFIED_FORMULA_BLOCKED`（存在未校验公式阻断写入） | 重新执行 `/plan` 或对源公式进行人工复核后再发布 |
| `429` | `CONCURRENCY_LIMIT` / `QUEUE_FULL` | 触发单核重任务并发闸门 (`HeavyJob max=1`) 或排队上限 | 按 `Retry-After` 退避重试 |
| `503` | `MEMORY_PRESSURE_PAUSED` | 内存压力超过高水位，暂停新重任务以保护登录与日常读写 | 等待内存回落至低水位自动恢复 |
| `503` | `COMPUTE_DEGRADED_STORAGE_PROTECTED` / `STORAGE_INSUFFICIENT_HEADROOM` / `STORAGE_SAFE_READ_ONLY` / `TEMP_SPACE_EXCEEDED` | 存储使用率达到 `90%` / 预计写入超出安全余量 / 进入只读保护 / 临时区超额 | 参见 [06 — 监控与故障手册](./06-monitoring-and-fault-runbook.md) 执行空间回收与对象 GC |

### 5.3 合成与兼容性测试样本目录

| 样本套件 | 覆盖场景 | 代码与验收位置 |
| --- | --- | --- |
| T094 CSV 往返样本 | UTF-8 BOM、GB18030、多行引号、前导零长编号、公式注入中和 | [workbook_csv.rs](../../crates/nookrel-adapters/src/workbook_csv.rs) / [t094_workbook_csv.rs](../../crates/nookrel-web/tests/suites/t094_workbook_csv.rs) |
| T095–T096 Excel 16.0 兼容样本 | 合并单元格、隐藏表/行列、图片/图表/透视表、宏拦截、ZIP 炸弹、1900/1904 日期、公式往返 | [workbook_xlsx_inspect.rs](../../crates/nookrel-adapters/src/workbook_xlsx_inspect.rs) / [t096_workbook_xlsx_roundtrip.rs](../../crates/nookrel-web/tests/suites/t096_workbook_xlsx_roundtrip.rs) |
| T098–T102 数据导入导出样本 | 多 Sheet 类型推断、变更计划（清空/保留空白）、零写入预览、部分失败重试、回滚、授权导出与敏感列暂停 | [data_exchange.rs](../../crates/nookrel-adapters/src/data_exchange.rs) / [t102_export_and_permission_linkage.rs](../../crates/nookrel-web/tests/suites/t102_export_and_permission_linkage.rs) |
| T157 大规模性能合成样本 | 1 GiB 分片上传、50 MB (`68,445` 行) CSV 导入、20 MB XLSX 检查、10 万行粘贴、10 万格/1 万公式 5-Sheet 工作簿 | [t157_streaming_files_workbook.rs](../../crates/nookrel-adapters/tests/suites/t157_streaming_files_workbook.rs) |

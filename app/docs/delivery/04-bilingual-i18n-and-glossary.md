# 04 — 中英文双语资源、统一术语表、缺译校验与体验验收

> 本手册是 Nookrel 交付文档（[交付总索引](./README.md)）的国际化与双语规范，对应 PRD §2.3 与 §15.3，全部统计数据均直接核验自仓库源码与验收证据。

---

## 1. 双语支持策略与渲染回退规则

Nookrel 架构规范定义于 [app/docs/architecture/i18n.json](../architecture/i18n.json)：

- **支持语言**：`zh-CN`（简体中文，默认语言）与 `en`（英语），两套语言在结构、文案完整度与首屏性能预算上保持对等。
- **语言解析优先级**：`请求显式语言` -> `当前用户/主体偏好 (users.locale)` -> `zh-CN` 默认回退。
- **跨面渲染规则**：
  - **站内 UI**：按当前查看者语言实时渲染，顶栏/设置页切换后无需重建数据。
  - **邮件模板（邀请/验证/重置密码）**：按收件人偏好语言渲染双语模板（[account_recovery.rs](../../crates/nookrel-adapters/src/account_recovery.rs)）。
  - **REST API / MCP 响应**：支持请求级 `Accept-Language` / `locale` 参数；所有错误与状态返回稳定 `message_id` 与本地化文本，绝不把未翻译的英文句子硬编码为标识。
- **消息 ID 与 ICU 格式化约定**：
  - 消息 ID 严格匹配 `^[a-z][a-z0-9]*(\.[a-z][a-z0-9_]*){2,4}$`（3–5 段点号分隔蛇形词，例如 `auth.login.submit`）。
  - 占位符 `{name}` 采用小驼峰命名；支持 `number`、`integer`、`percent`、`date`、`time`、`datetime` 与 CLDR 复数规则（`zh-CN` 为 `other`，`en` 同时提供 `one` 与 `other`）。
  - **构建期硬门禁**：任何缺译、多余键、占位符集合不一致或新增内联硬编码 `uiText(...)` 都会使 `node scripts/check-i18n.mjs` 与 GitHub Actions CI 构建直接失败。

---

## 2. 前后端双语资源文件清单（1:1 零缺口核验）

### 2.1 前端核心与按需分包词典（`app/web/src/i18n/`）

| 资源域 | 简体中文 (`zh-CN`) | 英文 (`en`) | 词条数 (`zh-CN` / `en`) | 加载策略 |
| --- | --- | --- | --- | --- |
| 核心主词典 | [locales/zh-CN.json](../../web/src/i18n/locales/zh-CN.json) | [locales/en.json](../../web/src/i18n/locales/en.json) | `2,164` / `2,164` (1:1) | 主应用共享基线，按语言懒加载 |
| 认证首屏模块 | [modules/auth-zh-CN.json](../../web/src/i18n/modules/auth-zh-CN.json) | [modules/auth-en.json](../../web/src/i18n/modules/auth-en.json) | `79` / `79` (1:1) | 冷启动登录首屏仅加载当前语言 `auth` 模块，守住首屏体积预算 |
| 文档工作区模块 | [modules/docs-zh-CN.json](../../web/src/i18n/modules/docs-zh-CN.json) | [modules/docs-en.json](../../web/src/i18n/modules/docs-en.json) | `127` / `127` (1:1) | 进入文档标签时按需加载 |
| 结构化数据表模块 | [modules/tables-zh-CN.json](../../web/src/i18n/modules/tables-zh-CN.json) | [modules/tables-en.json](../../web/src/i18n/modules/tables-en.json) | `688` / `688` (1:1) | 进入数据表标签时按需加载 |
| 工作簿模块 | [modules/workbooks-zh-CN.json](../../web/src/i18n/modules/workbooks-zh-CN.json) | [modules/workbooks-en.json](../../web/src/i18n/modules/workbooks-en.json) | `143` / `143` (1:1) | 进入工作簿标签时按需加载 |
| **前端词典合计** | 5 个 `zh-CN` JSON 文件 | 5 个 `en` JSON 文件 | **`3,201` / `3,201` 键（`2,164` 核心 + `1,037` 模块）** | 运行时注册器见 [index.ts](../../web/src/i18n/index.ts) 与 [feature.ts](../../web/src/i18n/feature.ts) |

### 2.2 后端与合同层双语覆盖

- **语言枚举与规范化**：[nookrel-contracts/src/lib.rs](../../crates/nookrel-contracts/src/lib.rs) 定义 `Locale::{ZhCn, En}` 与 `Locale::DEFAULT = ZhCn`。
- **统一错误码与双语错误消息**：[nookrel-contracts/src/api.rs](../../crates/nookrel-contracts/src/api.rs) 与 [nookrel-web/src/auth_api.rs](../../crates/nookrel-web/src/auth_api.rs) 统一返回 `{ code, message_id, message, request_id }`，覆盖认证、权限、数据导入导出、备份恢复、存储限额、内存压力暂停与 REST/MCP 网关。
- **双语邮件模板**：邀请、邮箱验证、密码重置与安全告警均按收件人语言生成完整双语主题与正文（EC-08 Mailpit 实测见 `T019` 证据）。
- **中英文字体嵌入与 PDF 排版**：随仓内嵌可再分发 `OFL-1.1` 字体 `GNU Unifont`（`app/assets/fonts/unifont.otf`），通过纯 Rust `ttf-parser` + `subsetter` 按文档实际字符生成子集字形流（`/FontFile2` / `/FontFile3`）嵌入 PDF，支持离线 CJK 断行与清晰渲染（见 `t058_doc_pdf_typeset` 与 `e2e/t058-doc-pdf.spec.ts`）。

---

## 3. 194 条中英文统一术语表

全项目权威术语表固化于 [app/docs/architecture/glossary.json](../architecture/glossary.json)，共包含 **194 条**统一 `zh-CN` / `en` 映射（`t001`–`t194`），覆盖所有导航、治理角色、业务对象、视图、AI 审批、Agent 集成、备份恢复与运行运维概念。核心主干术语摘录如下：

| 术语领域 | 代表术语（`zh-CN` / `en`） | 规范约束 |
| --- | --- | --- |
| 四大主导航 (`nav: true`) | `项目` / `Project` (`t001`)、`进展` / `Progress` (`t002`)、`动态` / `Activity` (`t003`)、`我自己` / `Me` (`t004`) | 全局顶栏与侧栏严格固定，禁止同义词漂移 |
| 治理与身份 | `根团队` / `Root team` (`t005`)、`根管理员` / `Root admin`、`项目管理员` / `Project admin`、`成员` / `Member`、`只读成员` / `Viewer`、`外部 Agent` / `External Agent` | 角色名称在前后端、审计日志、文档中保持 1:1 |
| 业务协作对象 | `任务` / `Task`、`文档` / `Document`、`结构化数据表` / `Structured table`、`工作簿` / `Workbook`、`文件中心` / `File center`、`回收站` / `Recycle bin` | 区分"数据表 (Table)"与"工作簿 (Workbook)" |
| 视图与数据交换 | `网格视图` / `Grid view`、`看板` / `Kanban`、`日历` / `Calendar`、`画廊` / `Gallery`、`表单` / `Form`、`变更计划` / `Change plan`、`零写入预览` / `Dry-run preview` | 导入/AI 变更统一使用"变更计划"术语 |
| AI、审批与 Agent 交付 | `待审批` / `Pending approval`、`预授权` / `Pre-authorization`、`派发` / `Dispatch`、`交付审核` / `Delivery review`、`退回修订` / `Return for revision`、`人工接管` / `Human takeover` | 严禁混淆"任务完成"与"提交交付" |
| 运维、备份与安全 | `恢复点` / `Recovery point`、`隔离恢复演练` / `Isolated restore drill`、`安全只读模式` / `Safe read-only mode`、`内存压力暂停` / `Memory pressure paused`、`紧急吊销` / `Emergency revoke` | 告警文案、运行状态页与故障手册一致 |

> 完整 194 条机读映射直接查阅 [app/docs/architecture/glossary.json](../architecture/glossary.json)。

---

## 4. 自动化缺译与占位符一致性检查

仓库内置可执行校验脚本 [scripts/check-i18n.mjs](../../../scripts/check-i18n.mjs)，并在 [.github/workflows/ci-and-release.yml](../../../.github/workflows/ci-and-release.yml) 中作为必过 CI 门禁执行：

```bash
# 运行完整中英文双语缺译、占位符一致与 .svelte 内联回归检查
node scripts/check-i18n.mjs
```

检查覆盖项：
1. `locales/zh-CN.json` 与 `locales/en.json` 以及全部 `modules/*-{zh-CN,en}.json` 模块词典的键集合 **100% 双向全等**（0 缺译、0 多余键）。
2. 每条消息的 `{param}` 占位符集合在 `zh-CN` 与 `en` 之间 **100% 匹配**。
3. `.svelte` 组件源码禁止引入新的内联 `uiText(...)` 双语硬编码。
4. 单元测试验证：[app/web/src/i18n/index.test.ts](../../web/src/i18n/index.test.ts)（纳入 `npm test` 回归）。

---

## 5. 双语跨浏览器、无障碍与独立首屏回归套件索引

| 回归套件 | 覆盖范围 | 验收标准 | 随仓路径 |
| --- | --- | --- | --- |
| 跨引擎多视口双语与无障碍 E2E | `1440x900` 桌面 + `390x844` 移动视口、`zh-CN` <-> `en` 实时切换保留草稿与路由、中文 IME 组合键保护、`axe-core` 零违规 | 0 溢出、0 缺译标记、0 无障碍违规 | [app/web/e2e/t153-bilingual-browsers-a11y.spec.ts](../../web/e2e/t153-bilingual-browsers-a11y.spec.ts) |
| 登录与导航壳双语无障碍 E2E | 首次初始化、单框登录、四主导航、默认主页与语言偏好持久化 | 0 控制台错误、0 `axe-core` 违规 | [app/web/e2e/a11y.spec.ts](../../web/e2e/a11y.spec.ts) · [app/web/e2e/t030-auth.spec.ts](../../web/e2e/t030-auth.spec.ts) |
| 前端类型、单测与双语词典校验 | `npm run check` (`svelte-check`)、`npm test` (`vitest`)、`node scripts/check-i18n.mjs` | 0 错误、0 告警、100% 双语键与占位符对齐 | [scripts/check-i18n.mjs](../../../scripts/check-i18n.mjs) |

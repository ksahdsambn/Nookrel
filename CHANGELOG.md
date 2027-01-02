# Changelog / 更新日志

All notable changes to **Nookrel** are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html). Each release leads with English notes followed by a concise Simplified Chinese summary (`简体中文`).

---

## [Unreleased]

- **License**: Relicensed the project from GNU AGPL-3.0-only to **Apache License 2.0 (`Apache-2.0`)**, added root `NOTICE`, and updated license compliance checks (`scripts/check-licenses.mjs`).
- Community governance, brand kit, citation metadata, and bilingual GitHub Issue / PR templates.
- 简体中文：将项目开源协议从 GNU AGPL-3.0-only 变更为 **Apache License 2.0（`Apache-2.0`）**，新增根目录 `NOTICE` 并更新许可合规校验脚本；补充开源社区治理文档、品牌视觉指南、引用元数据与双语 GitHub Issue/PR 模板。

---

## [0.4.10] - 2026-12-31

### Added
- **Permanent Member Deletion with Atomic Handover (`POST /api/v1/admin/members/delete`)**: `root_admin`-only, CSRF-protected endpoint with safeguards preventing self-deletion, last-admin deletion, and agent account deletion.
- Executes in a single atomic SQLite transaction: hands over open tasks, automations, deliveries, and agents to the acting admin, adopts orphaned projects, re-points foreign-key references, revokes active sessions, cancels delegated jobs, removes memberships, deletes the user row (freeing username/email), and appends revocation + audit logs.
- **Settings > Members UX**: Replaced "Disable account" with "Delete member" plus an inline confirmation panel; previously disabled accounts can also be permanently deleted.
- Added backend integration coverage and updated the `t033` Playwright E2E test suite.

> **简体中文摘要**：新增 `root_admin` 专属的永久删除成员能力（`POST /api/v1/admin/members/delete`），具备 CSRF 保护与防自删/防删最后管理员校验，在单事务内原子完成任务/自动化/Agent 交接、孤儿项目接管、会话吊销、账号释放与审计记录；系统设置成员页同步升级为内联确认删除交互（兼容已禁用账号）并补齐集成与 `t033` E2E 测试。

---

## [0.4.9] - 2026-12-30

### Added
- **Table & Workbook Soft-Delete UX**: Added soft-delete workflows for structured data tables and online workbooks with Recycle Bin restoration support.

> **简体中文摘要**：为结构化数据表与在线工作簿新增软删除体验并接入回收站恢复支持。

---

## [0.4.8] - 2026-12-29

### Added
- **Direct Column & Row Deletion UX**: Added direct column and row deletion controls in structured tables, quick-add input reset behavior, and row deletion from the record detail drawer.

> **简体中文摘要**：结构化数据表新增列与行的直接删除交互、快速新增行重置以及记录详情抽屉内的删除操作。

---

## [0.4.7] - 2026-12-29

### Fixed
- **Structured Tables Grid & Creation Fixes**: Fixed row creation when required fields are present, fixed inline column/row renaming, and resolved grid interaction bugs.

> **简体中文摘要**：修复结构化数据表包含必填字段时的新建行问题、行内列/行重命名以及网格交互缺陷。

---

## [0.4.6] - 2026-12-29

### Fixed
- **Table Renaming**: Enabled renaming existing structured data tables directly from the workspace UI.

> **简体中文摘要**：修复并支持在工作区中直接重命名已有结构化数据表。

---

## [0.4.5] - 2026-12-29

### Added
- **Direct Member & Admin Provisioning**: Allowed `root_admin` to directly create admins and members in Team Settings, supporting role-scoped invites, temporary passwords, and re-enabling disabled accounts.

> **简体中文摘要**：支持 `root_admin` 在团队设置中直接创建管理员与普通成员，新增按角色邀请、临时密码签发及已禁用账号重新启用功能。

---

## [0.4.4] - 2026-12-29

### Added
- **AI Endpoint Lifecycle Management**: Added support for editing and deleting configured AI model endpoints.

### Changed
- **Outbound Allowlist UX**: Streamlined outbound target allowlist management in System Settings.

> **简体中文摘要**：支持编辑和删除已配置的 AI 模型端点，并优化系统设置中的出站白名单配置体验。

---

## [0.4.3] - 2026-12-28

### Fixed
- **AI Outbound Auto-Approval & Diagnostics**: Automatically approved outbound targets for configured AI model endpoints and improved outbound network error diagnostics.
- **Root Admin Authorization**: Granted `root_admin` highest-level permissions consistently across workspace authorization paths.

> **简体中文摘要**：自动放行已配置 AI 模型端点的出站目标并优化出站错误诊断信息，同时确保 `root_admin` 在全局权限校验中拥有最高权限。

---

## [0.4.2] - 2026-12-27

### Fixed
- **Inline Grid Editing & Toolbar Polish**: Hardened inline cell editing, summary row toggling, IME composition handling, and keyboard navigation flow in structured tables.

> **简体中文摘要**：加固结构化数据表行内编辑、汇总栏切换、中文输入法（IME）合成与键盘导航体验，并打磨工具栏细节。

---

## [0.4.1] - 2026-12-26

### Added
- **Minimalist Excel-Style Inline Entry**: Simplified the structured table toolbar and introduced Excel-style inline quick-add and 1-click cell editing.

> **简体中文摘要**：精简结构化数据表工具栏，新增类 Excel 风格的行内快速录入与单击即编辑体验。

---

## [0.4.0] - 2026-12-25

Full-stack security, performance, editor, and DevOps audit remediation release.

### Security
- Hardened `master.key` / `backup.key` dual-key physical isolation, global `/mcp` and `/oauth` gates, ETag/304 conditional caching, OAuth 2.1 / SSRF / SMTP TLS enforcement, authorization boundaries, MCP tool checks, and test-hook lockdown.

### Added
- **Editable ProseMirror Docs & Local Drafts**: Block-level editable documents with local offline draft recovery, workbook Web Worker calculation fixes, virtual grid performance optimizations, and tasks i18n coverage.
- **Reactive Web Shell & SMTP Settings**: Reactive SPA router, search deep-links, 60fps Liquid Glass Web Worker, SSE exponential backoff, i18n/a11y improvements, and encrypted SMTP configuration UI.
- **Data & Performance Core**: Extracted shared Rust/WASM domain formula engine, pure-Rust PDF font subsetting, WASM FFI safety hardening, 100k-row SQLite pushdown queries, and streaming v2 offline backups.

### Changed
- **Packaging, Build & CI Overhaul**: De-tracked generated `embedded/` and `.wasm` assets via `app/crates/nookrel-web/build.rs`, consolidated `182` Rust test binaries into `2` workspace binaries, removed dead crates, reconciled cross-module third-party licenses, and hardened isolated Playwright E2E and Docker builds.

> **简体中文摘要**：全栈安全与性能审计修复大版本：完成双密钥物理隔离、`/mcp` 与 `/oauth` 全局门禁、OAuth/SSRF/SMTP TLS 与权限边界加固；落地纯 Rust PDF 字体子集嵌入、WASM FFI 安全与 10 万行 SQLite 查询下推、流式 v2 备份；升级 ProseMirror 可编辑文档与本地草稿、60fps Liquid Glass Worker、SSE 退避重连及加密 SMTP 设置；通过 `build.rs` 去追踪生成产物并将 Rust 测试二进制从 182 个收敛为 2 个。

---

## [0.3.0] - 2026-12-24

### Changed
- **Simplified Workspace UX**: Streamlined Tower-style Docs, Tables, and Tasks workflows wrapped in refined iOS 26 Liquid Glass panels.

> **简体中文摘要**：精简类 Tower 风格的文档、表格与任务核心交互流程，并全面采用 iOS 26 Liquid Glass 面板布局。

---

## [0.2.1] - 2026-12-22

### Added
- **Brand Identity & Web Metadata**: Added Nookrel brand logo, favicons, Open Graph social preview card, PWA web manifest, and public Live Demo documentation.

### Changed
- Pinned default container image tag in `docker-compose.yml` to `latest`.

> **简体中文摘要**：新增品牌 Logo、Favicon 图标、Open Graph 社交预览卡片、PWA 清单与公开在线演示文档，并将默认容器镜像标签固定为 `latest`。

---

## [0.2.0] - 2026-12-22

### Changed
- **iOS 26 Liquid Glass UI Refactor**: Rebuilt the frontend visual system with Midnight Glass (dark) and Pearl Frost (light) dual themes, modal creation dialogs, and dark-mode polish.

> **简体中文摘要**：重构前端视觉系统为 iOS 26 Liquid Glass 风格，支持深浅双主题（Midnight Glass / Pearl Frost）、弹窗式快速创建与暗色模式细节打磨。

---

## [0.1.1] - 2026-12-21

### Removed
- Removed the optional migration connector and scrubbed legacy brand copy across the repository.

> **简体中文摘要**：移除可选迁移连接器并全面清理历史遗留品牌文案。

---

## [0.1.0] - 2026-12-21

### Added
- **Initial Open-Source Release (GNU AGPL-3.0-only)**: Self-hosted single-process Rust + Svelte 5 + SQLite (WAL + FTS5) project workspace featuring Projects & Tasks, Docs & Files, Dual-Mode Structured Tables & WASM Workbooks, Built-in AI & 81 Remote MCP Tools, bilingual `zh-CN` / `en` UI, complete delivery documentation, CI/Release pipelines (`amd64` / `arm64` native binaries & Docker images), and `Dockerfile.source` packaging fixes.

> **简体中文摘要**：Nookrel 首个开源版本（GNU AGPL-3.0-only）：单进程 Rust + Svelte 5 + SQLite WAL/FTS5 自托管项目协作工作区，涵盖项目任务、文档文件、双模式数据表与 WASM 工作簿、内置 AI 与 81 个远程 MCP 工具、中英双语界面、完整交付手册及多架构 CI/Docker/systemd 发布链路。

---

[Unreleased]: https://github.com/ksahdsambn/Nookrel/compare/v0.4.10...HEAD
[0.4.10]: https://github.com/ksahdsambn/Nookrel/compare/v0.4.9...v0.4.10
[0.4.9]: https://github.com/ksahdsambn/Nookrel/compare/v0.4.8...v0.4.9
[0.4.8]: https://github.com/ksahdsambn/Nookrel/compare/v0.4.7...v0.4.8
[0.4.7]: https://github.com/ksahdsambn/Nookrel/compare/v0.4.6...v0.4.7
[0.4.6]: https://github.com/ksahdsambn/Nookrel/compare/v0.4.5...v0.4.6
[0.4.5]: https://github.com/ksahdsambn/Nookrel/compare/v0.4.4...v0.4.5
[0.4.4]: https://github.com/ksahdsambn/Nookrel/compare/v0.4.3...v0.4.4
[0.4.3]: https://github.com/ksahdsambn/Nookrel/compare/v0.4.2...v0.4.3
[0.4.2]: https://github.com/ksahdsambn/Nookrel/compare/v0.4.1...v0.4.2
[0.4.1]: https://github.com/ksahdsambn/Nookrel/compare/v0.4.0...v0.4.1
[0.4.0]: https://github.com/ksahdsambn/Nookrel/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/ksahdsambn/Nookrel/compare/v0.2.1...v0.3.0
[0.2.1]: https://github.com/ksahdsambn/Nookrel/compare/v0.2.0...v0.2.1
[0.2.0]: https://github.com/ksahdsambn/Nookrel/compare/v0.1.1...v0.2.0
[0.1.1]: https://github.com/ksahdsambn/Nookrel/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/ksahdsambn/Nookrel/releases/tag/v0.1.0

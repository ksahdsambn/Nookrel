# Nookrel 端到端验收矩阵与回归套件目录（`v0.3.0` / PRD §15.3#4a）

本目录记录 Nookrel（`v0.3.0`）按 PRD 第 14 节与第 15.3 节要求覆盖的 **28 项端到端验收场景（`A01–A28`）**、跨通道连续综合验证流程与四组合部署验证清单，并映射至随仓可执行的统一 Rust 集成测试与 Playwright E2E 自动化回归套件。

---

## 1. 随仓自动化回归体系总览

Nookrel 全部验收场景均固化为随仓可重复执行的自动化测试与门禁脚本（由 [.github/workflows/ci-and-release.yml](../../../../.github/workflows/ci-and-release.yml) 持续执行）：

| 验证层级 | 随仓入口 | 覆盖说明 |
| --- | --- | --- |
| 适配器与领域层集成套件 | `app/crates/nookrel-adapters/tests/integration.rs`（`suites/*`） | SQLite WAL/FTS5、启动守卫、Argon2id、双密钥信封加密、RBAC、10 万行索引下推、流式离线备份、PDF 字形子集嵌入、MCP/OAuth/Webhook 核心 |
| Web / REST / MCP 全栈 HTTP 套件 | `app/crates/nookrel-web/tests/integration.rs`（`suites/*`） | 单端口 Axum 路由、全局写冻结/只读/降级门控、SSE 通知、OpenAPI 3.1 1:1 契约、跨通道权限与安全隔离审计 |
| 前端单测与双语门禁 | `app/web/src/**/*.test.ts` + `scripts/check-i18n.mjs` | 响应式状态、派生格式、双语核心与按需模块词典 100% 键与占位符对齐 |
| 真实浏览器 + 无障碍 E2E 套件 | `app/web/e2e/*.spec.ts`（`playwright.config.ts`） | 自动拉起隔离 `nookrel` 实例，覆盖桌面与 `390x844` 移动视口、双语实时切换、输入法保护与 `axe-core` 零无障碍违规 |
| 第三方许可合规门禁 | `scripts/check-licenses.mjs` | 核验 `Cargo.lock`、`package-lock.json` 与随仓归属（`liquid-glass-js`、`GNU Unifont`）100% 兼容 `AGPL-3.0-only` |

---

## 2. 28 项端到端验收场景对照表（`A01–A28`）

### 2.1 核心业务、协同、工作簿与灾备验收（`A01–A21`）

| 验收项 | 覆盖主题 | 对应随仓回归套件 |
| --- | --- | --- |
| `A01` | 免邮件初始化、双标识登录、反代真实 IP 限流与密码重置 | `t015_bootstrap_root_team`、`t016_login_auth`、`t019_recovery_and_mail`、`e2e/t030-auth.spec.ts` |
| `A02` | 双私有项目权限与网页/接口 Agent 越权零泄露 | `t021_rbac_policy`、`t034_projects_rbac`、`t152_cross_channel_security_audit` |
| `A03` | 项目主页布局、双表视图固定、模板复制与归档恢复 | `t036_project_home`、`t037_project_lifecycle`、`t106_templates_project_copy`、`e2e/t106-templates-copy.spec.ts` |
| `A04` | 跨时区重复任务、清单/看板/日历三视图一致与进度复算 | `t038_tasks_core`–`t045_progress_metrics`、`e2e/t038-tasks-core.spec.ts`–`e2e/t042-task-recurrence.spec.ts` |
| `A05` | 可编辑块级文档、Markdown/DOCX 往返、本地离线草稿恢复与子集字体嵌入 PDF 导出 | `t054_documents_core`–`t058_doc_pdf_typeset`、`e2e/t029-drafts.spec.ts`、`e2e/t058-doc-pdf.spec.ts` |
| `A06` | 矩阵粘贴预检（重复/非法/只读/越界）、在线修正提交与批次撤销/重做 | `t066_grid_batch_clipboard`、`e2e/t066-grid-clipboard-undo.spec.ts` |
| `A07` | 同表五种视图（网格/看板/日历/画廊/表单）、个人筛选隔离与看板拖拽更新 | `t069_filter_sort_group`–`t074_gallery_form_views`、`e2e/t071-saved-views.spec.ts`–`e2e/t074-gallery-form-views.spec.ts` |
| `A08` | 双向跨表关联、改名转移、软删恢复、循环公式检测与精确十进制币种聚合 | `t075_cross_table_relations`–`t079_recalc_seq_recovery_deps` |
| `A09` | AI 生成表结构、公式与自动填充（预览先于写入、幂等提交、人工修改保护） | `t118_ai_change_plans_preview_conflict_recalc`、`t124_ai_table_blueprints`–`t126_ai_autofill` |
| `A10` | 同一 XLSX 原件存档、导入结构化表、编辑工作簿与导出往返校验 | `t095_workbook_xlsx_inspect`、`t096_workbook_xlsx_roundtrip`、`t098_exchange_paths_authz`–`t102_export_and_permission_linkage` |
| `A11` | 同源 Rust/WASM 复杂公式、样式、范围保护、图表、透视表与不支持对象报告 | `t082_workbooks_core`–`t093_workbook_print_refs`、`e2e/t082-workbooks-core.spec.ts`–`e2e/t096-workbook-xlsx-roundtrip.spec.ts` |
| `A12` | 大文件分片断点续传、UTF-8 中文文件名下载、安全预览与撤权后阻断获取 | `t049_immutable_file_store`–`t053_safe_previews`、`t160_v5_utf8_file_download_regression` |
| `A13` | 多自有模型路由、SSRF IP 绑定防护、超时/配额降级（常规办公不受影响） | `t110_ai_models_outbound_credentials`–`t112_ai_streaming_runtime_backpressure_metering` |
| `A14` | AI 从业务数据生成报告与任务，来源变更使旧计划失效并重算复核 | `t122_ai_project_planning`、`t128_ai_insights`、`t160_v6_ai_report_repreview_regression` |
| `A15` | Web、REST、MCP 令牌及 OAuth 2.1 + PKCE 接入、严格回调校验与紧急吊销 | `t129_rest_gateway`、`t135_mcp_streamable_http`、`t136_mcp_oauth21`、`t138_audit_hardening` |
| `A16` | Agent 任务派发、并发认领、续租过期回收、退回修订与交付物审核 | `t139_agent_api_mgmt`–`t142_agent_delivery_http`、`e2e/t140-agent-dispatch.spec.ts`–`e2e/t142-agent-delivery-review.spec.ts` |
| `A17` | 外部 Agent 通过 REST/MCP 读写任务、数据表与工作簿（领域规则与通知一致） | `t131_rest_tasks_comments_docs`–`t133_rest_workbooks`、`t137_mcp_rest_parity_collab`、`t138_mcp_rest_parity_data_exec` |
| `A18` | 多人/Agent 单写编辑租约争用、心跳续期、超时回收与本地草稿恢复 | `t026_single_edit_lock`、`t060_table_leases_batch`、`e2e/t060-table-leases.spec.ts` |
| `A19` | 出站/入站 Webhook HMAC-SHA256 签名、防重放、退避重试与死信重发 | `t143_webhooks_adapter`、`t143_webhooks_http`、`e2e/t143-webhooks.spec.ts` |
| `A20` | CSV/XLSX 流式预演导入、幂等发布、局部失败重试与整批回滚 | `t094_workbook_csv`、`t099_import_infer_mapping`–`t101_import_publish_retry_rollback` |
| `A21` | 项目软删恢复、整包导出校验、流式离线备份与隔离全站灾备恢复 | `t147_recycle_export_import_http`–`t150_gc_and_migration_http`、`e2e/t149-backup-restore.spec.ts` |

### 2.2 质量、双语、低配、安全与边界验收（`A22–A28`）

| 验收项 | 覆盖主题 | 对应随仓回归套件 |
| --- | --- | --- |
| `A22` | 跨浏览器双语无障碍、10 万行含空值索引排序分页、低内存水位保护与 8 类故障处置 | `t151_runtime_status_alerts_http`、`t156_scale_100k_perf`、`t157_backup_limits_idle`、`e2e/t153-bilingual-browsers-a11y.spec.ts` |
| `A23` | 零模型/零邮件纯离线常规办公 + 外部 Agent 独立接入 | `t129_rest_gateway`、`t135_mcp_streamable_http` |
| `A24` | 团队建项权与项目访问权分离（内置 AI 与外部 Agent 权限上限对齐） | `t122_ai_project_planning`、`t136_mcp_oauth21`、`t138_audit_hardening` |
| `A25` | 预授权单次/累计限额自动执行、超额阻断、拒绝零写入与审计留痕 | `t119_ai_approvals`、`t120_ai_policy_preauth`、`t138_audit_hardening` |
| `A26` | 敏感列脱敏保护与撤权后分片上传/历史版本下载即时阻断 | `t064_table_constraints_deps_sensitive`、`t102_export_and_permission_linkage`、`t152_cross_channel_security_audit` |
| `A27` | 灾备恢复自动推进 `auth_generation` 作废旧会话、暂停外发规则并支持全文索引重建 | `t104_search_authz_revocation`、`t149_site_restore_http` |
| `A28` | 顶层任务进度率精确聚合与已取消/子任务排除项隔离 | `t045_progress_metrics`、`e2e/t045-progress.spec.ts` |

---

## 3. 四组合干净复装核对清单

在发布或自建新版本时，可按 [01-artifacts-and-manifests.md](../01-artifacts-and-manifests.md) 与 [02-deployment-and-operations.md](../02-deployment-and-operations.md) 逐项核对：

- [x] `native-amd64`、`native-arm64`、`container-amd64`、`container-arm64` 四组合均不包含任何默认密钥或编译工具。
- [x] `./scripts/init-instance.sh` 在 `root` 与普通用户下均正确生成 `0600` `master.key`、`backup.key` 并对齐容器 `NOOKREL_UID:NOOKREL_GID`。
- [x] 容器重启后历史在线备份与流式离线归档 100% 可校验并完成隔离恢复演练。
- [x] 整站恢复与整卷迁移写冻结期间，`/api/v1/*`、`/mcp` 与 `/oauth/*` 写请求统一受控拦截。

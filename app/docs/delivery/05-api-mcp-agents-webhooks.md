# 05 — REST API v1、MCP 协议、授权吊销、Agent 派发与 Webhook 集成指南

> 本手册是 Nookrel 交付文档（[交付总索引](./README.md)）的开放接口与外部集成技术规范，对应 PRD §11 与 §15.3，全部路由、工具名、头字段与安全规则均核验自真实源码。

---

## 1. 外部 Agent REST API v1 规范

### 1.1 协议基线与发现入口

- **OpenAPI 3.1.0 机器可读契约**：`GET /api/v1/openapi.json`（[rest_ext_api.rs](../../crates/nookrel-web/src/rest_ext_api.rs)）
- **版本与协议前缀**：所有外部接口统一挂载于 `/api/v1/ext/**`（单端口共存，无第二监听端口），共计 **74 条**外部路由分布于：
  - 核心/项目/任务/文档/搜索/Agent 派发：[rest_ext_api.rs](../../crates/nookrel-web/src/rest_ext_api.rs)（35 条）
  - 结构化数据表：[rest_ext_tables_api.rs](../../crates/nookrel-web/src/rest_ext_tables_api.rs)（13 条）
  - 工作簿：[rest_ext_workbooks_api.rs](../../crates/nookrel-web/src/rest_ext_workbooks_api.rs)（11 条）
  - 文件与执行审批：[rest_ext_files_exec_api.rs](../../crates/nookrel-web/src/rest_ext_files_exec_api.rs)（15 条）
- **请求头与响应约定**：
  - 认证：`Authorization: Bearer <token>`（REST API Key `nka_rest_*` 或 OAuth 2.1 Access Token）
  - 幂等性：写接口支持 `Idempotency-Key` 请求头，相同键+载荷返回确定性缓存响应，不同载荷返回 `409 IDEMPOTENCY_CONFLICT`
  - 乐观锁：更新/完成/局部编辑携带 `expected_version`，过期版本返回 `409 VERSION_CONFLICT` + `current_version`（零覆盖）
  - 游标分页：列表接口采用稳定 `cursor` + `limit` 分页（返回 `next_cursor`），无偏移漂移
  - 语言协商：`Accept-Language: zh-CN` 或 `en`，错误响应包含 `{ code, message_id, message, request_id }`
- **限流与配额**：默认每 Agent 每 `60s` 最多 `60` 次请求（`RateLimitConfig`，并支持单 Agent `quota_rpm` / `quota_daily_calls`），超限返回 `429 RATE_LIMITED` + `Retry-After`。
- **核心写入审批规则**：
  - 外部写入（如创建/修改任务、局部编辑文档、批量改写数据表）强制要求有效人类 `approval_uid`（单次消费、未过期、人类签发）**或**匹配作用域与通道的低风险预授权 `ai_pre_authorizations`（按最小权限精确匹配动作名，自动兼容 `task_create` <-> `task.create` 规范化，绝不越权放大）。
  - 缺少有效审批返回 `403 APPROVAL_REQUIRED` 且零写入；越权项目返回 `404 NOT_FOUND` 零泄露。

---

## 2. 远程 MCP（Streamable HTTP）与 7 组工具目录

Nookrel 架构锁定（[app/docs/architecture/mcp.json](../architecture/mcp.json)）：

- **SDK 与协议**：`rmcp =3.13.0`（`transport-streamable-http-server` / `transport-streamable-http-client`），支持 MCP 协议版本 `2026-07-28`、`2025-11-25`、`2025-06-18`、`2025-03-26`、`2024-11-05`。
- **单端口挂载**：挂载于同一 HTTP/HTTPS 端口的 `/mcp`（[mcp_api.rs](../../crates/nookrel-web/src/mcp_api.rs)），支持 `POST /mcp` JSON-RPC 与 `GET /mcp` SSE 流式事件及取消令牌 (`McpCancelToken`)。
- **鉴权模式**：同时支持独立 MCP Bearer Token（`nka_mcp_*`）与 **OAuth 2.1 + PKCE `S256` 资源服务器模式**（RFC 9728 受保护资源元数据 `/.well-known/oauth-protected-resource` 与授权服务器元数据 `/.well-known/oauth-authorization-server`）。
- **工具目录总览**：全量 **81 个** `nookrel.*` 工具（**75 个** PRD §11.2 业务工具覆盖全部 7 大功能组 + **6 个** 只读诊断探针 `nookrel.diag.*`），按当前调用者项目授权动态裁剪 `tools/list`：

| PRD §11.2 工具组 | 数量 | 工具列表（实际注册名） |
| --- | --- | --- |
| 1. 项目与检索 (`projects`, `search`) | 8 | `nookrel.projects.{list,get,request_create,progress,activity}`, `nookrel.projects.members.{list_changes,request_change}`, `nookrel.search.query` |
| 2. 任务、评论与 Agent 派发交付 (`tasks`, `agent`) | 15 | `nookrel.tasks.{list,get,create,update,complete}`, `nookrel.tasks.comments.{list,create}`, `nookrel.agent.tasks.{poll,claim,renew,progress,block,pause_approval,deliver,deliveries.list}` |
| 3. 文档 (`docs`) | 7 | `nookrel.docs.{list,get,read_blocks,create,diff_preview,local_edit,versions}` |
| 4. 结构化数据表 (`tables`) | 15 | `nookrel.tables.{list,create,export,schema.get,fields.create,fields.update,formulas.set,formulas.validate,relations.create,views.list,views.create,records.query,records.batch,records.aggregate,autofill.run}` |
| 5. 工作簿 (`workbooks`) | 14 | `nookrel.workbooks.{list,create,export,recalc,verify,sheets.list,sheets.create,ranges.read,ranges.write,ranges.append,ranges.format,ranges.formula,versions.list,versions.save}` |
| 6. 文件 (`files`) | 7 | `nookrel.files.{list,versions,parse_status,download,upload.create,upload.chunk,upload.complete}` |
| 7. 执行计划、审批与恢复 (`plans`, `approvals`, `runs`, `resources`, `result_refs`) | 9 | `nookrel.plans.{create,submit}`, `nookrel.approvals.get`, `nookrel.runs.{get,cancel,retry,request_restore}`, `nookrel.resources.versions`, `nookrel.result_refs.get` |
| 附加：只读诊断探针 (`diag`) | 6 | `nookrel.diag.{projects_scope,progress_probe,tasks_probe,tables_probe,workbooks_probe,files_probe}` |

---

## 3. 授权、凭据隔离与紧急吊销指南

Nookrel 严格执行**三通道凭据隔离**（Web 会话 Cookie / REST API Key / MCP Bearer & OAuth 2.1 Token 不可混用，见 [credentials.rs](../../crates/nookrel-adapters/src/credentials.rs) 与 [oauth_service.rs](../../crates/nookrel-adapters/src/oauth_service.rs)）：

1. **一次性明文展示 + 哈希落库**：
   - REST Key (`nka_rest_*`) 与 MCP Token (`nka_mcp_*`) 仅在签发响应中返回一次明文，数据库仅存 `token_hash`（SHA-256）与非敏感 `token_fingerprint`，日志与审计链路自动脱敏，零明文留存。
2. **OAuth 2.1 + PKCE (`S256`) 安全约束**：
   - 仅允许 `https://` 或环回 `http://127.0.0.1` / `http://localhost` 回调 URI，授权与换码均执行**精确字节匹配**（零前缀匹配/开放重定向）。
   - 强制校验 PKCE `S256`、受众 (`resource_audience`) 与授权人类实时的项目权限上限（人类被降权或禁用后，委托 Token 立即失去对应写权限，见 T136 / T152 实测）。
3. **凭据轮换与紧急吊销（秒级生效）**：
   - **单凭据吊销/轮换**：通过管理员或 Agent 管理 API 吊销指定 `token_uid` 并签发新凭据，旧凭据立即返回 `401`。
   - **Agent 紧急吊销 (`POST /api/v1/agents/{agent_uid}/emergency-revoke`)**：单事务同时吊销该 Agent 全部 REST Key、MCP Token、OAuth 委托/令牌、Web 会话并强制中止/取消进行中的派发任务，写入追加式 `revocation_log` 与 `audit_logs`。
   - **全局全站恢复吊销**：全站恢复时自动递增 `auth_generation` 并一键作废所有历史会话、邀请、重置链接、API Key 与 OAuth 令牌（详见 [06 — 监控与故障手册](./06-monitoring-and-fault-runbook.md) 场景 7）。

---

## 4. Agent 任务派发、租约与交付验收生命周期

Agent 任务协作（[agent_dispatch.rs](../../crates/nookrel-adapters/src/agent_dispatch.rs)）在 REST 与 MCP 两条通道上完全对等：

```
pending -> claimed (租约开始) -> running / in_progress
                                    ├── blocked (汇报阻塞原因)
                                    ├── waiting_approval (暂停等待人类审批)
                                    └── pending_review (提交交付物 + 服务端回读校验)
                                           ├── approved -> completed (或受控 allow_auto_complete)
                                           └── returned (退回修订，保留历史版本与审阅意见，不回滚已提交文档)
```

关键不变式（T140–T142 实测）：
- **原子认领与续租**：并发 REST/MCP `claim` 竞争仅允许一方成功；超期未 `renew` 的租约由系统安全回收重新派发；一旦进入 `pending_review`，任务保持 `in_progress` 且免疫租约过期重派。
- **禁止绕过交付流程**：Agent 直接调用 `POST .../tasks/{task_uid}/complete` 关闭指派给 Agent 的任务将被硬拦截（`409 AGENT_TASK_REQUIRES_DELIVERY_FLOW`）。
- **禁止自审与接管保护**：Agent 不可审批自己的交付物；若原派发人降权或离职，项目管理员可在「我自己」工作台实时接管审阅。
- **独立活动归因**：所有任务/文档/数据表写入在动态流与审计日志中独立记录操作主体（`human` / `agent`）与通道（`web` / `rest` / `mcp` / `automation`）。

---

## 5. Webhook 签名、防重放、重试与入站事件规范

实现于 [webhooks.rs](../../crates/nookrel-adapters/src/webhooks.rs) 与 [webhook_api.rs](../../crates/nookrel-web/src/webhook_api.rs)：

### 5.1 出站签名与防重放校验

每次出站投递携带以下标准请求头：
- `X-Nookrel-Event-Id`：全局唯一事件 ID（用于接收方幂等去重）
- `X-Nookrel-Timestamp`：UTC Unix 秒级时间戳（建议接收方拒绝超过 `±300s` 窗口的陈旧请求以防重放）
- `X-Nookrel-Signature`：`v1=<hex(HMAC-SHA256(secret, "{timestamp}.{event_id}.{raw_body}"))>`

出站安全与可靠性：
- **默认拒绝 SSRF**：默认拦截回环 (`127.0.0.1`、`::1`)、私网 RFC1918 与云元数据 IP (`169.254.169.254` 等)，并对每一次 HTTP 重定向跳逐跳复检目标地址（仅在管理员显式配置 `allow_approved_private=true` 时允许批准的内网接收端）。
- **指数退避重试与死信队列**：投递失败自动按指数退避重试，超出重试上限转入死信状态并支持管理后台排查与手动重发（`manual_resend`），绝不泄露签名密钥或敏感列数据。
- **恢复期出站暂停**：全站恢复后所有 Webhook 订阅与自动化规则自动进入暂停态，需根管理员确认后再恢复（T149）。

### 5.2 入站事件接收

- 创建入站源后生成专用回调地址 `/api/v1/webhooks/inbound/{source_uid}` 与独立验签密钥，校验签名与 `X-Nookrel-Event-Id` 幂等去重后，按项目自动化规则触发受控动作并记入审计日志。

---

## 6. 开放集成与跨渠道验收证据索引

| 任务 | 验收主题 | 归档证据路径 |
| --- | --- | --- |
| T129–T134 | REST API v1 网关、OpenAPI 3.1、任务/文档/数据表/工作簿/文件/执行审批全套接口 | [T129](../../../evidence/baseline-2026-12-13/T129/attempt-1/) – [T134](../../../evidence/baseline-2026-12-13/T134/attempt-1/) |
| T135–T138 | MCP Streamable HTTP 远端接入、OAuth 2.1 + PKCE、7 组 REST/MCP 对等与安全加固 | [T135](../../../evidence/baseline-2026-12-13/T135/attempt-1/)、[T136](../../../evidence/baseline-2026-12-13/T136/attempt-1/)、[T138](../../../evidence/baseline-2026-12-13/T138/attempt-1/) |
| T139–T142 | Agent 向导、凭据隔离、任务派发/认领/续租、生命周期控制与交付审阅闭环 | [T139](../../../evidence/baseline-2026-12-13/T139/attempt-1/) – [T142](../../../evidence/baseline-2026-12-13/T142/attempt-1/) |
| T143–T146 | Webhook 签名/重试/入站、项目自动化、项目模板与交接副本 | [T143](../../../evidence/baseline-2026-12-13/T143/attempt-1/) – [T146](../../../evidence/baseline-2026-12-13/T146/attempt-1/) |
| T152 | 跨渠道权限隔离、敏感列防泄露、凭据吊销即时生效专项安全审计 | [T152 证据](../../../evidence/baseline-2026-12-13/T152/attempt-1/) |

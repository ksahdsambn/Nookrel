# 06. 运行监控、分级告警与 8 类故障处置手册（PRD §13.4#13 / §14.3#3–#5）

本手册定义 Nookrel 的全部运行监控指标、7 类存储分类计量、分级容量与降级告警机制，以及 PRD 第 14.3 节规定的 **8 类核心故障**标准处置流程（每类均明确**负责人、症状、处置方式、恢复验证**）。

## 1. 监控、日志与审计查询入口（仅根管理员可见）

| 能力 | API 接口 | 说明 |
| --- | --- | --- |
| 运行状态总览（12 项指标 + 7 类存储 + 活动告警） | `GET /api/v1/admin/status` | 返回 `RuntimeStatusResponseDto` |
| 非关键计算降级保护开关 | `POST /api/v1/admin/status/degraded-mode` | 请求体 `{"active": true/false, "reason": "..."}`；暂停重计算但保持普通读写与恢复可用 |
| 告警确认 | `POST /api/v1/admin/alerts/{alert_id}/ack` | 确认已知告警并留存审计记录 |
| 自动脱敏运行日志环查询 | `GET /api/v1/admin/logs` | 支持按 `request_id`、`level`、`component` 定位；全部凭据自动脱敏为 `[REDACTED]` |
| 多维安全审计查询 | `GET /api/v1/admin/audit` | 仅追加、不可被业务日志轮转覆盖，支持按操作者、动作、项目、目标与 `request_id` 检索 |
| 服务存活与就绪探针 | `GET /health/live`、`GET /health/ready` | 无需认证，仅供容器/负载探针判断进程与数据库连接池状态 |

---

## 2. 12 项运行监控指标（PRD §14.3#3a）

`GET /api/v1/admin/status` 完整覆盖 PRD 规定的全部 12 项运行指标：

| 序号 | 监控项 | JSON 字段路径 | 关注阈值与用途 |
| --- | --- | --- | --- |
| 1 | 接口响应时延 | `http_latency_ms.{p50, p95, max, sample_count}` | 常规交互 P95 监控 |
| 2 | 接口错误率 | `error_rate.{total_requests, error_5xx_count, error_4xx_count, rate_pct}` | 触发 `HIGH_ERROR_RATE` 告警 |
| 3 | 保存冲突次数 | `save_conflicts.{count, last_conflict_at_ms}` | 乐观并发冲突突增触发 `SAVE_CONFLICTS` |
| 4 | 后台任务积压 | `queue_backlog.{pending_count, running_count, dead_letter_count, oldest_pending_age_secs}` | 触发 `QUEUE_BACKLOG` 告警 |
| 5 | 模型调用费用 | `model_usage.{total_cost_cents, call_count}` | 按运行计量外部模型费用 |
| 6 | 模型调用失败数 | `model_usage.{failure_count, last_failure_at_ms}` | 触发 `MODEL_FAILURES` 告警 |
| 7 | 进程内存占用 | `process_memory.{rss_bytes, rss_mib, cgroup_limit_bytes}` | 内存承压时触发 `MEMORY_PRESSURE_PAUSED` |
| 8 | SQLite 锁等待 | `sqlite_lock_waits.{busy_wait_count, max_wait_ms}` | 触发 `SQLITE_LOCK_WAITS` 告警 |
| 9 | WAL 日志体积 | `sqlite_lock_waits.{wal_size_bytes, wal_size_mib}` | 结合空闲检查点监控 WAL 膨胀 |
| 10 | 本地卷剩余容量 | `storage.{total_used_bytes, effective_capacity_bytes, usage_pct, reserve_bytes}` | 实际卷容量与 `NOOKREL_STORAGE_QUOTA_BYTES` 取更紧者 |
| 11 | 文档/表格渲染耗时 | `render_duration_ms.{last_ms, p95_ms, count}` | 触发 `RENDER_SLOW` 告警 |
| 12 | 备份新鲜度 | `backup_freshness.{latest_published_id, age_secs, sla_max_secs, stale, healthy}` | 超过 SLA 触发 `BACKUP_STALE` |

---

## 3. 7 类存储分类计量与分级容量告警（PRD §13.4#13a / §14.3#3b）

### 3.1 7 类独立存储计量字段（`storage.*`）

| 序号 | 分类 | JSON 字段 | 对应内容 |
| --- | --- | --- | --- |
| 1 | 主库 | `storage.main_db_bytes` | `nookrel.db` 主数据库 |
| 2 | WAL 日志 | `storage.wal_logs_bytes` | `nookrel.db-wal` / `-shm` 与旋转日志 |
| 3 | 全文索引 | `storage.fts_index_bytes` | SQLite FTS5 搜索索引占用 |
| 4 | 安全审计 | `storage.audit_bytes` | 只追加安全审计表占用 |
| 5 | 附件与私密文件 | `storage.attachments_bytes` | `state/files_private/blobs/` 内容寻址对象 |
| 6 | 暂存与上传分片 | `storage.staging_bytes` | 分片上传暂存、导出与重算临时文件 |
| 7 | 本地备份 | `storage.backups_bytes` | `NOOKREL_BACKUP_DIR` 加密备份占用 |

### 3.2 分级容量保护与告警代码

有效容量取 **`min(实际文件系统可用上限, NOOKREL_STORAGE_QUOTA_BYTES)`**，且始终保留 `storage.reserve_bytes > 0` 给小事务、WAL 检查点与恢复操作：

| 使用率 / 状态 | 告警代码 | 系统自动行为 |
| --- | --- | --- |
| `>= 75%`（`warning_threshold_pct`） | `STORAGE_WARNING_75` | 发出预警，提醒清理过期暂存/备份或扩容 |
| `>= 90%`（`critical_threshold_pct`） | `STORAGE_CRITICAL_90` | 设置 `storage.heavy_jobs_paused = true`，自动暂停新增大文件上传、导入、导出、备份等重作业；常规小事务、删除、GC 与恢复仍可用 |
| 预估写入将突破余量 | `STORAGE_PROJECTED_OVERFLOW` | 预先拒绝将耗尽恢复余量的大写入请求 |
| 卷空间耗尽 | `STORAGE_SAFE_READ_ONLY` | 设置 `storage.readonly_enforced = true`，进入安全只读保护（仅允许管理员删除/GC/恢复与只读查询） |
| 非关键计算承压 | `DEGRADED_COMPUTE_ACTIVE` / `MEMORY_PRESSURE_PAUSED` / `COMPUTE_DEGRADED_STORAGE_PROTECTED` | 限制后台非关键重算，确保 `degraded_compute.normal_rw_available = true` 且 `restore_available = true` |

---

## 4. PRD §14.3 全部 8 类故障标准处置手册（`R14/14.3#5a`）

以下 8 类故障逐一给出标准值守处置流程，所有操作均可在免邮件模式下独立完成。

---

### 故障 1：登录异常（Login Anomaly）

- **负责人**：根管理员 / 安全值守负责人
- **症状**：
  - 正常用户或管理员登录持续返回 `401` 或触发限流返回 `429 Too Many Requests`（连续错误尝试达到阈值）；
  - 账户被误禁用或遗忘密码，且站点未配置外部 SMTP 邮件；
  - 安全审计日志（`GET /api/v1/admin/audit`）出现短时间高频 `auth.login` 失败记录或异常来源 IP。
- **处置方式**：
  1. 根管理员通过 `GET /api/v1/admin/audit` 与 `GET /api/v1/admin/logs` 检索失败登录的 `request_id`、账户与来源，判断是否遭遇暴力破解或反向代理 IP 配置错误（核对 `NOOKREL_TRUSTED_PROXIES`）。
  2. 若属普通成员遗忘密码或被锁定，使用根管理员免邮件重置流程：调用 `POST /api/v1/auth/admin/temp-password` 生成一次性临时密码并安全转交用户，误禁用账号可调用 `POST /api/v1/admin/members/enable` 重新启用；需永久移除成员时调用 `POST /api/v1/admin/members/delete`（其未完成任务、Agent、自动化与待审交付会原子移交给执行删除的根管理员，用户名与邮箱随即释放）；若确认账户遭撞库，调用 `POST /api/v1/auth/logout-all` 强制失效其全部旧会话。
  3. 注意：系统内置最后一名有效根管理员保护，防止误将唯一管理员禁用导致团队锁死；若唯一根管理员本人失密，使用本机受控恢复入口 `POST /api/v1/local/owner-recover`（或由主机 root 执行本地恢复流程）重设密码。
- **恢复验证**：
  - 使用新凭据调用 `POST /api/v1/auth/login` 返回 `200`；
  - 失效的旧会话访问 `GET /api/v1/auth/sessions` 返回 `401`；
  - `GET /api/v1/admin/audit` 完整记录本次重置与会话失效事件且无明文密码泄露。

---

### 故障 2：模型不可用（Model Unavailable）

- **负责人**：AI 与应用运维负责人（根管理员）
- **症状**：
  - AI 助手、自动摘要或智能生成请求超时或返回上游错误；
  - `GET /api/v1/admin/status` 中 `model_usage.failure_count` 持续递增并出现 `MODEL_FAILURES` 告警；
  - 外部模型供应商服务中断、配额耗尽或出站连通性异常。
- **处置方式**：
  1. 首先确认核心无 AI 协作面（文档、任务、结构化表、工作簿、搜索与文件）不受影响（常规读写应持续 `200`）。
  2. 调用 `POST /api/v1/ai/models/{model_uid}/test-connection` 或 `POST /api/v1/ai/models/{model_uid}/probe` 定位故障节点，并检查 `GET /api/v1/ai/usage` 是否触达预算或频控上限。
  3. 通过 `PATCH /api/v1/ai/models/{model_uid}` 禁用故障模型配置，并通过 `PUT /api/v1/ai/routing` 将路由切换至健康备用模型（或暂时切换为纯常规协作模式，等待上游恢复）；正在挂起的 AI 运行调用 `POST /api/v1/ai/runs/{run_uid}/stop` 终止。
- **恢复验证**：
  - 常规项目/任务/文档读写接口持续返回 `200`，零阻塞；
  - 备用模型或恢复后的主模型执行 `test-connection` 返回成功；
  - `POST /api/v1/admin/alerts/{alert_id}/ack` 确认历史告警后，`model_usage.failure_count` 不再增长。

---

### 故障 3：导出失败（Export Failure）

- **负责人**：应用运维负责人（根管理员）
- **症状**：
  - 文档（Markdown/DOCX/PDF）、工作簿（XLSX/CSV/PDF）或项目归档包导出返回错误、超时或返回 `403`（权限拦截）/`503`（降级或容量保护拦截）；
  - `GET /api/v1/admin/status` 出现 `HIGH_ERROR_RATE`、`DEGRADED_COMPUTE_ACTIVE` 或 `STORAGE_CRITICAL_90`。
- **处置方式**：
  1. 根据前端错误码或 `GET /api/v1/admin/logs?request_id=<id>` 区分原因：
     - **权限拒绝（`403`）**：核对调用者角色与项目导出策略（查看者/受限角色禁止越权导出，属预期拦截）；
     - **降级或空间不足（`503` / `STORAGE_CRITICAL_90`）**：先按故障 5 或故障 6 解除非关键计算降级或释放 `staging_bytes`/磁盘空间；
     - **结构化引用预检异常**：调用 `GET /api/v1/docs/{doc_uid}/table-refs/export-preflight` 或 `GET /api/v1/projects/{project_uid}/export-check` 定位失效引用。
  2. 解除阻塞后（例如调用 `POST /api/v1/admin/status/degraded-mode` 将 `active` 置为 `false` 或清理暂存文件），重新发起对应导出接口（`POST /api/v1/projects/{project_uid}/exports` 或工作簿 `/export/xlsx`）。
- **恢复验证**：
  - 工作簿导出返回有效 ZIP/XLSX 文件头（`PK\x03\x04`）且可正常打开；
  - 项目整包导出调用 `POST /api/v1/projects/exports/verify` 校验通过，所有文件 SHA-256 匹配。

---

### 故障 4：索引滞后（Index Lag）

- **负责人**：数据与运维负责人（根管理员）
- **症状**：
  - 新建、编辑或刚撤销权限的文档/任务/记录在关键词搜索（`GET /api/v1/search`）中检索不到或显示陈旧摘要；
  - `GET /api/v1/search/index-status` 显示待索引队列积压、索引版本号落后或上次重建失败；
  - 附件文本抽取因重作业暂停而延迟入库。
- **处置方式**：
  1. 调用 `GET /api/v1/search/index-status` 查看索引状态、滞后条数与 `storage.fts_index_bytes`。
  2. 若存储处于 90% 保护或降级状态，先释放空间并恢复正常作业调度。
  3. 根管理员调用 `POST /api/v1/search/rebuild` 触发受控全文索引重建（同时刷新权限可见性映射，确保已被撤权的成员与已删除对象不出现在结果中）。
  4. 如启用了向量检索，按需调用 `POST /api/v1/ai/embeddings/rebuild` 同步重建语义索引。
- **恢复验证**：
  - `GET /api/v1/search/index-status` 恢复健康且无滞后积压；
  - 有权限成员搜索最新哨兵关键词准确命中；
  - 已被撤销权限的成员执行相同查询返回 `0` 条结果（权限边界零泄露）。

---

### 故障 5：队列积压（Queue Backlog）

- **负责人**：系统运维负责人（根管理员）
- **症状**：
  - 表格批量作业、工作簿后台重算、文件解析或 Webhook 投递明显延迟；
  - `GET /api/v1/admin/status` 显示 `queue_backlog.pending_count` 持续上升、`oldest_pending_age_secs` 超阈或 `dead_letter_count > 0`，触发 `QUEUE_BACKLOG` 告警。
- **处置方式**：
  1. 调用 `GET /api/v1/admin/status` 确认 CPU、内存（`process_memory.rss_mib`）与 SQLite 锁等待（`sqlite_lock_waits`）状态，判断是由异常大作业、外部 Webhook 阻塞还是内存承压引起。
  2. 必要时先开启非关键计算降级保护：`POST /api/v1/admin/status/degraded-mode` 传入 `{"active": true, "reason": "queue_backlog_mitigation"}`，保护常规协作读写与灾备恢复不受阻塞。
  3. 排查阻塞源：对失效 Webhook 订阅调用 `POST /api/v1/webhooks/{webhook_uid}/toggle` 暂挂，或通过 `GET /api/v1/webhooks/deliveries` 与 `POST /api/v1/webhooks/process-retries` 处置积压重试；对失败批量任务调用 `POST /api/v1/projects/{project_uid}/tables/{table_uid}/batch-jobs/{job_uid}/retry-failed` 精准重跑。
  4. 积压缓解后，调用 `POST /api/v1/admin/status/degraded-mode`（`{"active": false}`）恢复全量后台计算。
- **恢复验证**：
  - 降级期间与恢复后常规协作读写及恢复能力始终可用（`normal_rw_available = true`、`restore_available = true`）；
  - `queue_backlog.pending_count` 回落至 `0`（或正常基线），死信与异常重试处理完毕，告警已确认（`POST /api/v1/admin/alerts/{alert_id}/ack`）。

---

### 故障 6：存储限额（Storage Quota Exhaustion）

- **负责人**：基础设施与存储运维负责人（根管理员）
- **症状**：
  - `GET /api/v1/admin/status` 出现 `STORAGE_WARNING_75`（`>= 75%`）、`STORAGE_CRITICAL_90`（`>= 90%`，`heavy_jobs_paused = true`）、`STORAGE_PROJECTED_OVERFLOW` 或 `STORAGE_SAFE_READ_ONLY`（`readonly_enforced = true`）；
  - 新增上传、批量导入或备份请求被拦截，但 `storage.reserve_bytes > 0` 保留给小事务与恢复。
- **处置方式**：
  1. 查看 `GET /api/v1/admin/status` 的 7 类存储明细（`main_db_bytes`、`wal_logs_bytes`、`fts_index_bytes`、`audit_bytes`、`attachments_bytes`、`staging_bytes`、`backups_bytes`），锁定主要占用项。
  2. **立即释放可回收空间**：
     - 清理过期备份：`POST /api/v1/admin/backups/prune`（保留最近有效全量备份）；
     - 清理回收站无用大附件：`POST /api/v1/recycle-bin/{resource_type}/{resource_uid}/purge`；
     - 触发在线对象垃圾回收：`POST /api/v1/admin/storage/gc`（或停机执行 CLI `nookrel gc-objects`）。
  3. **扩容或整卷迁移**：
     - 若仅受逻辑配额限制，在物理卷充足前提下调高 `NOOKREL_STORAGE_QUOTA_BYTES` 并重启；
     - 若物理本地磁盘已逼近上限，按 [02-deployment-and-operations.md](./02-deployment-and-operations.md#7-整卷迁移与原生容器形态互转migrate-volume) 使用 `nookrel migrate-volume` 停写迁移至更大本地卷。
- **恢复验证**：
  - `GET /api/v1/admin/status` 显示 `storage.usage_pct < 75%`、`heavy_jobs_paused = false`、`readonly_enforced = false`；
  - 新建附件上传、导出与备份写入恢复 `200/201` 成功，且已有数据完整无损。

---

### 故障 7：凭据泄露（Credential Leak）

- **负责人**：安全负责人 / 根管理员
- **症状**：
  - API Key、外部 Agent 令牌、OAuth 授权、外部模型密钥或 Webhook 签名密钥疑似泄露、误提交或出现未授权调用；
  - `GET /api/v1/admin/audit` 发现异常 Agent/接口访问记录。
- **处置方式**：
  1. **秒级紧急止血（按泄露凭据类型执行）**：
     - 外部 Agent 令牌泄露：立即调用 `POST /api/v1/agents/{agent_uid}/emergency-revoke` 一次性吊销该 Agent 全部活动令牌并阻断在途调用；
     - 用户会话或密码泄露：调用 `POST /api/v1/auth/logout-all` 或 `POST /api/v1/auth/sessions/revoke` 吊销全部会话并重置密码；
     - OAuth 外部客户端委托泄露：调用 `POST /api/v1/oauth/delegations/{delegation_uid}/revoke` 或 `/oauth/revoke`；
     - 外部模型 API 密钥泄露：立即在模型供应商处作废旧密钥，并调用 `POST /api/v1/ai/models/{model_uid}/rotate-key` 写入新密钥；
     - 若主密钥 `master.key` 或备份密钥 `backup.key` 主机侧泄露：立即轮换密钥文件权限（`0400`）并按加密备份流程重新加密归档。
  2. 核查 `GET /api/v1/admin/logs` 与 `GET /api/v1/admin/audit`，确认脱敏机制未输出任何明文令牌或密钥，并排查受影响项目是否发生未授权数据篡改（必要时按故障 8 回滚）。
  3. 确认安全后按最小权限重新签发新令牌（如 `POST /api/v1/agents/{agent_uid}/tokens/{token_uid}/reissue`）。
- **恢复验证**：
  - 使用已撤销的旧令牌/旧会话访问任意受保护接口均返回 `401` 或 `403`；
  - 检查 `GET /api/v1/admin/logs` 与 `GET /api/v1/admin/audit`，泄露凭据明文出现次数为 `0`；
  - 新签发凭据在授权范围内调用返回 `200`，审计记录完整留痕。

---

### 故障 8：误删处理（Accidental Deletion）

- **负责人**：根管理员 / 项目管理员
- **症状**：
  - 成员误删项目、文档、任务、结构化表记录或工作簿（软删除）；
  - 或发生严重数据库误操作、批量硬删除、本地磁盘附件损坏/误删，导致回收站无法直接恢复。
- **处置方式**：
  1. **场景 A — 应用层软删除（优先无停机恢复）**：
     - 检索回收站：`GET /api/v1/recycle-bin`；
     - 一键恢复对象：`POST /api/v1/recycle-bin/{resource_type}/{resource_uid}/restore`（或针对具体对象调用 `/api/v1/projects/{project_uid}/restore`、`/api/v1/docs/{doc_uid}/restore`、`/api/v1/projects/{project_uid}/tasks/{task_uid}/restore`、工作簿历史版本 `/versions/{version}/restore`）。
  2. **场景 B — 硬删除 / 磁盘文件损坏（全站加密备份灾备恢复）**：
     - 列出可用加密备份并选定误删前最近一次通过校验的全量备份：`GET /api/v1/admin/backups` -> `POST /api/v1/admin/backups/{backup_id}/verify`；
     - 按 [02-deployment-and-operations.md](./02-deployment-and-operations.md#92-灾难恢复标准步骤实测-rpo--412s-rto--425s) 执行 `restore-execute`（`{"confirm_phrase": "RESTORE"}`）进入隔离恢复模式；
     - 使用返回的 `owner_recovery_code` 调用 `POST /api/v1/admin/backups/restore/owner-recover` 重设根管理员密码并重新登录；
     - 核对恢复后数据摘要、账户状态与外发规则，确认无误后调用 `POST /api/v1/admin/backups/restore/exit-quarantine` 退出隔离模式，并执行 `POST /api/v1/search/rebuild`。
- **恢复验证**：
  - 场景 A：被软删对象恢复可见，原权限、关联关系与历史版本完整保留；
  - 场景 B：被删除记录与磁盘附件字节级 SHA-256 完全还原，恢复前旧会话全部失效（`401`），外发规则在人工确认前保持暂停，实际 `RPO <= 1 小时`、`RTO <= 4 小时`，安全审计链完整无断层。

# 07. 运行费用构成、容量告警配置、开源许可与对应源码获取（PRD §13.2 / §15.3#4a）

本文档说明 Nookrel 自托管运行的费用构成、容量告警与配额配置原则、GNU AGPL-3.0-only 许可义务、405 项第三方依赖归属与字体许可声明，以及对应源码（Corresponding Source）的完整获取与独立重建方式。

## 1. 运行费用构成（与 `app/docs/conditions/budget.json` 一致）

Nookrel 自身为开源免费软件（**零软件许可费、零外部数据库/消息队列/对象存储中间件强制依赖**）。生产自托管的实际运行费用仅由用户自主选择的基础设施与可选外部服务构成：

| 成本编号 | 费用类别 | 计量口径 | 费用边界说明 |
| --- | --- | --- | --- |
| `R-01` | 外部模型调用（对话 / 嵌入 / 视觉） | 按输入输出 Token 或请求次数计量；应用在每次 AI 运行时记录用量并通过 `GET /api/v1/admin/status`（`model_usage.total_cost_cents`）与 `GET /api/v1/ai/usage` 监控 | 完全可选；**不配置外部模型时费用为零**，且常规协作功能 100% 可用 |
| `R-02` | 主机、本地 SSD 存储与独立备份介质 | 主机订阅费 + 本地磁盘容量 + 离线/独立备份介质存储 | 单机低至 1 vCPU / 1 GiB RAM（挑战可运行于 512 MiB 原生 / 256 MiB 容器） |
| `R-03` | 外部邮件发送（可选 SMTP） | 按发信量计量 | 默认不配置邮件（**费用为零**），支持完整免邮件初始化、邀请与恢复流程 |
| `R-04` | 外部 Agent 与 MCP 客户端 | 无平台额外费用 | REST v1 与远程 MCP Streamable HTTP 由单进程应用原生提供；外部执行器自身算力由调用方自行承担 |

> 完整验证期与运行期预算台账见 [app/docs/conditions/budget.json](../conditions/budget.json) 与 [app/docs/conditions/T004-外部条件与预算登记.md](../conditions/T004-外部条件与预算登记.md)。

## 2. 容量告警与配额配置

依据 PRD §13.4#13 与 `budget.json`：

- **双口径取更紧**：系统自动读取本地文件系统可用容量，并与可选环境变量 `NOOKREL_STORAGE_QUOTA_BYTES`（字节）比较，以**二者中更紧者**作为有效容量上限（`storage.effective_capacity_bytes`）。
- **7 类存储独立计量**：`main_db_bytes`、`wal_logs_bytes`、`fts_index_bytes`、`audit_bytes`、`attachments_bytes`、`staging_bytes`、`backups_bytes`。
- **三级容量保护**：
  1. `>= 75%`：触发 `STORAGE_WARNING_75` 预警；
  2. `>= 90%`：触发 `STORAGE_CRITICAL_90`，自动暂停新增大作业（`heavy_jobs_paused = true`），保留安全恢复余量（`reserve_bytes > 0`）给小事务、WAL 检查点与恢复；
  3. 耗尽时：触发 `STORAGE_SAFE_READ_ONLY`（`readonly_enforced = true`），进入安全只读保护。
- **AI 与邮件外部配额**：通过工作区管理 -> 模型配置与预算限额对单次/周期模型调用设定上限，防止外部模型费用失控；邮件（`EC-08`）与 Tower（`EC-11`）按实际外部账号配额在上线前登记。

---

## 3. 开源许可合规与商业组件边界（PRD §13.2#1b）

### 3.1 仓库主许可

- **SPDX 标识**：`AGPL-3.0-only`（GNU Affero General Public License, Version 3）
- **完整许可正文**：[app/LICENSE](../../LICENSE)（`34,523 B`）
- **核心网络服务条款（第 13 条）**：凡通过网络向用户提供经过修改或未修改的 Nookrel 实例交互服务者，均须向所有网络交互用户提供与当前运行实例一致的完整**对应源码（Corresponding Source）**，不得附加额外限制。

### 3.2 第三方依赖许可核对（405 项，100% 兼容 AGPL-3.0-only）

所有锁定依赖均通过自动化工具 `node tools/nk-license-check.mjs` 逐包核验（`ok: true`，零禁止许可、零未知表达式）：

- **Rust Cargo 锁定依赖**：`303` 项（与 `app/Cargo.lock` 1:1 一致）
- **前端 npm 锁定依赖**：`102` 项（与 `app/web/package-lock.json` 1:1 一致）
- **合计**：**`405` 项**
- **完整机器可读清单**：[app/THIRD-PARTY-LICENSES.json](../../THIRD-PARTY-LICENSES.json)
- **人类可读归属声明全文**：[app/THIRD-PARTY-NOTICES.md](../../THIRD-PARTY-NOTICES.md)
- **许可兼容规则与禁止清单**：[app/docs/architecture/licensing.json](../architecture/licensing.json)（明确排除 `GPL-2.0-only`、`BUSL-1.1`、`SSPL-1.0`、`CC-BY-NC-*` 及未知商业条款）。

### 3.3 字体许可与商业功能边界声明

| 组件 / 素材 | 许可与边界 | 合规要求 |
| --- | --- | --- |
| 界面字体 | 直接使用操作系统自带字体 | 不捆绑任何外部界面字体，零外部 CDN 字体请求 |
| PDF 导出嵌入字体 | `Noto Sans CJK SC` / `Noto Sans`（`OFL-1.1`） | 允许随软件捆绑、子集嵌入与再分发；不得单独售卖字体；保留版权声明并遵守保留字体名规则 |
| Univer 工作簿依赖 | 仅使用开源包（`Apache-2.0`） | 明确排除 Univer 商业插件/Server SDK/带水印评估版；图表、协同与 XLSX 转换均由本项目开源自建 |
| SQLite（`3.55.0` 内嵌） | Public Domain（公有领域） | 保留版权声明，随源码静态链接 |
| Microsoft Excel / Tower | 仅作独立外部参考/单向迁移来源 | 不得再分发 Excel 程序、安装介质、截图、图标、微软模板或随 Excel 分发的字体 |

---

## 4. 对应源码（Corresponding Source）获取与独立重建入口

完整说明见仓库根目录交付文件 [app/SOURCE-DISTRIBUTION.md](../../SOURCE-DISTRIBUTION.md)，并在运行中实例的「运行状态与关于页」同步暴露对应源码入口。

### 4.1 对应源码完整包含范围

1. Rust 后端工作区源码：`app/Cargo.toml`、`app/Cargo.lock`、`app/rust-toolchain.toml`、`app/crates/`；
2. 前端工作区源码：`app/web/package.json`、`app/web/package-lock.json`、`app/web/src/`、`app/web/vite.config.ts`、`app/web/tsconfig.json`、`app/web/svelte.config.js`；
3. 打包与容器构建定义：`app/packaging/`（含 `Dockerfile`、`docker-compose.yml`、`systemd/install.sh`、`systemd/nookrel.service`）；
4. 许可与第三方归属材料：`app/LICENSE`、`app/SOURCE-DISTRIBUTION.md`、`app/THIRD-PARTY-LICENSES.json`、`app/THIRD-PARTY-NOTICES.md`。

### 4.2 从对应源码独立复现构建

```bash
# 1. 前端资源构建与零缺漏双语检查（Node 24.23.0 / npm 11.21.3）
cd app/web
npm ci
npm run check
npm run build

# 2. Rust 单文件发布构建（Rust 1.100.1，锁定 Cargo.lock）
cd ..
cargo build --release --locked --bin nookrel

# 3. 核对第三方许可与双语资源合规（仓库根目录）
cd ..
node tools/nk-license-check.mjs
node tools/nk-i18n-check.mjs --src app/web/src --dist app/crates/nookrel-web/embedded
```

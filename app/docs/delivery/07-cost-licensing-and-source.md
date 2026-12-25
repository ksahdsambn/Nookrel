# 07. 运行费用构成、容量告警配置、开源许可与对应源码获取（`v0.3.0` / PRD §13.2 / §15.3#4a）

本文档说明 Nookrel（`0.3.0`）自托管运行的费用构成、容量告警与配额配置原则、GNU AGPL-3.0-only 许可义务、第三方依赖与随仓素材（`liquid-glass-js`、`GNU Unifont`）归属声明，以及对应源码（Corresponding Source）的完整获取与独立重建方式。

## 1. 运行费用构成

Nookrel 自身为自由开源软件（**零软件许可费、零外部数据库/消息队列/对象存储中间件强制依赖**）。生产自托管的实际运行费用仅由用户自主选择的基础设施与可选外部服务构成：

| 成本编号 | 费用类别 | 计量口径 | 费用边界说明 |
| --- | --- | --- | --- |
| `R-01` | 外部模型调用（对话 / 嵌入 / 视觉） | 按输入输出 Token 或请求次数计量；应用在每次 AI 运行时记录用量并通过 `GET /api/v1/admin/status`（`model_usage.total_cost_cents`）与 `GET /api/v1/ai/usage` 监控 | 完全可选；**不配置外部模型时费用为零**，且常规协作功能 100% 可用 |
| `R-02` | 主机、本地 SSD 存储与独立备份介质 | 主机订阅费 + 本地磁盘容量 + 离线/独立备份介质存储 | 单机低至 1 vCPU / 1 GiB RAM（低配挑战支持 512 MiB 原生 / 256 MiB 容器） |
| `R-03` | 外部邮件发送（可选 SMTP，支持 STARTTLS/SMTPS 与认证） | 按发信量计量 | 默认不配置邮件（**费用为零**），支持完整免邮件初始化、邀请与恢复流程；上线后可在系统设置加密配置 |
| `R-04` | 外部 Agent 与 MCP 客户端 | 无平台额外费用 | REST v1 与远程 MCP Streamable HTTP 由单进程应用原生提供；外部执行器自身算力由调用方自行承担 |

## 2. 容量告警与配额配置

依据 PRD §13.4#13：

- **双口径取更紧**：系统自动读取本地文件系统可用容量，并与可选环境变量 `NOOKREL_STORAGE_QUOTA_BYTES`（字节）比较，以**二者中更紧者**作为有效容量上限（`storage.effective_capacity_bytes`）。
- **7 类存储独立计量**：`main_db_bytes`、`wal_logs_bytes`、`fts_index_bytes`、`audit_bytes`、`attachments_bytes`、`staging_bytes`、`backups_bytes`。
- **三级容量保护（全通道统一覆盖 `/api/v1/*`、`/mcp` 与 `/oauth/*`）**：
  1. `>= 75%`：触发 `STORAGE_WARNING_75` 预警；
  2. `>= 90%`：触发 `STORAGE_CRITICAL_90`，自动暂停新增大作业（`heavy_jobs_paused = true`），保留安全恢复余量（`reserve_bytes > 0`）给小事务、WAL 检查点与恢复；
  3. 耗尽时：触发 `STORAGE_SAFE_READ_ONLY`（`readonly_enforced = true`），进入安全只读保护。

---

## 3. 开源许可合规与随仓素材归属（PRD §13.2#1b）

### 3.1 仓库主许可

- **SPDX 标识**：`AGPL-3.0-only`（GNU Affero General Public License, Version 3）
- **完整许可正文**：[LICENSE](../../../LICENSE)
- **核心网络服务条款（第 1 条与第 13 条）**：凡通过网络向用户提供经过修改或未修改的 Nookrel 实例交互服务者，均须向所有网络交互用户提供与当前运行实例一致的完整**对应源码（Corresponding Source）**（包括从源码构建 WASM 模块、前端静态资源与后端二进制的全部构建脚本），不得附加额外限制。

### 3.2 第三方锁定依赖核对（100% 兼容 `AGPL-3.0-only`）

所有 Cargo 与 npm 锁定依赖均通过随仓自动化脚本 `node scripts/check-licenses.mjs` 逐包核验（`ok: true`，零禁止许可、零未知表达式）：

- **完整机器可读清单**：[app/THIRD-PARTY-LICENSES.json](../../THIRD-PARTY-LICENSES.json)
- **人类可读归属声明全文**：[app/THIRD-PARTY-NOTICES.md](../../THIRD-PARTY-NOTICES.md)
- **许可兼容规则与禁止清单**：[app/docs/architecture/licensing.json](../architecture/licensing.json)（明确排除 `GPL-2.0-only`、`BUSL-1.1`/`BSL-1.1`、`SSPL-1.0`、`CC-BY-NC-*` 及未知专有条款）。
- 当 `app/Cargo.lock` 或 `app/web/package-lock.json` 更新时，运行 `node scripts/check-licenses.mjs --write` 即可同步刷新上述两份清单并执行全量合规校验。

### 3.3 随仓移植代码、内嵌字体与自研组件边界声明

| 组件 / 素材 | 许可与来源 | 合规要求与边界说明 |
| --- | --- | --- |
| `liquid-glass-js` 折射位移算法 | `MIT`（`Copyright (c) 2025 Armagan Amcalar`） | 移植并适配于 `app/web/src/ui/liquidGlass.ts`（含 Web Worker 异步烘焙优化）；已在 `THIRD-PARTY-NOTICES.md` 与 `THIRD-PARTY-LICENSES.json` 完整保留版权与 MIT 归属声明 |
| PDF 导出嵌入字体 `GNU Unifont` | `OFL-1.1`（`app/assets/fonts/unifont.otf`） | 随软件捆绑并通过纯 Rust `ttf-parser` + `subsetter` 按文档实际使用字符子集化嵌入 PDF `/FontFile2` / `/FontFile3` 字形流；遵守 SIL OFL-1.1，不单独售卖字体文件 |
| 界面字体 | 操作系统原生系统字体栈 | 不捆绑外部 Web 界面字体，零外部 CDN 字体请求 |
| 在线工作簿编辑器与公式计算核心 | 本项目自研（`AGPL-3.0-only`） | 由 Svelte 5 工作簿组件与 `nookrel-domain` 纯 Rust/WASM 同源公式引擎从零实现，不依赖任何外部电子表格组件或商业 SDK |
| SQLite（含 WAL + FTS5 内嵌） | Public Domain（公有领域） | 通过 `rusqlite` `bundled` 模式随源码静态编译 |

---

## 4. 对应源码（Corresponding Source）获取与独立重建入口

完整说明见 [app/SOURCE-DISTRIBUTION.md](../../SOURCE-DISTRIBUTION.md)，并在运行中实例的「运行状态与关于页」同步暴露对应源码入口。

### 4.1 对应源码完整包含范围

1. Rust 后端与同源 WASM 计算核心源码：`app/Cargo.toml`、`app/Cargo.lock`、`app/rust-toolchain.toml`、`app/crates/`、`app/assets/fonts/unifont.otf`；
2. 前端工作区源码：`app/web/package.json`、`app/web/package-lock.json`、`app/web/.nvmrc`、`app/web/src/`、`app/web/public/`、`app/web/vite.config.ts`、`app/web/tsconfig.json`、`app/web/svelte.config.js`；
3. 构建、预压缩与合规校验脚本：`scripts/build-wasm.mjs`、`scripts/precompress-web.mjs`、`scripts/init-instance.sh`、`scripts/check-i18n.mjs`、`scripts/check-licenses.mjs`；
4. 打包与容器构建定义：`docker-compose.yml`、`.env.example`、`.dockerignore`、`app/packaging/Dockerfile`、`app/packaging/Dockerfile.source`、`app/packaging/systemd/`；
5. 许可与第三方归属材料：`LICENSE`、`app/SOURCE-DISTRIBUTION.md`、`app/THIRD-PARTY-LICENSES.json`、`app/THIRD-PARTY-NOTICES.md`。

### 4.2 从对应源码独立复现构建

```bash
# 1. 编译工作簿同源 Rust -> WASM 计算核心
node scripts/build-wasm.mjs

# 2. 前端类型检查、单元测试、双语词典校验与生产打包
cd app/web
npm ci
npm run check
npm test
npm run build
cd ../..
node scripts/check-i18n.mjs

# 3. 预压缩前端资源并生成内嵌清单
node scripts/precompress-web.mjs

# 4. 校验第三方许可合规并构建单文件发布程序
node scripts/check-licenses.mjs
cd app
cargo build --release --locked --bin nookrel
```

<p align="center">
  <img src="assets/nookrel-banner.svg" alt="Nookrel — Self-Hosted Single-Process Project Workspace" width="100%" />
</p>

<p align="center">
  <a href="https://very-tobi-my-project-2026-948d8182.koyeb.app" target="_blank"><img src="https://img.shields.io/badge/Demo-Live%20Preview-38bdf8.svg" alt="Live Demo" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-AGPL--3.0-2dd4bf.svg" alt="License: AGPL-3.0" /></a>
  <a href="https://github.com/ksahdsambn/Nookrel/actions"><img src="https://img.shields.io/badge/CI-Rust%20%7C%20Svelte%205-38bdf8.svg" alt="CI" /></a>
  <img src="https://img.shields.io/badge/Docker-AMD64%20%7C%20ARM64-0ea5e9.svg" alt="Docker AMD64 | ARM64" />
  <img src="https://img.shields.io/badge/Database-SQLite%20WAL%20%2B%20FTS5-64748b.svg" alt="SQLite WAL + FTS5" />
  <img src="https://img.shields.io/badge/i18n-简体中文%20%7C%20English-10b981.svg" alt="i18n: zh-CN | en" />
</p>

<p align="center">
  <strong><a href="#中文">简体中文</a></strong> · <strong><a href="#english">English</a></strong>
</p>

---

<a id="中文"></a>

# Nookrel（简体中文）

**A place for every project. Your projects. Your workspace. Your data.**

Nookrel 是一个基于 **Rust + Svelte 5** 从零实现的**自托管单进程项目协作工作区**（开源协议：**GNU AGPL-3.0**）。单个可执行文件内嵌前端资源、运行一个常驻进程、监听一个端口、使用单一 SQLite（WAL + FTS5）主库与本地数据目录，**零外部数据库/缓存/消息队列依赖**。支持 **Linux VPS 原生单二进制（`systemd`）** 与 **Docker 单容器**（均支持 AMD64 / ARM64），原生完整支持**简体中文**与**英语**。

## 在线演示（Live Demo）

无需部署即可直接体验 Nookrel 的 **iOS 26 Liquid Glass** 工作台与全部核心功能：

| 项目 | 信息 |
| --- | --- |
| 演示地址 | [https://very-tobi-my-project-2026-948d8182.koyeb.app](https://very-tobi-my-project-2026-948d8182.koyeb.app) |
| 用户名 | `nookrel` |
| 密码 | `nookrel@admin` |

> 公共演示环境仅用于体验，请勿上传任何敏感或私密数据；演示数据可能会被定期重置。

## 核心特性

- **项目与协作**：单根团队多私有项目、可自定义项目主页模块、任务三视图（清单 / 看板 / 日历）、重复任务、进展统计、动态与 SSE 实时通知、个人工作台。
- **文档与文件**：ProseMirror 块级文档编辑器、Markdown / DOCX 往返、内置 Rust PDF 排版导出、不可变原件文件中心与分片断点续传。
- **双模式表格**：
  - **结构化数据表**：稳定记录与字段标识、双向虚拟网格、五种视图（网格 / 看板 / 日历 / 画廊 / 表单）、跨表关联、字段公式与敏感列权限控制。
  - **完整在线工作簿**：多工作表、同源 Rust/WASM 复杂公式计算（动态数组、财务/统计/查找函数）、图表、透视表与 XLSX 保真往返。
- **内置 AI 与外部 Agent**：
  - 自有 OpenAI 兼容 / 原生模型接口接入、变更预览与逐项审批、可恢复操作批次。
  - 独立 Agent 身份管理、REST API（OpenAPI）、远程 MCP（Streamable HTTP + 专用令牌 / OAuth 2.1 + PKCE）、任务指派接单与成果审核、自动化与签名 Webhook。
- **轻量与安全**：Argon2id 密码哈希、信封加密、在线分步备份与隔离恢复；单核 1 GiB 无 Swap 环境闲置内存 `< 35 MiB`，压缩容器镜像 `< 50 MiB`。

## 密钥与配置隔离（零镜像密钥）

**本仓库与任何官方/自建 Docker 镜像均不包含任何密钥、默认密码或第三方凭据。**

1. **实例根密钥（`master.key`、`backup.key`）**：在宿主机本地随机生成（权限 `0600`），通过只读挂载（`:ro`）或 `/etc/nookrel/` 注入，**永不写入镜像、永不提交 Git**。
2. **一次性初始化口令（`NOOKREL_OWNER_INIT_TOKEN`）**：仅用于首次创建管理员，完成后立即将 `NOOKREL_ALLOW_FIRST_INIT=false` 并清空口令。
3. **运行配置（`.env` / `/etc/nookrel/nookrel.env`）**：存放域名、端口、数据目录等非敏感参数（见 `.env.example`）。
4. **第三方集成密钥（AI 模型 Key、SMTP、Agent 凭据、外部数据源连接凭据）**：上线后在 Web 后台“系统设置”填写，由本实例 `master.key` 信封加密存入本地 SQLite。

不配置 AI 模型、SMTP 邮件或外部数据源连接时，全部常规办公协作功能均可独立完整使用。

## 快速开始

### 方式一：Docker Compose 部署（推荐，直接拉取 GHCR 官方镜像）

```bash
# 1. 克隆仓库
git clone https://github.com/ksahdsambn/Nookrel.git
cd Nookrel

# 2. 在本地生成独有的 master.key、backup.key、.env 与随机初始化口令
chmod +x scripts/init-instance.sh
./scripts/init-instance.sh

# 3. 拉取并启动服务（默认仅监听 127.0.0.1:8080，建议前接 Nginx/Caddy/Traefik 终止 HTTPS）
docker pull ghcr.io/ksahdsambn/nookrel:latest
docker compose up -d
```

首次访问页面时使用 `scripts/init-instance.sh` 输出的一次性口令创建首位管理员（妥善离线保管页面签发的**管理员恢复凭据**）。完成后将 `.env` 中 `NOOKREL_ALLOW_FIRST_INIT=false` 并清空 `NOOKREL_OWNER_INIT_TOKEN`，再执行 `docker compose up -d`。

> 如需从源码本地构建镜像：
> ```bash
> docker build -f app/packaging/Dockerfile.source -t nookrel:latest .
> ```

### 方式二：Linux VPS 原生单二进制（`systemd`）

```bash
sudo bash app/packaging/systemd/install.sh ./nookrel app/packaging/systemd/nookrel.service
sudo cat /etc/nookrel/nookrel.env
sudo systemctl enable --now nookrel
sudo systemctl status nookrel
```

初始化完成后，将 `/etc/nookrel/nookrel.env` 中的 `NOOKREL_ALLOW_FIRST_INIT` 改为 `false` 并清空 `NOOKREL_OWNER_INIT_TOKEN`，然后执行 `sudo systemctl restart nookrel`。

### 方式三：从源码本地编译开发

环境要求：Rust 稳定版工具链（含 `cmake`、`make`）、Node.js 24+。

```bash
cd app/web && npm ci && npm run build && cd ../..
node scripts/precompress-web.mjs
cd app && cargo build --release --locked --bin nookrel
```

## 文档目录

- 交付与运维手册：[app/docs/delivery/README.md](app/docs/delivery/README.md)
  - 产物与清单：[01-artifacts-and-manifests.md](app/docs/delivery/01-artifacts-and-manifests.md)
  - 部署、TLS、升级回退与备份恢复：[02-deployment-and-operations.md](app/docs/delivery/02-deployment-and-operations.md)
  - 权限矩阵、字段公式与工作簿兼容：[03-app-permissions-fields-compat.md](app/docs/delivery/03-app-permissions-fields-compat.md)
  - 双语本地化与术语表：[04-bilingual-i18n-and-glossary.md](app/docs/delivery/04-bilingual-i18n-and-glossary.md)
  - REST API、MCP、Agent 与 Webhook：[05-api-mcp-agents-webhooks.md](app/docs/delivery/05-api-mcp-agents-webhooks.md)
  - 监控告警与故障处置手册：[06-monitoring-and-fault-runbook.md](app/docs/delivery/06-monitoring-and-fault-runbook.md)
  - 依赖许可、成本与源码分发：[07-cost-licensing-and-source.md](app/docs/delivery/07-cost-licensing-and-source.md)
- 产品需求文档：[Nookrel-PRD.md](Nookrel-PRD.md)
- 实施与签收记录：[Nookrel-Progress.md](Nookrel-Progress.md) · [Nookrel-Traceability.md](Nookrel-Traceability.md) · [Nookrel-Handoff.md](Nookrel-Handoff.md)
- 安全策略：[SECURITY.md](SECURITY.md) · 贡献指南：[CONTRIBUTING.md](CONTRIBUTING.md)

---

<a id="english"></a>

# Nookrel (English)

**A place for every project. Your projects. Your workspace. Your data.**

Nookrel is a **self-hosted, single-process project collaboration workspace** built from scratch in **Rust + Svelte 5** (**GNU AGPL-3.0**). A single binary embeds the compiled frontend, runs one resident process, listens on one port, and stores data in a single SQLite (WAL + FTS5) database plus a local data directory — with **zero external database, cache, or queue services required**. It ships for both **Linux VPS native binary (`systemd`)** and **Docker single-container** (AMD64 & ARM64), with full first-class **Simplified Chinese (`zh-CN`)** and **English (`en`)** localization.

## Live Demo

Try Nookrel's **iOS 26 Liquid Glass** workspace directly in your browser without deploying:

| Field | Value |
| --- | --- |
| Demo URL | [https://very-tobi-my-project-2026-948d8182.koyeb.app](https://very-tobi-my-project-2026-948d8182.koyeb.app) |
| Username | `nookrel` |
| Password | `nookrel@admin` |

> This is a shared public demo instance — please do not upload sensitive or private data. Demo data may be reset periodically.

## Key Features

- **Projects & Collaboration**: Single root team with isolated private projects, customizable project home modules, tasks in 3 views (List / Board / Calendar), recurring tasks, progress metrics, activity feed, SSE live notifications, and personal workspace.
- **Docs & Files**: ProseMirror block-based document editor, Markdown / DOCX round-trip, native Rust PDF typesetting/export, immutable original file storage, and resumable chunked uploads.
- **Dual Table Modes**:
  - **Structured Tables**: Stable record & field IDs, bidirectional virtual grid, 5 views (Grid / Board / Calendar / Gallery / Form), cross-table relations, field formulas, and sensitive-column permissions.
  - **Full Online Workbooks**: Multi-sheet workbooks powered by a shared Rust/WASM calculation core (dynamic arrays, financial/statistical/lookup formulas), charts, pivot tables, and faithful XLSX round-trip.
- **Built-in AI & External Agents**:
  - Bring-your-own OpenAI-compatible or native LLM endpoints, change previews with per-item approval, and reversible operation batches.
  - Independent Agent identities, REST API (OpenAPI), remote MCP (Streamable HTTP + scoped token / OAuth 2.1 + PKCE), task assignment/claim/review workflow, automations, and signed webhooks.
- **Lightweight & Secure**: Argon2id password hashing, envelope encryption, online incremental backup & isolated restore; `< 35 MiB` idle RSS on a 1 vCPU / 1 GiB no-swap host and `< 50 MiB` compressed container image.

## Zero-Secret Image Principle

**Neither this repository nor any official/self-built Docker image contains secrets, default passwords, or third-party credentials.**

1. **Instance Root Keys (`master.key`, `backup.key`)**: Generated locally on your host (`0600`) and mounted read-only (`:ro`) or stored under `/etc/nookrel/`. **Never baked into images or committed to Git.**
2. **One-Time Init Token (`NOOKREL_OWNER_INIT_TOKEN`)**: Used only to create the first admin account; set `NOOKREL_ALLOW_FIRST_INIT=false` and clear the token immediately afterward.
3. **Runtime Config (`.env` / `/etc/nookrel/nookrel.env`)**: Non-sensitive deployment settings (see `.env.example`).
4. **External Integration Keys (LLM API keys, SMTP, Agent tokens, external data source credentials)**: Entered in Web System Settings after setup and envelope-encrypted with your `master.key` inside local SQLite.

All core collaboration features work completely offline without configuring an LLM, SMTP, or external data source connections.

## Quick Start

### Option 1: Docker Compose (Recommended — GHCR Image)

```bash
# 1. Clone the repository
git clone https://github.com/ksahdsambn/Nookrel.git
cd Nookrel

# 2. Generate unique local master.key, backup.key, .env, and one-time init token
chmod +x scripts/init-instance.sh
./scripts/init-instance.sh

# 3. Pull and start (binds 127.0.0.1:8080 by default; terminate HTTPS via Nginx/Caddy/Traefik)
docker pull ghcr.io/ksahdsambn/nookrel:latest
docker compose up -d
```

Open the instance URL and create the first admin using the one-time token printed by `scripts/init-instance.sh` (store the offline **Admin Recovery Credential** safely). Then set `NOOKREL_ALLOW_FIRST_INIT=false`, clear `NOOKREL_OWNER_INIT_TOKEN` in `.env`, and run `docker compose up -d`.

> To build from source locally:
> ```bash
> docker build -f app/packaging/Dockerfile.source -t nookrel:latest .
> ```

### Option 2: Linux VPS Single Binary (`systemd`)

```bash
sudo bash app/packaging/systemd/install.sh ./nookrel app/packaging/systemd/nookrel.service
sudo cat /etc/nookrel/nookrel.env
sudo systemctl enable --now nookrel
sudo systemctl status nookrel
```

After first-time setup, set `NOOKREL_ALLOW_FIRST_INIT=false` and clear `NOOKREL_OWNER_INIT_TOKEN` in `/etc/nookrel/nookrel.env`, then run `sudo systemctl restart nookrel`.

### Option 3: Build from Source

Prerequisites: Stable Rust toolchain (`cmake`, `make`), Node.js 24+.

```bash
cd app/web && npm ci && npm run build && cd ../..
node scripts/precompress-web.mjs
cd app && cargo build --release --locked --bin nookrel
```

## Documentation

- Delivery & Operations Docs: [app/docs/delivery/README.md](app/docs/delivery/README.md)
  - Artifacts & Manifests: [01-artifacts-and-manifests.md](app/docs/delivery/01-artifacts-and-manifests.md)
  - Deployment, TLS, Rollback & Backup: [02-deployment-and-operations.md](app/docs/delivery/02-deployment-and-operations.md)
  - Permissions, Formulas & Workbook Compatibility: [03-app-permissions-fields-compat.md](app/docs/delivery/03-app-permissions-fields-compat.md)
  - Bilingual i18n & Glossary: [04-bilingual-i18n-and-glossary.md](app/docs/delivery/04-bilingual-i18n-and-glossary.md)
  - REST API, MCP, Agents & Webhooks: [05-api-mcp-agents-webhooks.md](app/docs/delivery/05-api-mcp-agents-webhooks.md)
  - Monitoring & Fault Runbook: [06-monitoring-and-fault-runbook.md](app/docs/delivery/06-monitoring-and-fault-runbook.md)
  - Licensing, Costs & Source Distribution: [07-cost-licensing-and-source.md](app/docs/delivery/07-cost-licensing-and-source.md)
- Product Requirements: [Nookrel-PRD.md](Nookrel-PRD.md)
- Signoff Records: [Nookrel-Progress.md](Nookrel-Progress.md) · [Nookrel-Traceability.md](Nookrel-Traceability.md) · [Nookrel-Handoff.md](Nookrel-Handoff.md)
- Security: [SECURITY.md](SECURITY.md) · Contributing: [CONTRIBUTING.md](CONTRIBUTING.md)

---

## License / 开源许可

Licensed under the **GNU Affero General Public License v3.0 (AGPL-3.0)**. See [LICENSE](LICENSE) and [app/THIRD-PARTY-NOTICES.md](app/THIRD-PARTY-NOTICES.md).

# Support & Help / 获取支持与帮助

<p>
  <strong><a href="#english">English</a></strong> · <strong><a href="#简体中文">简体中文</a></strong>
</p>

---

<a id="english"></a>

## English

Thank you for using **Nookrel**! Before opening a new issue, please choose the support channel that best fits your question so you can get an accurate answer as quickly as possible.

### 1. Official Documentation & Delivery Guides

Start with the built-in documentation in this repository — every command, API route, environment variable, and operational procedure is verified against the codebase:

| Guide | What It Covers |
| --- | --- |
| [README.md](README.md) | Product overview, live demo credentials, quick start (Docker Compose, Linux `systemd`, source build) |
| [Delivery & Operations Index](app/docs/delivery/README.md) | Complete index of delivery manuals and acceptance suites |
| [01 · Artifacts & Manifests](app/docs/delivery/01-artifacts-and-manifests.md) | Linux `amd64`/`arm64` single binaries, GHCR multi-arch images (`< 50 MiB`), `SHA256SUMS.txt` verification |
| [02 · Deployment & Operations](app/docs/delivery/02-deployment-and-operations.md) | `systemd`, Docker, reverse proxy TLS, `master.key`/`backup.key` isolation, UID alignment, upgrades, rollbacks, disaster recovery |
| [03 · Permissions, Fields & Compat](app/docs/delivery/03-app-permissions-fields-compat.md) | Role visibility matrix, structured table decimal formulas, Rust/WASM workbook compatibility, CSV/XLSX import codes |
| [04 · Bilingual i18n & Glossary](app/docs/delivery/04-bilingual-i18n-and-glossary.md) | `zh-CN` / `en` localization catalogs, 194-term glossary, and `scripts/check-i18n.mjs` |
| [05 · API, MCP, Agents & Webhooks](app/docs/delivery/05-api-mcp-agents-webhooks.md) | REST API v1 (OpenAPI 3.1), 81 remote MCP Streamable HTTP tools, OAuth 2.1 + PKCE, Agent workflows, signed Webhooks |
| [06 · Monitoring & Fault Runbook](app/docs/delivery/06-monitoring-and-fault-runbook.md) | **Self-hosting fault runbook**: 12 runtime metrics, storage alerts (`75%`/`90%`/safe read-only), and 8 fault recovery playbooks |
| [07 · Cost, Licensing & Source](app/docs/delivery/07-cost-licensing-and-source.md) | Resource budgeting, GNU AGPL-3.0-only obligations, third-party notices, and corresponding source rebuilds |
| [CONTRIBUTING.md](CONTRIBUTING.md) & [Brand Kit](docs/BRAND_KIT.md) | Local development setup, CI checks, and official logos/assets |

Want to verify whether an issue reproduces on a clean environment? Try the public **Live Demo** at [https://very-tobi-my-project-2026-948d8182.koyeb.app](https://very-tobi-my-project-2026-948d8182.koyeb.app) (never upload private or sensitive data).

### 2. Self-Hosting Fault Runbook

If your self-hosted instance encounters startup failures, key/permission mismatches, reverse-proxy/TLS errors, SQLite/disk capacity alerts, backup/restore issues, or outbound AI/SMTP failures, consult the dedicated runbook first:

- **[app/docs/delivery/06-monitoring-and-fault-runbook.md](app/docs/delivery/06-monitoring-and-fault-runbook.md)** — symptom diagnosis, mitigation steps, and recovery verification for all 8 operational fault classes.

### 3. Community Q&A & Ideas (GitHub Discussions)

For general usage questions, architecture discussions, deployment patterns, MCP client configs, or sharing how your team uses Nookrel:

- **[GitHub Discussions](https://github.com/ksahdsambn/Nookrel/discussions)**

### 4. Bug Reports, Feature Requests & Deployment Help

Please search [existing issues](https://github.com/ksahdsambn/Nookrel/issues) first, then pick the matching structured form at **[New Issue](https://github.com/ksahdsambn/Nookrel/issues/new/choose)**:

- **Bug Report** — reproducible defects in the UI, backend, tables/workbooks, docs/PDF, AI, or MCP tools.
- **Feature Request** — concrete workflow problems and product proposals.
- **Deployment & Self-Hosting Help** — Docker, `systemd`, reverse proxy, MCP, or AI endpoint setup issues.

> **Sanitize before posting**: Never paste `master.key`, `backup.key`, `NOOKREL_OWNER_INIT_TOKEN`, `.env` secrets, AI API keys, SMTP passwords, session cookies, or private user data into public issues or discussions.

### 5. Private Security Advisories

**Do not report undisclosed security vulnerabilities in public issues or discussions.**

Please review [SECURITY.md](SECURITY.md) and submit a private report via:

- **[GitHub Private Security Advisories](https://github.com/ksahdsambn/Nookrel/security/advisories/new)**

---

<a id="简体中文"></a>

## 简体中文

感谢使用 **Nookrel**！在提交新 Issue 之前，请根据问题类型选择最合适的支持渠道，以便更快获得准确解答。

### 1. 官方文档与交付手册

本仓库随仓维护完整的技术与运维手册，所有命令、接口路径与环境变量均与当前代码严格对齐：

| 文档 | 核心内容 |
| --- | --- |
| [README.md](README.md) | 产品概览、在线演示账号、快速开始（Docker Compose / Linux `systemd` / 源码编译） |
| [交付与运维文档总索引](app/docs/delivery/README.md) | 全部交付手册与端到端验收索引 |
| [01 · 产物与清单](app/docs/delivery/01-artifacts-and-manifests.md) | Linux `amd64`/`arm64` 单文件二进制、GHCR 多架构镜像（`< 50 MiB`）与 `SHA256SUMS.txt` 校验 |
| [02 · 部署与运维手册](app/docs/delivery/02-deployment-and-operations.md) | `systemd`、Docker、反向代理 TLS、`master.key`/`backup.key` 双密钥隔离、UID 对齐、升级回退与灾备恢复 |
| [03 · 权限、字段与兼容说明](app/docs/delivery/03-app-permissions-fields-compat.md) | 角色权限矩阵、结构化表精确十进制公式、Rust/WASM 工作簿兼容边界与 CSV/XLSX 导入错误码 |
| [04 · 双语本地化与术语表](app/docs/delivery/04-bilingual-i18n-and-glossary.md) | `zh-CN`/`en` 双语词典、194 条术语表与 `scripts/check-i18n.mjs` 自动化检查 |
| [05 · API、MCP、Agent 与 Webhook](app/docs/delivery/05-api-mcp-agents-webhooks.md) | REST API v1（OpenAPI 3.1）、81 个远程 MCP Streamable HTTP 工具、OAuth 2.1 + PKCE、Agent 派单与签名 Webhook |
| [06 · 运行监控与故障处置手册](app/docs/delivery/06-monitoring-and-fault-runbook.md) | **自托管故障排查手册**：12 项监控指标、存储分级告警（`75%`/`90%`/安全只读）与 8 类故障恢复步骤 |
| [07 · 费用、许可与源码获取](app/docs/delivery/07-cost-licensing-and-source.md) | 资源成本、GNU AGPL-3.0-only 合规义务、第三方许可声明与源码重建指引 |
| [CONTRIBUTING.md](CONTRIBUTING.md) 与 [品牌指南](docs/BRAND_KIT.md) | 本地开发构建、CI 检查与官方 Logo/视觉素材 |

如需在干净环境中核对现象，可直接体验公开**在线演示**：[https://very-tobi-my-project-2026-948d8182.koyeb.app](https://very-tobi-my-project-2026-948d8182.koyeb.app)（请勿上传任何敏感或私密数据）。

### 2. 自托管故障排查手册

若自托管部署遇到启动失败、密钥或目录权限异常、反向代理 / HTTPS 配置、SQLite 或磁盘告警、备份恢复或 AI/SMTP 出站故障，请优先查阅：

- **[app/docs/delivery/06-monitoring-and-fault-runbook.md](app/docs/delivery/06-monitoring-and-fault-runbook.md)** — 覆盖全部 8 类典型故障的症状识别、处置方法与恢复验证步骤。

### 3. 社区问答与经验交流（GitHub Discussions）

日常使用咨询、架构探讨、部署实践、MCP 客户端配置与团队用例分享，请前往：

- **[GitHub Discussions](https://github.com/ksahdsambn/Nookrel/discussions)**

### 4. 缺陷反馈、功能建议与部署求助

提交前请先检索 [已有 Issues](https://github.com/ksahdsambn/Nookrel/issues)，再前往 **[新建 Issue](https://github.com/ksahdsambn/Nookrel/issues/new/choose)** 选择对应表单：

- **Bug Report / 缺陷反馈**：可复现的界面、后端、表格/工作簿、文档/PDF、AI 或 MCP 工具异常。
- **Feature Request / 功能建议**：具体业务痛点与改进提案。
- **Deployment Help / 部署与自托管求助**：Docker、`systemd`、反向代理、MCP 或 AI 模型接入问题。

> **日志脱敏提醒**：切勿在公开 Issue 或讨论中粘贴 `master.key`、`backup.key`、`NOOKREL_OWNER_INIT_TOKEN`、`.env` 敏感配置、AI API Key、SMTP 密码、会话 Cookie 或任何私密业务数据。

### 5. 私密安全漏洞报告

**请勿在公开 Issue 或 Discussions 中披露未公开的安全漏洞。**

请参阅 [SECURITY.md](SECURITY.md) 并通过以下私密渠道提交报告：

- **[GitHub Private Security Advisories](https://github.com/ksahdsambn/Nookrel/security/advisories/new)**

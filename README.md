# Nookrel

**A place for every project. Your projects. Your workspace. Your data.**

Nookrel 是一个基于 Rust + Svelte 5 从零实现的**自托管单进程项目协作工作区**（开源协议：**GNU AGPLv3**）。单个可执行文件内嵌前端资源、运行一个常驻进程、监听一个端口、使用单一 SQLite（WAL + FTS5）主库与本地数据目录，**零外部数据库/缓存/消息队列依赖**，支持 **Linux VPS 原生单二进制（`systemd`）** 与 **Docker 单容器**（均支持 AMD64 / ARM64），原生完整支持**简体中文**与**英语**。

---

## 核心特性

- **项目与协作**：单根团队多私有项目、自定义项目主页模块、任务三视图（清单/看板/日历）、重复任务、进展统计、动态与 SSE 实时通知、个人工作台。
- **文档与文件**：基于 ProseMirror 的块级文档编辑器、Markdown/DOCX 往返、内置 Rust PDF 排版导出、不可变原件文件中心与断点续传。
- **双模式表格**：
  - **结构化数据表**：稳定记录与字段标识、双向虚拟网格、五种视图（网格/看板/日历/画廊/表单）、跨表关联、字段公式与敏感列权限控制。
  - **完整在线工作簿**：多工作表、同源 Rust/WASM 复杂公式计算（含动态数组、财务/统计/查找函数）、图表、透视表与 XLSX 保真往返。
- **内置 AI 与外部 Agent**：
  - 自有 OpenAI 兼容 / 原生模型接口接入、变更预览与逐项审批、可恢复操作批次。
  - 独立 Agent 身份管理、REST API（OpenAPI）、远程 MCP（Streamable HTTP + 专用令牌 / OAuth 2.1 + PKCE）、任务指派接单与成果审核、自动化与签名 Webhook。
- **安全与轻量运维**：Argon2id 密码哈希、信封加密、在线分步备份与隔离恢复；单核 1 GiB 无 Swap 环境闲置内存 < 35 MiB，压缩镜像 < 50 MiB。

---

## 密钥与配置隔离原则（零镜像密钥）

**本仓库与任何官方/自建 Docker 镜像均不包含任何密钥、默认密码或第三方凭据。** 每位部署者独立掌控自己的配置与密钥：

1. **实例根密钥（`master.key`、`backup.key`）**：在您的宿主机本地随机生成（权限 `0600`），通过只读文件挂载（`:ro`）或 `/etc/nookrel/` 只读目录注入，**永不写入镜像、永不提交到 Git**。
2. **一次性初始化口令（`NOOKREL_OWNER_INIT_TOKEN`）**：仅在首次创建管理员时临时启用，初始化完成后立即将 `NOOKREL_ALLOW_FIRST_INIT=false` 并清空口令。
3. **运行配置（`.env` / `/etc/nookrel/nookrel.env`）**：存放域名、端口、数据目录等非敏感参数（仓库仅提供 `.env.example` 模板）。
4. **第三方集成密钥（AI 模型 API Key、SMTP 密码、外部 Agent 凭据、Tower 授权）**：上线后由实例管理员在 Web 后台“系统设置”中填写，由本实例的 `master.key` 信封加密后存入本地 SQLite 数据库。

不配置 AI 模型、SMTP 邮件或 Tower 时，全部常规办公协作功能均可独立完整使用。

---

## 快速开始（Quick Start）

### 方式一：Docker Compose 部署（推荐）

```bash
# 1. 克隆仓库
git clone https://github.com/ksahdsambn/Nookrel.git
cd Nookrel

# 2. 在本地生成独有的 master.key、backup.key、.env 与随机初始化口令
chmod +x scripts/init-instance.sh
./scripts/init-instance.sh

# 3. 按需编辑 .env 中的 NOOKREL_EXTERNAL_URL（例如改为 https://nookrel.yourdomain.com）
#    如需从源码本地构建镜像，可先执行：
docker build -f app/packaging/Dockerfile.source -t nookrel:0.1.0 .

# 4. 启动服务（默认仅监听 127.0.0.1:8080，建议前接 Nginx/Caddy/Traefik 终止 HTTPS）
docker compose up -d
```

打开浏览器访问实例地址，使用 `scripts/init-instance.sh` 输出的一次性初始化口令创建首位管理员（请妥善离线保管页面签发的**管理员恢复凭据**）。初始化完成后，编辑 `.env` 将 `NOOKREL_ALLOW_FIRST_INIT=false` 并清空 `NOOKREL_OWNER_INIT_TOKEN`，然后重启容器：

```bash
docker compose up -d
```

### 方式二：Linux VPS 原生单二进制（`systemd`）

```bash
# 在目标 Linux 主机上使用发布页下载或自行编译的 nookrel 二进制：
sudo bash app/packaging/systemd/install.sh ./nookrel app/packaging/systemd/nookrel.service

# 查看自动生成的一次性初始化配置（按需修改 NOOKREL_EXTERNAL_URL）
sudo cat /etc/nookrel/nookrel.env

# 启动并设为开机自启
sudo systemctl enable --now nookrel
sudo systemctl status nookrel
```

初始化完成后，将 `/etc/nookrel/nookrel.env` 中的 `NOOKREL_ALLOW_FIRST_INIT` 改为 `false` 并清空 `NOOKREL_OWNER_INIT_TOKEN`，再执行 `sudo systemctl restart nookrel`。

### 方式三：从源码本地编译开发

环境要求：Rust 稳定版工具链（含 `cmake`、`make`）、Node.js 24+。

```bash
# 1. 构建前端并预压缩嵌入资源
cd app/web
npm ci
npm run build
cd ../..
node scripts/precompress-web.mjs

# 2. 编译并运行 Rust 单二进制后端
cd app
cargo build --release --bin nookrel
```

---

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
- 安全策略：[SECURITY.md](SECURITY.md)
- 贡献指南：[CONTRIBUTING.md](CONTRIBUTING.md)

---

## 开源许可

本项目采用 **GNU Affero General Public License v3.0 (AGPL-3.0)** 许可，详见根目录 [LICENSE](LICENSE) 与第三方归属声明 [app/THIRD-PARTY-NOTICES.md](app/THIRD-PARTY-NOTICES.md)。

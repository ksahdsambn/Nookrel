# Nookrel 交付材料总索引（`v0.3.0` / PRD §15.3）

本目录汇总 Nookrel（`0.3.0`，Schema `V068`，单进程单端口自托管协作工作台）按 PRD 第 15.3 节与第 14.3 节要求编制的全部交付说明、运维故障处置手册及端到端回归验收索引。所有命令、接口路径、环境变量与构建脚本均与当前代码仓库严格一致，且不包含任何明文密钥、服务器地址或本地私有路径。

## 1. PRD §15.3 交付材料对照索引

| 序号 | PRD §15.3 类别 | 文档入口 | 核心覆盖内容 | 责任角色 |
| --- | --- | --- | --- | --- |
| 01 | 程序与镜像 | [01-artifacts-and-manifests.md](./01-artifacts-and-manifests.md) | Linux `amd64`/`arm64` 单文件可执行程序、多架构单容器镜像（`< 50 MiB`）、`SHA256SUMS.txt` 校验规范与 CI/Release 多架构发布链路 | 发布与运维负责人 |
| 02 | 部署与运维手册 | [02-deployment-and-operations.md](./02-deployment-and-operations.md) | `systemd`、单容器 `docker run`、单服务 `docker compose` v2 三种部署方式、配置优先级（`ENV > 文件 > 默认`）、`master.key`/`backup.key` 双密钥隔离、UID 对齐、TLS 与可信代理、`migrate-volume`、升级回退与灾备恢复 | 系统管理员 / 运维负责人 |
| 03 | 应用、权限、字段与兼容说明 | [03-app-permissions-fields-compat.md](./03-app-permissions-fields-compat.md) | 4 个主导航与项目子标签、角色可见性矩阵、结构化表字段与精确十进制公式目录、同源 Rust/WASM 工作簿兼容边界清单、CSV/XLSX 导入错误码 | 产品 / 应用管理员 |
| 04 | 双语本地化与术语表 | [04-bilingual-i18n-and-glossary.md](./04-bilingual-i18n-and-glossary.md) | `zh-CN` / `en` 双语资源清单（核心主词典 + 按需分包模块）、194 条统一术语表、`scripts/check-i18n.mjs` 自动化检查说明 | 前端 / 本地化负责人 |
| 05 | 外部接口、MCP、Agent 与 Webhook | [05-api-mcp-agents-webhooks.md](./05-api-mcp-agents-webhooks.md) | REST API v1（OpenAPI 3.1.0）、远程 MCP Streamable HTTP（81 工具）、API Key/MCP/OAuth 2.1 授权与紧急吊销、Agent 派单领取交付规范、Webhook 签名重试 | 集成 / 安全负责人 |
| 06 | 运行监控与 8 类故障处置手册 | [06-monitoring-and-fault-runbook.md](./06-monitoring-and-fault-runbook.md) | 12 项运行指标、7 类存储分类计量、75%/90%/安全只读分级告警、以及 PRD §14.3 全部 8 类故障（负责人、症状、处置方式、恢复验证） | 运维与安全值守负责人 |
| 07 | 运行费用、开源许可与源码获取 | [07-cost-licensing-and-source.md](./07-cost-licensing-and-source.md) | 运行费用构成与容量告警配置、GNU AGPL-3.0-only 许可义务、第三方依赖与随仓素材（`liquid-glass-js` MIT、`GNU Unifont` OFL-1.1）归属及对应源码重建步骤 | 法务合规 / 运维负责人 |
| 08 | 端到端验收矩阵目录 | [final-reports/README.md](./final-reports/README.md) | `A01–A28` 28 项核心验收场景、多通道综合样例、四组合部署复装核对清单与自动化测试套件映射 | 验收与质量负责人 |

## 2. 推荐阅读顺序

1. **首次自托管部署（全新隔离主机）**：按顺序阅读 [01-artifacts-and-manifests.md](./01-artifacts-and-manifests.md) -> [02-deployment-and-operations.md](./02-deployment-and-operations.md) -> [06-monitoring-and-fault-runbook.md](./06-monitoring-and-fault-runbook.md)。
2. **团队日常使用与权限配置**：阅读 [03-app-permissions-fields-compat.md](./03-app-permissions-fields-compat.md) 与 [04-bilingual-i18n-and-glossary.md](./04-bilingual-i18n-and-glossary.md)。
3. **外部 Agent / REST / MCP / Webhook 集成**：阅读 [05-api-mcp-agents-webhooks.md](./05-api-mcp-agents-webhooks.md)。
4. **合规审计、预算规划与验收核对**：阅读 [07-cost-licensing-and-source.md](./07-cost-licensing-and-source.md) 与 [final-reports/README.md](./final-reports/README.md)。

## 3. 随仓打包、许可与架构上游文件

- 打包与部署模板：[docker-compose.yml](../../../docker-compose.yml)、[.env.example](../../../.env.example)、[scripts/init-instance.sh](../../../scripts/init-instance.sh)、[app/packaging/Dockerfile](../../packaging/Dockerfile)、[app/packaging/Dockerfile.source](../../packaging/Dockerfile.source)、[app/packaging/systemd/install.sh](../../packaging/systemd/install.sh)、[app/packaging/systemd/nookrel.service](../../packaging/systemd/nookrel.service)
- 许可与对应源码：[LICENSE](../../../LICENSE)、[app/SOURCE-DISTRIBUTION.md](../../SOURCE-DISTRIBUTION.md)、[app/THIRD-PARTY-LICENSES.json](../../THIRD-PARTY-LICENSES.json)、[app/THIRD-PARTY-NOTICES.md](../../THIRD-PARTY-NOTICES.md)
- 架构与术语定义：[docs/Nookrel-PRD.md](../../../docs/Nookrel-PRD.md)、[docs/Nookrel-Implementation-Plan.md](../../../docs/Nookrel-Implementation-Plan.md)、[app/docs/architecture/glossary.json](../architecture/glossary.json)、[app/docs/architecture/licensing.json](../architecture/licensing.json)

## 4. 界面入口与资源归属核对摘要

| 入口区域 | 面向角色 | 主要资源归属 |
| --- | --- | --- |
| 顶部 4 个主导航（项目、进展、动态、我自己 — `Projects / Progress / Activity / Mine`） | 全部已登录成员（按项目授权裁剪） | 项目工作区、进展汇总与任务视图、项目动态、个人待办与协作视图 |
| 头像菜单 — 个人设置（资料、语言偏好、会话管理、密码修改） | 全部已登录人类成员 | 本人账户资料、界面语言（`zh-CN`/`en`）、本人活动会话 |
| 头像菜单 — 系统设置（基础与加密 SMTP 配置、成员与邀请、AI 模型与配额、Agent 与开放 API、自动化与 Webhook、导入导出与回收站、备份恢复、运行状态与审计） | 仅根管理员（普通成员访问管理接口返回 `403`） | 唯一根团队成员、外部加密凭据、全局存储与备份策略、12 项监控与审计日志 |
| 运行状态与关于页 — 许可与对应源码入口 | 已登录成员 / 根管理员 | 当前构建版本摘要（`0.3.0`）、GNU AGPL-3.0-only 许可、[SOURCE-DISTRIBUTION.md](../../SOURCE-DISTRIBUTION.md) 与第三方归属声明 |

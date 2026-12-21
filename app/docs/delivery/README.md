# Nookrel 交付材料总索引（PRD §15.3 / T159）

本目录汇总 Nookrel（`0.1.0`，Schema `V068`，单进程单端口自托管协作工作台）按 PRD 第 15.3 节与第 14.3 节要求编制的全部交付说明、运维故障处置手册及最终实测报告目录。所有命令、接口路径、环境变量与产物摘要均与当前代码仓库及实测产物严格一致，且不包含任何明文密钥或敏感凭据。

## 1. PRD §15.3 交付材料对照索引

| 序号 | PRD §15.3 类别 | 文档入口 | 核心覆盖内容 | 责任角色 |
| --- | --- | --- | --- | --- |
| 01 | 程序与镜像 | [01-artifacts-and-manifests.md](./01-artifacts-and-manifests.md) | Linux `amd64`/`arm64` 单文件可执行程序、多架构单容器镜像（`<= 80 MiB`）、SHA-256 校验清单、构建清单、`T151` 回退基线与 `T160` 候选冻结槽位 | 发布与运维负责人 |
| 02 | 部署与运维手册 | [02-deployment-and-operations.md](./02-deployment-and-operations.md) | `systemd`、单容器 `docker run`、单服务 `docker compose` v2 三种离线部署方式、配置优先级（`ENV > 文件 > 默认`）、TLS 与可信代理、初始化、单核配额、持久卷、`migrate-volume`、升级回退与备份恢复 | 系统管理员 / 运维负责人 |
| 03 | 应用、权限、字段与兼容说明 | [03-app-permissions-fields-compat.md](./03-app-permissions-fields-compat.md) | 4 个主导航与 7 个项目标签、头像菜单角色可见性矩阵、结构化表字段与公式目录、工作簿兼容边界清单、CSV/XLSX 导入错误码与测试样本集 | 产品 / 应用管理员 |
| 04 | 双语本地化与术语表 | [04-bilingual-i18n-and-glossary.md](./04-bilingual-i18n-and-glossary.md) | `zh-CN` / `en` 双语资源清单（2,164 对键 + 4 个按需分包模块）、194 条统一术语表、零缺失检查说明与 `T153`/`T155` 双语验收索引 | 前端 / 本地化负责人 |
| 05 | 外部接口、MCP、Agent 与 Webhook | [05-api-mcp-agents-webhooks.md](./05-api-mcp-agents-webhooks.md) | REST API v1（OpenAPI 3.1.0）、远程 MCP Streamable HTTP（78 工具）、API Key/MCP/OAuth 2.1 授权与撤销、Agent 派单领取交付规范、Webhook 签名重试与联调证据 | 集成 / 安全负责人 |
| 06 | 运行监控与 8 类故障处置手册 | [06-monitoring-and-fault-runbook.md](./06-monitoring-and-fault-runbook.md) | 12 项运行指标、7 类存储分类计量、75%/90%/安全只读分级告警、以及 PRD §14.3 全部 8 类故障（负责人、症状、处置方式、恢复验证） | 运维与安全值守负责人 |
| 07 | 运行费用、开源许可与源码获取 | [07-cost-licensing-and-source.md](./07-cost-licensing-and-source.md) | 运行费用构成与容量告警配置、GNU AGPL-3.0-only 许可义务、405 项第三方依赖归属（303 Cargo + 102 npm）、字体 OFL-1.1 声明与对应源码获取入口 | 法务合规 / 运维负责人 |
| 08 | 最终实测报告目录 | [final-reports/README.md](./final-reports/README.md) | `T160` 冻结候选清单槽位、`T161–T181`（A01–A21）、`T182–T188`（A22–A28）、`T189–T193` 综合样例、`T194` 终审核对与 `T195` 独立复装签收目录（附实施期前置参考索引） | 验收与质量负责人 |

## 2. 推荐阅读顺序

1. **首次自托管部署（全新隔离主机）**：按顺序阅读 [01-artifacts-and-manifests.md](./01-artifacts-and-manifests.md) -> [02-deployment-and-operations.md](./02-deployment-and-operations.md) -> [06-monitoring-and-fault-runbook.md](./06-monitoring-and-fault-runbook.md)。
2. **团队日常使用与权限配置**：阅读 [03-app-permissions-fields-compat.md](./03-app-permissions-fields-compat.md) 与 [04-bilingual-i18n-and-glossary.md](./04-bilingual-i18n-and-glossary.md)。
3. **外部 Agent / REST / MCP / Webhook 集成**：阅读 [05-api-mcp-agents-webhooks.md](./05-api-mcp-agents-webhooks.md)。
4. **合规审计、预算规划与最终验收签收**：阅读 [07-cost-licensing-and-source.md](./07-cost-licensing-and-source.md) 与 [final-reports/README.md](./final-reports/README.md)。

## 3. 随仓打包、许可与架构上游文件

- 打包与部署模板：[app/packaging/Dockerfile](../../packaging/Dockerfile)、[app/packaging/docker-compose.yml](../../packaging/docker-compose.yml)、[app/packaging/systemd/install.sh](../../packaging/systemd/install.sh)、[app/packaging/systemd/nookrel.service](../../packaging/systemd/nookrel.service)
- 许可与对应源码：[app/LICENSE](../../LICENSE)、[app/SOURCE-DISTRIBUTION.md](../../SOURCE-DISTRIBUTION.md)、[app/THIRD-PARTY-LICENSES.json](../../THIRD-PARTY-LICENSES.json)、[app/THIRD-PARTY-NOTICES.md](../../THIRD-PARTY-NOTICES.md)
- 架构、术语与预算基线：[app/docs/architecture/glossary.json](../architecture/glossary.json)、[app/docs/architecture/licensing.json](../architecture/licensing.json)、[app/docs/conditions/budget.json](../conditions/budget.json)、[app/docs/conditions/T004-外部条件与预算登记.md](../conditions/T004-外部条件与预算登记.md)

## 4. 界面入口与资源归属核对摘要

| 入口区域 | 面向角色 | 主要资源归属 |
| --- | --- | --- |
| 顶部 4 个主导航（项目、进展、动态、我自己 — `Projects / Progress / Activity / Me`） | 全部已登录成员（按项目授权裁剪） | 项目工作区、进展汇总与任务视图、项目动态、个人待办与协作视图 |
| 头像菜单 — 个人设置（资料、语言偏好、会话管理、密码修改） | 全部已登录人类成员 | 本人账户资料、界面语言（`zh-CN`/`en`）、本人活动会话 |
| 头像菜单 — 工作区管理（成员与邀请、模型与配额、Agent 与凭据、Webhook、备份恢复、运行状态与审计） | 仅根管理员（普通成员访问管理接口返回 `403`） | 唯一根团队成员、外部凭据、全局存储与备份策略、12 项监控与审计日志 |
| 运行状态与关于页 — 许可与对应源码入口 | 已登录成员 / 根管理员 | 当前构建版本摘要、GNU AGPL-3.0-only 许可、[SOURCE-DISTRIBUTION.md](../../SOURCE-DISTRIBUTION.md) 与 405 项第三方归属 |

# Nookrel 最终实测报告目录（PRD §15.3#4a / T160–T195）

本目录是 Nookrel 最终交付阶段（`T160` 候选冻结 -> `T161–T188` 28 项端到端验收 -> `T189–T193` 综合样例 -> `T194` 终审核对 -> `T195` 独立复装签收）的统一实测报告归档入口。

> **严格边界声明**：
> 1. 下方第 1 节至第 4 节为 **最终冻结候选版本（`T160` 产出）** 的正式报告槽位，须由 `T160–T195` 对**同一冻结候选构建**逐一实测填报，**严禁**以实施期（`T001–T159`）的阶段性证据替代最终验收报告。
> 2. 第 5 节仅索引实施期前置验证基线（`T152–T159`），供 `T160` 冻结核对与回归对照使用。

---

## 1. 冻结候选版本清单（`T160` 尝试 7 — `NK-RC-20261219-07`）

| 项目 | 状态 | 目标归档位置 / 说明 |
| --- | --- | --- |
| 唯一生效候选标识（`candidate_id`） | **`NK-RC-20261219-07`** | `source_digest=dfb5456f174c6d0f5aae596ff4a7edc67af8f8bb1c66aaaccd515e073ae1463f`（`crates_sha=207eb8c2...`）；双架构二进制（`c0e87aeb...` `41.17 MiB` / `f9222168...` `34.96 MiB`）与双架构容器镜像（`0af052f7...` `47.36 MiB` / `4d5dec09...` `47.10 MiB`，均 `<= 80 MiB`）内嵌程序 1:1 一致 |
| 已废止历史候选（Revoked） | **`NK-RC-20261219-01` / `02` / `03` / `04` / `05` / `06`（均已废止 / REVOKED）** | `01`（`T162` 网页 Agent 映射）、`02`（`T165` 文档历史与一致性）、`03`（`T171` Excel 16.0 OOXML 导出）、`04`（`T172` 非 ASCII 文件名 `Content-Disposition` Panic `DEF-T172-01`）、`05`（`T174` 报表金额重复累加与重算 `report_binding` 同步缺口 `DEF-T174-01`）、`06`（会话 08 审计 P1 `DEF-S08-AUDIT-01`：`project_templates.rs:1582-1591` 复制记录遗漏 `sync_record_typed_indexes_v2`，归档 `frozen-candidate-v6/`）均仅保留作历史审计备查 |
| 累计全量回归报告（零跳过） | **PASS（`465/465`，`REC-T160-1297`）** | Rust `:ro` 194 套件 `290/290`（含新增 `t160_v7_copy_project_typed_index_regression`）+ Clippy `-D warnings` `0` 告警 + Web `svelte-check` / Vitest `62/62` / 隔离 `vite build` `93/93` 字节级一致 + Playwright+axe `3/3` + 客户端/压测工具 `110/110`（`0` 跳过、`0` 失败、`0` axe 违规） |
| 锁定依赖摘要（405 项） | **已核验（`nk-license-check ok`）** | `Cargo.lock` (`72c9c7ab...`, 303 项) + `package-lock.json` (`756d6af6...`, 102 项) |
| 冻结产物清单与 `SHA256SUMS.txt` | **已冻结（见 `MANIFEST.json` / `SHA256SUMS.txt`）** | `.nk-work/T160/frozen-candidate-v7/MANIFEST.json`、`.nk-work/T160/frozen-candidate-v7/SHA256SUMS.txt` 与 EC-01 只读镜像 `/home/debian/nookrel-build/frozen-candidates/NK-RC-20261219-07/`，详见 [01-artifacts-and-manifests.md](../01-artifacts-and-manifests.md) |

---

## 2. 独立端到端验收报告（`T161–T188` / `A01–A28` — 已全部通过，`NK-RC-20261219-07`）

### 2.1 核心业务、协同、工作簿与灾备验收（`T161–T181` / `A01–A21`）

| 任务 | 验收项 | 覆盖主题 | 报告状态 |
| --- | --- | --- | --- |
| `T161` | `A01` | 免邮件初始化、双标识登录与密码重置 | `PASS`（报告 (`.nk-work/T161/evidence-v7/t161-a01-dual-report.md`)） |
| `T162` | `A02` | 双私有项目权限与网页/接口 Agent 越权零泄露 | `PASS`（报告 (`.nk-work/T162/evidence-v7/t162-a02-dual-report.md`)） |
| `T163` | `A03` | 项目主页布局、双表视图固定、模板复制与归档恢复 | `PASS`（报告 (`.nk-work/T163/evidence-v6/t163-a03-dual-report.md`)） |
| `T164` | `A04` | 跨时区重复任务、三视图一致与进度复算 | `PASS`（报告 (`.nk-work/T164/evidence-v6/t164-a04-dual-report.md`)） |
| `T165` | `A05` | 含图中文文档导入、选区 AI 改写、引用评论、恢复与导出 | `PASS`（报告 (`.nk-work/T165/evidence-v6/t165-a05-dual-report.md`)） |
| `T166` | `A06` | 粘贴含重复编号、空值、日期、货币与前导零的区域，预检修正提交并按批次撤销 | `PASS`（报告 (`.nk-work/T166/evidence-v5/t166-a06-dual-report.md`)） |
| `T167` | `A07` | 同表配置五种视图、表单新增、个人筛选隔离与看板拖动更新 | `PASS`（报告 (`.nk-work/T167/evidence-v5/t167-a07-dual-report.md`)） |
| `T168` | `A08` | 供应商与资产双向关联、改名转移、删除恢复、循环公式检测与受限聚合防推知 | `PASS`（报告 (`.nk-work/T168/evidence-v5/t168-a08-dual-report.md`)） |
| `T169` | `A09` | AI 生成表结构、公式与自动填充，预览先于写入、重复幂等、人工修改保护与单项重试 | `PASS`（报告 (`.nk-work/T169/evidence-v5/t169-a09-dual-report.md`)） |
| `T170` | `A10` | 同一 XLSX 存档、导入结构化表、编辑工作簿，导出后再导入逐项校验 | `PASS`（报告 (`.nk-work/T170/evidence-v5/t170-a10-dual-report.md`)） |
| `T171` | `A11` | 第 08 节复杂公式、样式、图表、透视与不支持对象对照参考环境往返验证 | `PASS`（报告 (`.nk-work/T171/evidence-v5/t171-a11-dual-report.md`)） |
| `T172` | `A12` | 大文件分片中断续传、解析失败样本、中文检索与撤权后阻断获取 | `PASS`（报告 (`.nk-work/T172/evidence-v4/t172-a12-dual-report.md`)） |
| `T173` | `A13` | 切换两个自有模型并制造能力缺失、超时、额度耗尽与附件诱导拦截（常规办公可用） | `PASS`（报告 (`.nk-work/T173/evidence-v3/t173-a13-dual-report.md`)） |
| `T174` | `A14` | AI 从收支记录生成报告和任务，确认前修改来源使旧计划失效并重算复核 | `PASS`（报告 (`.nk-work/T174/evidence-v3/t174-a14-dual-report.md`)） |
| `T175` | `A15` | 网页、REST、MCP 令牌及 OAuth 2.1 接入、轮换撤销与在途/排队提交拒绝 | `PASS`（报告 (`.nk-work/T175/evidence-v2/t175-a15-dual-report.md`)） |
| `T176` | `A16` | 指派续费任务，模拟离线、重复领取、过期、退回重交与审核通过后打开成果 | `PASS`（报告 (`.nk-work/T176/evidence-v2/t176-a16-dual-report.md`)） |
| `T177` | `A17` | 离线状态下外部 Agent 读写数据表/工作簿并提交报告 | `PASS`（报告 (`.nk-work/T177/evidence-v2/t177-a17-dual-report.md`)） |
| `T178` | `A18` | 多人/Agent 并发争用、编辑权过期与草稿恢复 | `PASS`（报告 (`.nk-work/T178/evidence-v2/t178-a18-dual-report.md`)） |
| `T179` | `A19` | Webhook 重复投递、超时中断、重试与部分写入回滚 | `PASS`（报告 (`.nk-work/T179/evidence-v2/t179-a19-dual-report.md`)） |
| `T180` | `A20` | Tower 预演迁移、重复导入幂等与撤回保护 | `PASS`（报告 (`.nk-work/T180/evidence-v2/t180-a20-dual-report.md`)） |
| `T181` | `A21` | 项目删除恢复、项目整包导出与隔离全站灾备恢复 | `PASS`（报告 (`.nk-work/T181/evidence-v2/t181-a21-dual-report.md`)） |

### 2.2 质量、双语、低配、耐久、安全与边界验收（`T182–T188` / `A22–A28`）

| 任务 | 验收项 | 覆盖主题 | 报告状态 |
| --- | --- | --- | --- |
| `T182` | `A22` | 复验安全隔离、跨浏览器、无障碍、容量与性能预算、低配挑战、双部署耐久（**业主书面授权 4h：`user-authorized-2026-12-20-4h-t182`**，原生 `14,726s` / 容器 `15,169s`）、四组合回退恢复（QEMU ARM64 VM + `linux/arm64` 容器）、8 类故障与双语全流程 | `PASS`（报告 (`.nk-work/T182/evidence/t182-a22-dual-report.md`)） |
| `T183` | `A23` | 无模型/无邮件/无 Tower 纯常规办公 + 外部 Agent 独立接入 | `PASS`（报告 (`.nk-work/T183/evidence/t183-a23-dual-report.md`)） |
| `T184` | `A24` | 团队建项权与项目访问权分离（内置 AI 与三种范围外部 Agent） | `PASS`（报告 (`.nk-work/T184/evidence/t184-a24-dual-report.md`)） |
| `T185` | `A25` | 预授权限额自动提交、超额拆分、拒绝零写入与退回留痕 | `PASS`（报告 (`.nk-work/T185/evidence/t185-a25-dual-report.md`)） |
| `T186` | `A26` | 脱敏表共享与撤权后上传会话/历史下载阻断 | `PASS`（报告 (`.nk-work/T186/evidence/t186-a26-dual-report.md`)） |
| `T187` | `A27` | 备份后撤权再恢复旧备份不复活旧身份/旧外发规则 + 索引重建 | `PASS`（报告 (`.nk-work/T187/evidence/t187-a27-dual-report.md`)） |
| `T188` | `A28` | 顶层任务进度率（50% -> 0% -> 暂无任务）与排除项下钻隔离 | `PASS`（报告 (`.nk-work/T188/evidence/t188-a28-dual-report.md`)） |

---

## 3. 连续综合样例报告（`T189–T193` — 已全部通过，`NK-RC-20261219-07`）

基于 `T160` 同一冻结候选 `NK-RC-20261219-07` 连续执行（原生/容器各自独立连续样本）：

- `T189`：三设备多甲方初始化、跳过重复项、三通道与低风险预授权配置 — `PASS`（报告 (`.nk-work/T189/evidence/t189-dual-report.md`)）
- `T190`：初始费用核对（30/40 -> 移转后 10/60，总额恒定 70 美元）— `PASS`（报告 (`.nk-work/T190/evidence/t190-dual-report.md`)）
- `T191`：Agent 领取检查任务、两遍续费检查幂等性与报告范围隔离 — `PASS`（报告 (`.nk-work/T191/evidence/t191-dual-report.md`)）
- `T192`：待审更新计划、旧提交拒绝、重算 75 美元与任务批次精准回滚 — `PASS`（报告 (`.nk-work/T192/evidence/t192-dual-report.md`)）
- `T193`：三通道撤权、单独授权报告下载阻断与在途排队写入拦截 — `PASS`（报告 (`.nk-work/T193/evidence/t193-dual-report.md`)）

---

## 4. 交付终审与独立复装签收（`T194–T195` — 已全部通过，`NK-RC-20261219-07`）

### 4.1 `T194` 最终交付材料清点核对项（t194-audit-report.md (`.nk-work/T194/evidence/t194-audit-report.md`) — `PASS 7/7`）

- [x] `T001–T193` 全部具备有效通过证据且台账与追踪表一致（详见根目录 `Nookrel-Progress.md` 与 `Nookrel-Traceability.md`）。
- [x] `A01–A28` 与 `T189–T193` 全部出自 `T160` 同一冻结候选标识 `NK-RC-20261219-07`。
- [x] PRD §15.3 全部材料齐全：[01 产物](../01-artifacts-and-manifests.md)、[02 运维](../02-deployment-and-operations.md)、[03 应用与兼容](../03-app-permissions-fields-compat.md)、[04 双语与术语](../04-bilingual-i18n-and-glossary.md)、[05 接口与 Agent](../05-api-mcp-agents-webhooks.md)、[06 监控与故障手册](../06-monitoring-and-fault-runbook.md)、[07 费用与许可](../07-cost-licensing-and-source.md)。
- [x] 无失效链接、无未测项、无明文密钥泄露（`nk-secret-scan` 命中为 `0`）、无未关闭阻断缺陷。业主书面授权偏离（`T157` 6h、`T182` 4h、QEMU ARM64）均以业主书面授权为最终准则并如实披露。

### 4.2 `T195` 独立环境四组合复装签收（t195-signoff-report.md (`.nk-work/T195/evidence/t195-signoff-report.md`) — `READY_FOR_DELIVERY 4/4`）

- [x] 仅按交付说明在干净隔离环境复装 `native-amd64`、`native-arm64`、`container-amd64`、`container-arm64` 四组合。
- [x] 四组合 SHA-256 与 `T160` 清单 1:1 匹配；免邮件登录、建项、文档、两类表格、受控 Agent 写入与备份恢复（6/6 冒烟）全部通过。
- [x] 归档签收报告后标记“可交付”（`READY_FOR_DELIVERY`）并停止执行（不自动发布生产）。

---

## 5. 实施期前置实测证据索引（Pre-Freeze References — 不替代 `T161–T195`）

以下为实施阶段（`T152–T159`）已通过的阶段性验证证据目录，归档于本地 `.nk-work/`（根目录索引见 [evidence/README.md](../../../../evidence/README.md)）：

| 类别 | 实施期任务 | 归档路径 | 摘要 |
| --- | --- | --- | --- |
| 全站安全与权限隔离审查 | `T152` | `.nk-work/T152/` | 跨身份/项目/通道访问控制、附件/导出/历史/外发零泄露 |
| 双语跨浏览器与无障碍实测 | `T153` | `.nk-work/T153/` | `zh-CN`/`en` 桌面与窄屏浏览器、键盘、读屏、输入法与切换 |
| 性能压测基线与工具校准 | `T154` | `.nk-work/T154/` | 单核 1 GiB 无 Swap 基线、512 MiB/256 MiB 挑战与 1s 采样校准 |
| 启动、空闲、双语首屏与并发基线 | `T155` | `.nk-work/T155/` | 镜像 `<= 80 MB`、冷启动 `<= 2s`、10m 空闲、双语冷首屏与 100 成员混合读写 |
| 10 万行结构化表、万格粘贴与搜索 | `T156` | `.nk-work/T156/` | 100k 行 50 字段 5 索引 P95 达标、万格粘贴取消恢复、100k 对象 FTS 搜索 |
| 大文件、重作业、低配挑战与双部署连续耐久 | `T157` | `.nk-work/T157/` | 1 GiB 上传、重作业、512 MiB KVM / 256 MiB 容器挑战、双部署各连续 6 小时耐久（业主 2026-12-18 书面授权缩减自 72h 基线，以授权为准） |
| 四组合离线部署、迁移、回退与灾备 | `T158` | `.nk-work/T158/` | 原生/容器 x AMD64/ARM64 四组合 `V067 <-> V068` 回退与 DR（`RPO <= 4.12s`, `RTO <= 4.25s`） |
| 交付说明、3 形态重建与 8 类故障演练 | `T159` | `.nk-work/T159/` | 3 形态零代码重建、配置优先级与全部 8 类 PRD §14.3 故障演练 |

# Nookrel 串行实施台账（Progress Ledger）

- **需求基线**：[Nookrel-PRD.md](Nookrel-PRD.md)（SHA-256：`12F21B9862AB9BB51E3B0C0FC993E642F5C7BC4FB441ACB967C62D30D9663A66`）
- **实施计划**：[Nookrel-Implementation-Plan.md](Nookrel-Implementation-Plan.md)（SHA-256：`F3EA38C49BB6D53EEDA9E975DE4087E75FCBF19DCC7D6A3CF83E9398B2C63D78`）
- **会话计划**：[Nookrel-Session-Plan.md](Nookrel-Session-Plan.md)（SHA-256：`40A37AEC9A0D8B8728C125292E486CA9A122D00ED6B5049C2F262AE57B09EC1B`）
- **最终冻结候选**：`NK-RC-20261219-07`（Manifest SHA-256：`741d81974174d992a4fc3c4df2a5cf8e6bb55c162b6cec38da70e7ede55cb6bb`）
- **最终结论**：**`T001–T195` 全部通过（`READY_FOR_DELIVERY`）**，不自动发布生产。

> **业主书面授权准则声明**：
> - `T157` 连续耐久测试：PRD §14.2 默认 72h，依据业主 2026-12-18 书面授权执行原生/容器各连续 **6 小时**（证据：`.nk-work/T157/`）。
> - `T182`（`A22`）冻结候选耐久测试：依据业主书面授权 `user-authorized-2026-12-20-4h-t182` 执行原生 `14,726s` / 容器 `15,169s`（**4 小时**，各 8/8 通过，0 错误/0 OOM/0 重启，证据：`.nk-work/T182/evidence/t182-a22-dual-report.md`）。
> - ARM64 验证环境：在业主授权的 QEMU ARM64 Debian 13 虚拟机与 `linux/arm64` 加固容器上完成四组合部署、回退与复装。

## 1. 会话汇总（Sessions 01–09 / T001–T195）

| 会话 | 任务范围 | 数量 | 状态 | 关键产出与证据入口 |
| --- | --- | ---: | --- | --- |
| 01 | `T001–T029` | 29 | 通过 | 工程基线、AGPL-3.0 许可、双语基础、双部署、SQLite WAL/FTS5、认证、RBAC、Agent 身份、租约与草稿（`.nk-work/T001/`–`.nk-work/T029/`） |
| 02 | `T030–T053` | 24 | 通过 | 双语访客/登录、四主导航、项目主页、任务三视图、进展、动态、SSE 通知、个人工作台与文件中心（`.nk-work/T030/`–`.nk-work/T053/`） |
| 03 | `T054–T080` | 27 | 通过 | ProseMirror 文档、Markdown/DOCX/PDF、结构化表、双向虚拟网格、五视图、关联、公式与实时/快照引用（`.nk-work/T054/`–`.nk-work/T080/`） |
| 04 | `T081–T097` | 17 | 通过 | 独立 Excel 参考基准、同源 Rust/WASM 工作簿、28 项公式、图表、透视、OOXML 往返与关页后台计算（`.nk-work/T081/`–`.nk-work/T097/`） |
| 05 | `T098–T118` | 21 | 通过 | 导入导出、FTS5 检索、主页整合、六种模板、Tower 迁移、模型接入、AI 会话、嵌入与变更预览（`.nk-work/T098/`–`.nk-work/T118/`） |
| 06 | `T119–T138` | 20 | 通过 | 审批与预授权矩阵、受控写入、AI 全业务操作、REST v1、RMCP Streamable HTTP 与 OAuth 2.1（`.nk-work/T119/`–`.nk-work/T138/`） |
| 07 | `T139–T156` | 18 | 通过 | Agent 接单/审核、Webhook、自动化、回收站/导出、在线备份/隔离恢复、整卷迁移、安全/双语浏览器/性能基线（`.nk-work/T139/`–`.nk-work/T156/`） |
| 08 | `T157–T181` | 25 | 通过 | 授权耐久（6h）、四组合回退、3 形态重建、冻结 `NK-RC-20261219-07` 与 `A01–A21` 双部署报告（`.nk-work/T157/`–`.nk-work/T181/`） |
| 09 | `T182–T195` | 14 | 通过 | `A22–A28` 双部署报告（`T182` 授权 4h）、`T189–T193` 连续样例、`T194` 终审与 `T195` 四组合复装签收（`.nk-work/T182/`–`.nk-work/T195/`） |
| **合计** | **`T001–T195`** | **195** | **全部通过** | 完整索引见 [evidence/README.md](evidence/README.md) 与 [app/docs/delivery/final-reports/README.md](app/docs/delivery/final-reports/README.md) |

## 2. 最终候选 `NK-RC-20261219-07` 关键验收明细（`T161–T195`）

| 编号 | 验收项 | 状态 | 候选标识 | 最新有效证据 |
| --- | --- | --- | --- | --- |
| `T161` | `A01` | 通过 | `NK-RC-20261219-07` | `.nk-work/T161/evidence-v7/t161-a01-dual-report.md` |
| `T162` | `A02` | 通过 | `NK-RC-20261219-07` | `.nk-work/T162/evidence-v7/t162-a02-dual-report.md` |
| `T163` | `A03` | 通过 | `NK-RC-20261219-07` | `.nk-work/T163/evidence-v6/t163-a03-dual-report.md` |
| `T164` | `A04` | 通过 | `NK-RC-20261219-07` | `.nk-work/T164/evidence-v6/t164-a04-dual-report.md` |
| `T165` | `A05` | 通过 | `NK-RC-20261219-07` | `.nk-work/T165/evidence-v6/t165-a05-dual-report.md` |
| `T166` | `A06` | 通过 | `NK-RC-20261219-07` | `.nk-work/T166/evidence-v5/t166-a06-dual-report.md` |
| `T167` | `A07` | 通过 | `NK-RC-20261219-07` | `.nk-work/T167/evidence-v5/t167-a07-dual-report.md` |
| `T168` | `A08` | 通过 | `NK-RC-20261219-07` | `.nk-work/T168/evidence-v5/t168-a08-dual-report.md` |
| `T169` | `A09` | 通过 | `NK-RC-20261219-07` | `.nk-work/T169/evidence-v5/t169-a09-dual-report.md` |
| `T170` | `A10` | 通过 | `NK-RC-20261219-07` | `.nk-work/T170/evidence-v5/t170-a10-dual-report.md` |
| `T171` | `A11` | 通过 | `NK-RC-20261219-07` | `.nk-work/T171/evidence-v5/t171-a11-dual-report.md` |
| `T172` | `A12` | 通过 | `NK-RC-20261219-07` | `.nk-work/T172/evidence-v4/t172-a12-dual-report.md` |
| `T173` | `A13` | 通过 | `NK-RC-20261219-07` | `.nk-work/T173/evidence-v3/t173-a13-dual-report.md` |
| `T174` | `A14` | 通过 | `NK-RC-20261219-07` | `.nk-work/T174/evidence-v3/t174-a14-dual-report.md` |
| `T175` | `A15` | 通过 | `NK-RC-20261219-07` | `.nk-work/T175/evidence-v2/t175-a15-dual-report.md` |
| `T176` | `A16` | 通过 | `NK-RC-20261219-07` | `.nk-work/T176/evidence-v2/t176-a16-dual-report.md` |
| `T177` | `A17` | 通过 | `NK-RC-20261219-07` | `.nk-work/T177/evidence-v2/t177-a17-dual-report.md` |
| `T178` | `A18` | 通过 | `NK-RC-20261219-07` | `.nk-work/T178/evidence-v2/t178-a18-dual-report.md` |
| `T179` | `A19` | 通过 | `NK-RC-20261219-07` | `.nk-work/T179/evidence-v2/t179-a19-dual-report.md` |
| `T180` | `A20` | 通过 | `NK-RC-20261219-07` | `.nk-work/T180/evidence-v2/t180-a20-dual-report.md` |
| `T181` | `A21` | 通过 | `NK-RC-20261219-07` | `.nk-work/T181/evidence-v2/t181-a21-dual-report.md` |
| `T182` | `A22` | 通过 | `NK-RC-20261219-07` | `.nk-work/T182/evidence/t182-a22-dual-report.md`（授权 4h + QEMU ARM64） |
| `T183` | `A23` | 通过 | `NK-RC-20261219-07` | `.nk-work/T183/evidence/t183-a23-dual-report.md` |
| `T184` | `A24` | 通过 | `NK-RC-20261219-07` | `.nk-work/T184/evidence/t184-a24-dual-report.md` |
| `T185` | `A25` | 通过 | `NK-RC-20261219-07` | `.nk-work/T185/evidence/t185-a25-dual-report.md` |
| `T186` | `A26` | 通过 | `NK-RC-20261219-07` | `.nk-work/T186/evidence/t186-a26-dual-report.md` |
| `T187` | `A27` | 通过 | `NK-RC-20261219-07` | `.nk-work/T187/evidence/t187-a27-dual-report.md` |
| `T188` | `A28` | 通过 | `NK-RC-20261219-07` | `.nk-work/T188/evidence/t188-a28-dual-report.md` |
| `T189` | 综合样例 1 | 通过 | `NK-RC-20261219-07` | `.nk-work/T189/evidence/t189-dual-report.md` |
| `T190` | 综合样例 2 | 通过 | `NK-RC-20261219-07` | `.nk-work/T190/evidence/t190-dual-report.md` |
| `T191` | 综合样例 3 | 通过 | `NK-RC-20261219-07` | `.nk-work/T191/evidence/t191-dual-report.md` |
| `T192` | 综合样例 4 | 通过 | `NK-RC-20261219-07` | `.nk-work/T192/evidence/t192-dual-report.md` |
| `T193` | 综合样例 5 | 通过 | `NK-RC-20261219-07` | `.nk-work/T193/evidence/t193-dual-report.md` |
| `T194` | 终审核对 | 通过 | `NK-RC-20261219-07` | `.nk-work/T194/evidence/t194-audit-report.md`（7/7） |
| `T195` | 复装签收 | 通过 | `NK-RC-20261219-07` | `.nk-work/T195/evidence/t195-signoff-report.md`（4/4, 6/6） |

## 3. 交付收尾修复记录（2026-12-21）

| 修复项 | 文件 | 说明 |
| --- | --- | --- |
| CI 前端测试命令 | [.github/workflows/ci-and-release.yml](.github/workflows/ci-and-release.yml) | `npm run test:run` 修正为 `npm run test`（与 `app/web/package.json` 一致） |
| Compose 健康检查 | [docker-compose.yml](docker-compose.yml)、[app/packaging/docker-compose.yml](app/packaging/docker-compose.yml) | 补齐显式 `healthcheck:`（调用 `/usr/local/bin/nookrel --healthcheck http://127.0.0.1:8080/health/ready`） |
| 交付文档与链接同步 | [app/docs/delivery/final-reports/README.md](app/docs/delivery/final-reports/README.md) 及 `03/04/05/07/README.md` | 同步 `T161–T195` 为 `PASS`，修复全部 32 处失效相对链接 |
| 根目录交接与证据索引 | `Nookrel-Progress.md`、`Nookrel-Traceability.md`、`Nookrel-Handoff.md`、`evidence/README.md` | 补齐会话计划 §3 要求并如实记录业主授权准则 |

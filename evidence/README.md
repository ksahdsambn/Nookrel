# Nookrel 验收证据根目录索引（`evidence/`）

本目录作为 [Nookrel-Session-Plan.md](../Nookrel-Session-Plan.md) §3 要求的根目录 `evidence/` 入口，统一索引全部 `T001–T195` 实施与验收证据。

因完整原始日志、压测采样与构建镜像归档体积较大，实际证据文件保存在本地忽略目录 `.nk-work/` (`.nk-work/`)（已在 `.gitignore` 中排除，避免污染开源代码仓库）。

## 快速入口

- **冻结候选清单（`NK-RC-20261219-07`）**：`.nk-work/T160/frozen-candidate-v7/`
- **28 项端到端验收报告（`T161–T188` / `A01–A28`）**：详见 [app/docs/delivery/final-reports/README.md](../app/docs/delivery/final-reports/README.md)
- **连续综合样例（`T189–T193`）**：T189 (`.nk-work/T189/evidence/t189-dual-report.md`)、T190 (`.nk-work/T190/evidence/t190-dual-report.md`)、T191 (`.nk-work/T191/evidence/t191-dual-report.md`)、T192 (`.nk-work/T192/evidence/t192-dual-report.md`)、T193 (`.nk-work/T193/evidence/t193-dual-report.md`)
- **终审核对（`T194`）**：`.nk-work/T194/evidence/t194-audit-report.md`（`PASS 7/7`）
- **四组合干净复装签收（`T195`）**：`.nk-work/T195/evidence/t195-signoff-report.md`（`READY_FOR_DELIVERY 4/4`）
- **实施期基线参考（原 `evidence/baseline-2026-12-13/` 映射）**：
  - `T004` 外部条件与预算：`.nk-work/T004/`
  - `T094` / `T096` / `T102` 导入导出与 Excel 往返：`.nk-work/T094/`、`.nk-work/T096/`、`.nk-work/T102/`
  - `T129–T146` REST / MCP / Agent / Webhook / 自动化：`.nk-work/T129/` – `.nk-work/T146/`
  - `T152–T159` 安全、双语浏览器、压测、授权 6h 耐久、回退与故障演练：`.nk-work/T152/` – `.nk-work/T159/`

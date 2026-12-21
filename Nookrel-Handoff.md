# Nookrel 最终交接与签收快照（Handoff Snapshot）

| 项目 | 内容 |
| --- | --- |
| **身份与版本** | 最终交接（Session 09 完成并补齐根目录协议文档）；日期：`2026-12-21`；根路径：`D:\codex\Nookrel`；分支：`main`；基线提交：`5389581`；PRD SHA-256：`3C7DCFFB1933BBA68E1E048904227EA9FA3F9F68A65CECC49F170EECEF48CB45`；实施计划 SHA-256：`EAC8D17761C5C7B560AA451E32675255DC6E61F2859BFC0831D0B1A21B405EB4`；会话计划 SHA-256：`5EFF5AE4E90A4DE32375477E6E2715632EAE9F97FC6783F67CBDCBEFFD696767`；冻结候选：**`NK-RC-20261219-07`**（Manifest SHA-256：`741d81974174d992a4fc3c4df2a5cf8e6bb55c162b6cec38da70e7ede55cb6bb`） |
| **进度边界** | 连续通过：**`T001–T195`（195/195）**；当前编号：`T195`；状态：**通过（`READY_FOR_DELIVERY`）**；首个待做动作：无（已签收终止调度）；允许的最后编号：`T195`；应使用提示词：无 |
| **执行锁状态** | 按 [Nookrel-Session-Plan.md](Nookrel-Session-Plan.md) §3 规定，在 `T195` 签收归档核验完成后已释放执行锁（`RELEASED_AFTER_T195_SIGNOFF`），不保留陈旧的 `Nookrel-Execution.lock` |
| **工作区摘要** | 2026-12-21 收尾修复：(1) [.github/workflows/ci-and-release.yml](.github/workflows/ci-and-release.yml) 修正 `npm run test:run` → `npm run test`；(2) [docker-compose.yml](docker-compose.yml) 与 [app/packaging/docker-compose.yml](app/packaging/docker-compose.yml) 补齐显式 `healthcheck:`；(3) 同步 [app/docs/delivery/final-reports/README.md](app/docs/delivery/final-reports/README.md) 并修复 `app/docs/delivery/*.md` 中全部 32 处失效相对链接；(4) 补齐根目录 `Nookrel-Progress.md`、`Nookrel-Traceability.md`、`Nookrel-Handoff.md` 与 `evidence/README.md` |
| **验证摘要** | 冻结候选 `NK-RC-20261219-07`：`T161–T188`（`A01–A28`）**28/28 PASS**；`T189–T193` 连续综合样例 **5/5 PASS**；`T194` 终审核对 **7/7 PASS**；`T195` 四组合复装签收 **4/4 PASS（6/6 冒烟）**；链接与配置静态校验见本轮收尾检查 |
| **外部状态** | 隔离测试环境已收尾且无待处理生产副作用；不自动发布生产；远端授权构建机（IP 已脱敏）仅保留历史冻结产物与构建缓存；不包含任何明文凭据或密钥 |
| **业主书面授权偏离** | **以业主书面授权为最终准则**：(1) `T157` 双部署耐久按业主 2026-12-18 书面授权执行各 **6 小时**；(2) `T182`（`A22`）冻结候选耐久按 `user-authorized-2026-12-20-4h-t182` 执行各 **4 小时**（原生 `14,726s` / 容器 `15,169s`，8/8 通过）；(3) ARM64 验证在 QEMU ARM64 Debian 13 虚拟机与 `linux/arm64` 加固容器完成 |
| **恢复与证据核验** | 台账：[Nookrel-Progress.md](Nookrel-Progress.md)；追踪表：[Nookrel-Traceability.md](Nookrel-Traceability.md)；证据索引：[evidence/README.md](evidence/README.md)；最终报告目录：[app/docs/delivery/final-reports/README.md](app/docs/delivery/final-reports/README.md)；原始证据归档：`.nk-work/T001`–`.nk-work/T195`（被 `.gitignore` 忽略，本地保留） |
| **调度结果** | **`已签收`（终止调度，不自动发布生产）** |

## 四组合冻结产物摘要（`NK-RC-20261219-07`）

| 产物 | 字节数 | SHA-256 |
| --- | ---: | --- |
| `binaries/nookrel-linux-amd64` | 43,172,456 | `c0e87aebd1a094de1e5b4b5f695f97705c625a14b5631aa46e1ecf27dc0e9ead` |
| `binaries/nookrel-linux-arm64` | 36,658,216 | `f9222168631b3e4eb97ecf306b9212d7ab4ccb7fcfb3e460eb1b3357c5f09163` |
| `docker-images/nookrel-docker-amd64.tar.gz` | 49,664,631 | `0af052f78751269d4d1c87692a452981d65c913905dcaebf10aac04140229b2d` |
| `docker-images/nookrel-docker-arm64.tar.gz` | 49,390,411 | `4d5dec0903031175158eeee800a87c0f5699eda1f562e65be7a4fd19657d4638` |

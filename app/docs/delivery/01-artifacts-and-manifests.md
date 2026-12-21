# 01. 交付产物、架构矩阵与校验清单（PRD §15.3#1a / §13.3）

本文档登记 Nookrel 双架构原生单文件可执行程序与多架构单容器镜像的离线分发规格、当前已验证构建清单（`T158` 基线）、前版回退归档（`T151` 基线），以及面向 `T160` 最终验收候选冻结的保留槽位。

## 1. 四组合离线交付矩阵

Nookrel 以“单进程、单端口、内嵌压缩前端静态资源、内嵌 SQLite 3.55.0”方式交付，目标主机与容器内**零编译依赖**（无 `rustc`、`cargo`、`gcc`、`node`、`npm`、`cmake`、`make`、`curl`）。同一 CPU 架构下，原生单文件程序与单容器镜像内 `/usr/local/bin/nookrel` 必须保持 **1:1 字节级 SHA-256 一致**。

| 组合编号 | 部署形态 | 目标架构 / 平台 | 运行基座与约束 | 体积上限 |
| --- | --- | --- | --- | --- |
| Combo 1 | Linux 原生单文件 + `systemd` | `x86_64-unknown-linux-gnu` (`EM_X86_64`) | Debian 13 (trixie) 及 glibc 兼容 Linux，非特权用户 `nookrel` | 单二进制，无外部运行库打包依赖 |
| Combo 2 | Linux 原生单文件 + `systemd` | `aarch64-unknown-linux-gnu` (`EM_AARCH64`) | Debian 13 (trixie) 及 glibc 兼容 Linux，非特权用户 `nookrel` | 单二进制，无外部运行库打包依赖 |
| Combo 3 | 单容器镜像（离线 `docker load`） | `linux/amd64` | `debian:trixie-slim` + `ca-certificates` + `tzdata`，UID `1000:1000`，`--read-only`，`--cap-drop=ALL` | 压缩 tar.gz `<= 80 MiB` (`83,886,080 B`) |
| Combo 4 | 单容器镜像（离线 `docker load`） | `linux/arm64` | `debian:trixie-slim` + `ca-certificates` + `tzdata`，UID `1000:1000`，`--read-only`，`--cap-drop=ALL` | 压缩 tar.gz `<= 80 MiB` (`83,886,080 B`) |

## 2. 当前已验证构建清单（`T158` 基线 — 实施期最新通过构建）

- **应用版本**：`nookrel 0.1.0 (default_locale=zh-CN, sqlite=3.55.0)`
- **数据库迁移版本**：`V068`（向前兼容 `V067` 读取与无损回退）
- **内嵌前端入口资源**：`index-C8BDq3O5.js`（预压缩 `.br` / `.gz` 内嵌于二进制）
- **源码打包摘要（`source_digest_sha256`）**：`465f2742246c655c8ac643badcd78b600c1ce8dc50ab2e818070b3ab506755a6`
- **构建时间戳（UTC）**：`2026-12-18T18:07:45.797Z`
- **编译工具链**：Rust `1.100.1`（release thin-LTO，锁定 `app/Cargo.lock`）+ Node `24.23.0` / npm `11.21.3`（锁定 `app/web/package-lock.json`）

| 产物文件名 | 组合 | 大小（字节 / MiB） | 产物 SHA-256 | 内嵌 `/usr/local/bin/nookrel` SHA-256 | 关键校验结果 |
| --- | --- | --- | --- | --- | --- |
| `nookrel-t158-linux-amd64` | 原生 AMD64 | `43,039,464` (`41.05 MiB`) | `a68dba3dca7513897d6f7b3cef29cd2b26bcd3f8043956ba6958df3c18181749` | — | `EM_X86_64`，离线 `systemd` + 内核重启实测通过 |
| `nookrel-t158-linux-arm64` | 原生 ARM64 | `36,527,144` (`34.83 MiB`) | `8655e38c1b5e47d0c485898e095c93442beb20251dc0cdacfec54349242f22ee` | — | `EM_AARCH64`，离线 `systemd` + 内核重启实测通过（QEMU TCG `aarch64` VM，已获用户授权如实记录） |
| `nookrel-t158-docker-amd64.tar.gz` | 容器 AMD64 | `49,617,643` (`47.32 MiB <= 80 MiB`) | `f7d71182d7bd8f476a9ac7525db952e5586d302a7c35cbf903af7b8f97127ede` | `a68dba3dca7513897d6f7b3cef29cd2b26bcd3f8043956ba6958df3c18181749` | 与原生 AMD64 **1:1 一致**；UID `1000`、`--read-only`、零构建工具 |
| `nookrel-t158-docker-arm64.tar.gz` | 容器 ARM64 | `49,331,178` (`47.05 MiB <= 80 MiB`) | `81ac0059ee7c6819db8767c48b1d69ebb317d55116d059757ff292e318e331ac` | `8655e38c1b5e47d0c485898e095c93442beb20251dc0cdacfec54349242f22ee` | 与原生 ARM64 **1:1 一致**；UID `1000`、`--read-only`、零构建工具（`binfmt_misc/qemu-aarch64`） |

> **说明（与 T157 性能基线的一致性）**：`nookrel-t158-linux-amd64` 及其容器内二进制的 SHA-256（`a68dba3dca75...`）与 `T157` 低配挑战及双部署各连续 6 小时耐久（用户 2026-12-18 授权缩减自 72h 基线）验证构建字节级一致。

## 3. 前版回退基线归档（`T151` 基线 — `V067`）

用于验证兼容迁移（`V067 -> V068`）及升级失败回退（`V068 -> V067`）的前版归档构建与隔离样本卷：

- **归档时间（UTC）**：`2026-12-17T06:52:44.961Z`（Schema `V067`，`source_digest_sha256`：`11212a4c9c2e459635a884f5ae25333b79ab9e61d0511e7df76a778c51ca374b`）

| 归档文件名 | 大小（字节 / MiB） | SHA-256 | 说明 |
| --- | --- | --- | --- |
| `nookrel-t151-linux-amd64` | `61,842,784` (`58.98 MiB`) | `cf974611ad997ecc9a8fd8d54632e6f522ab5049de92510fcb6a9e906b4b1aee` | 原生 AMD64 回退基线 |
| `nookrel-t151-linux-arm64` | `52,452,232` (`50.02 MiB`) | `cfa6b489dc5a6f04c658a5697eadda8d5d3f3148a2fea3bb60de1e1679ec402d` | 原生 ARM64 回退基线 |
| `nookrel-t151-docker-amd64.tar.gz` | `57,426,666` (`54.77 MiB`) | `d6244f3f7c9c4248df982df86f7413a37f05b6e6a7587d6df33c2aad3f31b0f8` | 容器 AMD64 回退基线（内嵌二进制与原生 1:1） |
| `nookrel-t151-docker-arm64.tar.gz` | `56,930,188` (`54.29 MiB`) | `bed94a03fd668e6478e846983b5ff1842c517d306306603532d31de124f4b909` | 容器 ARM64 回退基线（内嵌二进制与原生 1:1） |
| `sample-t151-volume.tar.gz` | `188,376` (`0.18 MiB`) | `7a95404aee50379e841afce1391e039cd4a3d9bde12c60f7a5ec503f7d8434a4` | 隔离 `V067` 样本卷（含项目/文档/数据表/附件/全量备份） |

## 4. 离线校验与架构核对命令

在目标主机收到分发包后，**先校验摘要再安装或加载镜像**：

```bash
# 1. 核对全部产物与 MANIFEST.json 的 SHA-256
sha256sum -c SHA256SUMS.txt

# 2. 核对原生单文件 ELF 架构与版本（零编译工具依赖）
file ./nookrel-t158-linux-amd64
chmod 0755 ./nookrel-t158-linux-amd64
./nookrel-t158-linux-amd64 --version

# 3. 离线加载单容器镜像并核对镜像内程序与原生二进制 1:1 一致
gunzip -c ./nookrel-t158-docker-amd64.tar.gz | docker load
docker run --rm --entrypoint /bin/sh nookrel:t158-amd64 -c 'id; sha256sum /usr/local/bin/nookrel'
```

## 5. `T160` 最终验收冻结候选（`NK-RC-20261219-07`，取代已废止的 `NK-RC-20261219-01` / `02` / `03` / `04` / `05` / `06`）

> **候选废止与重冻结说明**：
> - 历史候选 **`NK-RC-20261219-01`**（`T162` 网页 Agent 映射，`REC-T162-0890/0891`）、**`NK-RC-20261219-02`**（`T165` 文档历史与一致性，`REC-T165-0921/0922`）、**`NK-RC-20261219-03`**（`T171` 实机 Excel 16.0 OOXML 导出，`REC-T171-0985/0986`）、**`NK-RC-20261219-04`**（`T172` 非 ASCII 中文文件名 `Content-Disposition` Panic `DEF-T172-01`，`REC-T172-1060/1061`）、**`NK-RC-20261219-05`**（`T174` 表源报表预览与重算金额重复累加及 `report_binding` 同步缺口 `DEF-T174-01`，`REC-T174-1147`）与 **`NK-RC-20261219-06`**（`source_digest=5e909e72...`，`amd64=7e7d67cc...`，`arm64=baaa59f2...`，在会话 08 审计中检出 P1 缺陷 `DEF-S08-AUDIT-01`：`project_templates.rs:1582-1591` 在 `copy_project(include_records=true)` 复制记录后遗漏调用 `sync_record_typed_indexes_v2`，导致复制表缺失 `tbl_typed_indexes` 索引与唯一约束校验，已正式废止）均已按会话计划第 2.4 节与用户 2026-12-19 授权正式**已废止 / REVOKED**，各自原始冻结归档均只读保留于 `.nk-work/T160/frozen-candidate{,-v2,-v3,-v4,-v5,-v6}/` 及 EC-01 对应目录备查，不得再用于 `T161–T195`。
> - 新唯一生效最终验收候选 **`NK-RC-20261219-07`** 已修复 `project_templates.rs:1582-1591` 在 `copy_project(include_records=true)` 写入记录后未同步 `tbl_typed_indexes` 的缺陷（`DEF-S08-AUDIT-01`，零数据库迁移），补齐 `t160_v7_copy_project_typed_index_regression` 回归测试，并在同一只读源码树上通过 `T160` 尝试 7 全量累计回归（**`465/465` 通过、`0` 跳过、`0` 失败、`0` axe 违规，`REC-T160-1297`**）。后续全部 `T161–T195` 均以 **`NK-RC-20261219-07`** 及其只读冻结产物为准（无循环引用 `MANIFEST.json` 自身摘要）。

| 候选字段 | 冻结值 | 说明 |
| --- | --- | --- |
| `candidate_id` | **`NK-RC-20261219-07`** | 唯一生效最终验收候选标识（取代已废止的 `NK-RC-20261219-01` / `02` / `03` / `04` / `05` / `06`） |
| `source_digest_sha256` | `dfb5456f174c6d0f5aae596ff4a7edc67af8f8bb1c66aaaccd515e073ae1463f` | 632 份受控构建输入排序摘要（`Cargo.toml`、`Cargo.lock`、`rust-toolchain.toml`、`app/packaging/**`、`app/crates/**`；`crates_immutable_sha256=207eb8c20f9ab7634bc9cc40e921a456b392e51a40bd73cb4fd25a5e5636e616`） |
| `binaries/nookrel-linux-amd64` SHA-256 & 大小 | `c0e87aebd1a094de1e5b4b5f695f97705c625a14b5631aa46e1ecf27dc0e9ead`（`43,172,456 B` / `41.17 MiB`） | `EM_X86_64`，与 `docker-amd64` 内嵌二进制 1:1 一致 |
| `binaries/nookrel-linux-arm64` SHA-256 & 大小 | `f9222168631b3e4eb97ecf306b9212d7ab4ccb7fcfb3e460eb1b3357c5f09163`（`36,658,216 B` / `34.96 MiB`） | `EM_AARCH64`，与 `docker-arm64` 内嵌二进制 1:1 一致 |
| `docker-images/nookrel-docker-amd64.tar.gz` SHA-256 & 大小 | `0af052f78751269d4d1c87692a452981d65c913905dcaebf10aac04140229b2d`（`49,664,631 B` / `47.36 MiB <= 80 MiB`） | `linux/amd64`，内嵌 `/usr/local/bin/nookrel` 摘要 `c0e87aebd1a0...`，UID `1000`，零构建工具 |
| `docker-images/nookrel-docker-arm64.tar.gz` SHA-256 & 大小 | `4d5dec0903031175158eeee800a87c0f5699eda1f562e65be7a4fd19657d4638`（`49,390,411 B` / `47.10 MiB <= 80 MiB`） | `linux/arm64`，内嵌 `/usr/local/bin/nookrel` 摘要 `f9222168631b...`，UID `1000`，零构建工具 |
| `app/Cargo.lock` SHA-256 | `72c9c7ab4a900b7307a98ace9fddea50fe268eb1ef567d9d1c63c15a530c115b` | 303 项 Rust 锁定依赖（`nk-license-check` 100% 一致） |
| `app/web/package-lock.json` SHA-256 | `756d6af6f5e069441230b9657727781ee01293c1fd6d6e9c2e94925282520f07` | 102 项前端锁定依赖（`nk-license-check` 100% 一致） |
| 冻结归档目录（8 类受控产物） | **已冻结（见 `MANIFEST.json` / `SHA256SUMS.txt`）** | `.nk-work/T160/frozen-candidate-v7/MANIFEST.json` 与 `.nk-work/T160/frozen-candidate-v7/SHA256SUMS.txt`，同步只读镜像于 EC-01 `/home/debian/nookrel-build/frozen-candidates/NK-RC-20261219-07/`，参见 [final-reports/README.md](./final-reports/README.md) |

## 6. 相关打包源文件

- 容器构建定义：[app/packaging/Dockerfile](../../packaging/Dockerfile)
- 单服务 Compose 模板：[app/packaging/docker-compose.yml](../../packaging/docker-compose.yml)
- 原生安装脚本：[app/packaging/systemd/install.sh](../../packaging/systemd/install.sh)
- `systemd` 服务单元：[app/packaging/systemd/nookrel.service](../../packaging/systemd/nookrel.service)

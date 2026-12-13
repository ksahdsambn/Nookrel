# T005 依赖锁定与漂移登记

本文件记录 T005 实际锁定的工具链、Rust 工作区依赖树（`app/Cargo.lock`）与前端锁文件（`app/web/package-lock.json`）相对于 T003 注册表快照的逐项核对与漂移说明。

## 1. 工具链版本核对

| 工具 | T003 快照 | T005 实际锁定 | 差异说明 |
| --- | --- | --- | --- |
| `rustc` | `1.100.1` | `1.100.1 (20ddd0171 2026-11-25)` | 一致 |
| `cargo` | `0.101.0`（通道清单包版本） | `1.100.1 (3acc79c0c 2026-11-05)` | 写法差异，同一提交（`3acc79c0c`，2026-11-05），非版本漂移 |
| `clippy` | `0.1.100` | `0.1.100 (20ddd01716 2026-11-25)` | 一致 |
| `rustfmt` | `1.11.0` | `1.11.0-stable (20ddd01716 2026-11-25)` | 一致 |
| `node` | `24.x` | `v24.23.0`（`node@sha256:9a870218…`） | 固定在构建镜像摘要 |
| `npm` | `11.x` | `11.21.3` | 固定于 `packageManager` |

## 2. Rust 运行时依赖（35 项）与最小特性实测收紧

- 全部 35 个运行时 crate 均关闭默认特性（`default-features = false`），精确锁定版本（`=...`）与 T003 候选版本逐包一致，零版本漂移。
- 依赖树含 303 个锁定外部 crate，不含任何 T003 禁止的常驻服务客户端、ORM 或禁止许可。
- C03 特性探针在隔离单 crate 环境下实测发现 T003 计划清单中有 7 个冗余/隐式启用特性，已从 `app/Cargo.toml` 移除以达到严格最小集：
  - `tokio` 移除 `rt`（`rt-multi-thread` 已隐式启用 `rt`）
  - `time` 移除 `std`（`formatting` 已隐式启用 `std`）
  - `aws-lc-rs` 移除 `alloc`（`ring-io` 已隐式启用 `alloc`）
  - `thiserror` 移除 `std`（Rust 1.100.1 已在 `core` 提供 `Error`）
  - `uuid` 移除 `std`（原生 Linux 目标下 `v4`、`serde` 不需要 `std`）
  - `rust_decimal` 移除 `std`（`serde` 即可满足精确十进制运算与序列化）
  - `sha2` 移除 `alloc`（固定长度 SHA-256 摘要不需要堆分配特性）

## 3. 前端依赖与漂移登记

| 包名 | T003 候选版本 | T005 锁定版本 | 许可 | 漂移原因 |
| --- | --- | --- | --- | --- |
| `svelte` | `5.61.0` | `5.61.0` | MIT | 无漂移 |
| `vite` | `8.4.2` | `8.4.2` | MIT | 无漂移 |
| `@sveltejs/vite-plugin-svelte` | `7.3.3` | `7.3.3` | MIT | 无漂移 |
| `svelte-check` | `4.8.0` | `4.8.0` | MIT | 无漂移 |
| `typescript` | `7.0.2` | `6.0.3` | Apache-2.0 | `svelte-check 4.8.0` 的 peer 范围为 `^5.0.0 \|\| ^6.0.0 \|\| ^7.1.0`，不接受 `7.0.2`；锁定范围内最新正式版 `6.0.3`，许可不变 |

其余前端包（`bits-ui`、`lucide-svelte`、`vitest`、`@playwright/test`、`axe-core`、`prosemirror-*`、`pdfjs-dist`、`@univerjs/*`）按需在对应任务（T006、T030、T054、T082）接入并锁定。

# Nookrel 源码获取与再分发说明（GNU AGPL-3.0-only）

## 1. 仓库许可

Nookrel 采用 **GNU Affero General Public License, Version 3 (`AGPL-3.0-only`)**。完整许可正文见同目录的 [LICENSE](LICENSE)。

## 2. 对应源码（Corresponding Source）获取

依据 GNU AGPL 第三版第 13 条，凡通过网络向用户提供经过修改或未修改的 Nookrel 实例交互服务者，均须向所有网络交互用户提供完整的对应源码，包含：

- 本仓库 `app/` 目录下的 Rust 后端工作区源码（`Cargo.toml`、`Cargo.lock`、`rust-toolchain.toml`、`crates/`）
- 本仓库 `app/web/` 目录下的前端源码（`package.json`、`package-lock.json`、`src/`、`vite.config.ts`、`tsconfig.json`、`svelte.config.js`）
- 构建镜像与打包定义（`app/packaging/`）
- 第三方依赖许可清单与归属声明（`app/THIRD-PARTY-LICENSES.json`、`app/THIRD-PARTY-NOTICES.md`）

运行中的实例在 T151 起的运行状态页与部署文档中提供与当前运行构建摘要一致的对应源码获取入口。

## 3. 从源码构建

- Rust 工具链：`1.100.1`（见 `app/rust-toolchain.toml`，启用 `rustfmt`、`clippy`），在干净副本执行 `cargo build --workspace --locked`
- 前端工具链：`Node 24.23.0` / `npm 11.21.3`（见 `app/web/.nvmrc` 与 `app/web/package.json`），在 `app/web` 执行 `npm ci && npm run check && npm run build`

## 4. 第三方归属

所有锁定依赖的名称、版本、SPDX 许可表达式与再分发条件均逐包记录于 [THIRD-PARTY-LICENSES.json](THIRD-PARTY-LICENSES.json) 与 [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md)。

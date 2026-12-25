# Nookrel 源码获取与再分发说明（GNU AGPL-3.0-only）

## 1. 仓库许可

Nookrel（`v0.3.0`）采用 **GNU Affero General Public License, Version 3 (`AGPL-3.0-only`)**。完整许可正文见仓库根目录的 [LICENSE](../LICENSE)。

## 2. 对应源码（Corresponding Source）获取

依据 GNU AGPL 第三版第 1 条与第 13 条，凡通过网络向用户提供经过修改或未修改的 Nookrel 实例交互服务者，均须向所有网络交互用户提供完整的对应源码（含从源码重新生成全部可执行二进制、WASM 计算模块与内嵌前端静态资源的构建脚本），包含：

- 本仓库 `app/` 目录下的 Rust 后端与同源工作簿计算核心源码（`Cargo.toml`、`Cargo.lock`、`rust-toolchain.toml`、`crates/`、`assets/fonts/unifont.otf`）
- 本仓库 `app/web/` 目录下的前端源码（`package.json`、`package-lock.json`、`.nvmrc`、`src/`、`public/`、`vite.config.ts`、`tsconfig.json`、`svelte.config.js`）
- 构建、预压缩与合规校验脚本（`scripts/build-wasm.mjs`、`scripts/precompress-web.mjs`、`scripts/init-instance.sh`、`scripts/check-i18n.mjs`、`scripts/check-licenses.mjs`）
- 构建镜像与打包定义（`docker-compose.yml`、`.env.example`、`.dockerignore`、`app/packaging/Dockerfile`、`app/packaging/Dockerfile.source`、`app/packaging/systemd/`）
- 第三方依赖许可清单与随仓素材归属声明（`app/THIRD-PARTY-LICENSES.json`、`app/THIRD-PARTY-NOTICES.md`）

运行中的实例在系统运行状态与关于页及部署文档中提供与当前运行版本一致的对应源码获取入口。

## 3. 从源码完整独立构建

无需 `cmake` 或 `make`，仅需标准 Rust 工具链（含 `wasm32-unknown-unknown` 目标）与 Node.js `24.23.0`：

```bash
# 1. 从 Rust 源码编译工作簿同源 WebAssembly 计算核心 -> app/web/public/nookrel_domain.wasm
node scripts/build-wasm.mjs

# 2. 构建前端静态产物并执行类型/双语校验
cd app/web
npm ci
npm run check
npm test
npm run build
cd ../..
node scripts/check-i18n.mjs

# 3. 预压缩前端构建产物并生成 app/crates/nookrel-web/embedded/manifest.rs
node scripts/precompress-web.mjs

# 4. 校验第三方许可合规并编译单文件可执行程序 nookrel
node scripts/check-licenses.mjs
cd app
cargo build --release --locked --bin nookrel
```

也可直接通过多阶段容器源码构建一键产出零构建工具、零密钥的最终运行镜像：

```bash
docker build -f app/packaging/Dockerfile.source -t nookrel:0.3.0 .
```

## 4. 第三方依赖与随仓素材归属

所有锁定依赖（Cargo 与 npm）以及随仓移植代码（`liquid-glass-js`，MIT）和内嵌字体（`GNU Unifont`，OFL-1.1）的名称、版本、SPDX 许可表达式与版权归属声明均完整记录于 [THIRD-PARTY-LICENSES.json](THIRD-PARTY-LICENSES.json) 与 [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md)。

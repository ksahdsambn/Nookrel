# 01. 交付产物、架构矩阵与校验清单（`v0.3.0` / PRD §15.3#1a / §13.3）

本文档说明 Nookrel（`0.3.0`）双架构原生单文件可执行程序与多架构单容器镜像的分发规格、自包含源码构建管线及离线 SHA-256 校验规范。

## 1. 四组合离线交付矩阵

Nookrel 以“单进程、单端口、内嵌预压缩前端静态资源与同源 WASM 模块、内嵌捆绑 SQLite + FTS5、内嵌离线 PDF 子集化字体源”方式交付，目标主机与运行容器内**零编译工具依赖**（无 `rustc`、`cargo`、`gcc`、`node`、`npm`、`cmake`、`make`、`curl`）。

| 组合编号 | 部署形态 | 目标架构 / 平台 | 运行基座与约束 | 体积预算 |
| --- | --- | --- | --- | --- |
| Combo 1 | Linux 原生单文件 + `systemd` | `x86_64-unknown-linux-gnu` (`EM_X86_64`) | Debian 13 (trixie) 及 glibc 兼容 Linux，非特权系统用户 `nookrel` | 单二进制，无外部中间件依赖 |
| Combo 2 | Linux 原生单文件 + `systemd` | `aarch64-unknown-linux-gnu` (`EM_AARCH64`) | Debian 13 (trixie) 及 glibc 兼容 Linux，非特权系统用户 `nookrel` | 单二进制，无外部中间件依赖 |
| Combo 3 | 单容器镜像（GHCR / 离线 `docker load`） | `linux/amd64` | `debian:trixie-slim` + `ca-certificates` + `tzdata`，非特权 UID:GID、`--read-only`、`--cap-drop=ALL` | 压缩镜像 `< 50 MiB`（预算 `<= 80 MiB`） |
| Combo 4 | 单容器镜像（GHCR / 离线 `docker load`） | `linux/arm64` | `debian:trixie-slim` + `ca-certificates` + `tzdata`，非特权 UID:GID、`--read-only`、`--cap-drop=ALL` | 压缩镜像 `< 50 MiB`（预算 `<= 80 MiB`） |

## 2. `v0.3.0` 发布产物规格与自动化构建链路

每次推送 `v*` 版本标签时，[.github/workflows/ci-and-release.yml](../../../.github/workflows/ci-and-release.yml) 在通过全部质量门禁后自动构建并发布以下受控产物：

- **应用版本**：`nookrel 0.3.0 (default_locale=zh-CN)`
- **数据库迁移版本**：`V068`（升级迁移前自动生成主库备份快照，支持兼容窗口回退）
- **同源 WASM 计算核心**：由 `scripts/build-wasm.mjs` 从 `nookrel-domain` (`wasm32-unknown-unknown`) 源码实时编译生成
- **内嵌前端静态资源**：由 `scripts/precompress-web.mjs` 对文本/脚本/WASM 生成 Brotli (`.br`) 与 gzip (`.gz`)，对 PNG/ICO/WebP 等已压缩格式跳过冗余重压缩，并生成 `embedded/manifest.rs` 由 `app/crates/nookrel-web/build.rs` 编译期嵌入
- **编译工具链**：Rust `1.100.1`（`release` thin-LTO，锁定 `app/Cargo.lock`，纯 Rust 无 `cmake`/`make` 依赖）+ Node `24.23.0` / npm `11.21.3`（锁定 `app/web/.nvmrc` 与 `app/web/package-lock.json`）

| 发布产物 | 目标平台 | 发布渠道 | 说明 |
| --- | --- | --- | --- |
| `nookrel-linux-amd64` | Linux `x86_64` | GitHub Releases | 原生单文件可执行程序，可直接配合 `app/packaging/systemd/install.sh` 部署 |
| `nookrel-linux-arm64` | Linux `aarch64` | GitHub Releases | 原生 ARM64 单文件可执行程序（在原生 ARM64 Runner 编译，零 QEMU 模拟开销） |
| `SHA256SUMS.txt` | 全架构 | GitHub Releases | 双架构原生二进制的 SHA-256 校验清单 |
| `ghcr.io/ksahdsambn/nookrel:<version>` | `linux/amd64,linux/arm64` | GitHub Container Registry | 零密钥多架构 OCI 镜像（由 `app/packaging/Dockerfile.source` 多阶段构建） |

## 3. 离线校验与架构核对命令

在目标主机下载发布产物后，**先校验 SHA-256 摘要再安装或加载镜像**：

```bash
# 1. 核对原生二进制 SHA-256 摘要
sha256sum -c SHA256SUMS.txt --ignore-missing

# 2. 核对原生单文件 ELF 架构与版本（零编译工具依赖）
file ./nookrel-linux-amd64
chmod 0755 ./nookrel-linux-amd64
./nookrel-linux-amd64 --version

# 3. 校验容器镜像运行身份与非特权隔离
docker run --rm --entrypoint /bin/sh ghcr.io/ksahdsambn/nookrel:0.3.0 -c 'id; /usr/local/bin/nookrel --version'
```

## 4. 合规与可重现构建校验脚本

| 校验脚本 | 用途 |
| --- | --- |
| `node scripts/build-wasm.mjs` | 从 `app/crates/nookrel-domain` 源码编译 `wasm32-unknown-unknown` 工作簿计算模块 |
| `node scripts/precompress-web.mjs` | 预压缩 `app/web/dist` 前端产物并输出 `app/crates/nookrel-web/embedded/manifest.rs` |
| `node scripts/check-i18n.mjs` | 核验 `locales/{zh-CN,en}.json` 与全部 `modules/*-{zh-CN,en}.json` 100% 键及 `{placeholder}` 对齐 |
| `node scripts/check-licenses.mjs` | 核验 `app/Cargo.lock` 与 `app/web/package-lock.json` 与 `THIRD-PARTY-LICENSES.json` / `THIRD-PARTY-NOTICES.md` 1:1 一致且零禁止许可 |

## 5. 相关打包源文件

- 多阶段自包含源码构建镜像：[app/packaging/Dockerfile.source](../../packaging/Dockerfile.source)
- 预编译二进制瘦运行镜像：[app/packaging/Dockerfile](../../packaging/Dockerfile)
- 单服务 Compose 模板与实例初始化脚本：[docker-compose.yml](../../../docker-compose.yml) · [.env.example](../../../.env.example) · [scripts/init-instance.sh](../../../scripts/init-instance.sh)
- 原生安装与安全升级脚本：[app/packaging/systemd/install.sh](../../packaging/systemd/install.sh)
- 加固 `systemd` 服务单元：[app/packaging/systemd/nookrel.service](../../packaging/systemd/nookrel.service)

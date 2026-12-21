# Nookrel 构建环境的 Rust 部分：官方 Rust 镜像（按摘要固定）加最少的编译工具与两个官方组件。
# 只在镜像层内安装，不改动构建机主机。前端构建用的是按摘要固定的官方 Node 镜像，不需要派生。
#
#   cmake、make：aws-lc-sys 用 CMake 构建；基础镜像没有这两个工具
#   rustfmt、clippy：官方镜像只装 rustc、cargo 与标准库，两个组件按需加装
#
# 基础镜像里已有的 gcc、libc6-dev、perl 保持原样；不装 g++、pkg-config、git、python。
FROM rust@sha256:391b75c3f92c9be38199a8c5b93a4e05394f1b33e288aac99f327706f918a578
LABEL org.opencontainers.image.title="nookrel-build-rust" \
      org.opencontainers.image.description="Nookrel 构建环境：官方 Rust 1.100.1 加 cmake、make、rustfmt、clippy" \
      nookrel.base="rust@sha256:391b75c3f92c9be38199a8c5b93a4e05394f1b33e288aac99f327706f918a578"
RUN apt-get update \
 && apt-get install -y --no-install-recommends cmake make \
 && rm -rf /var/lib/apt/lists/*
RUN rustup component add rustfmt clippy

# Nookrel 构建环境的 Rust 部分：官方 Rust 镜像（按摘要固定）加官方组件与 wasm32 目标。
# 纯 Rust 密码学与字体栈（ring + rustls + ttf-parser + subsetter），无需 cmake/make。
FROM rust@sha256:391b75c3f92c9be38199a8c5b93a4e05394f1b33e288aac99f327706f918a578
LABEL org.opencontainers.image.title="nookrel-build-rust" \
      org.opencontainers.image.description="Nookrel 构建环境：官方 Rust 1.100.1 加 rustfmt、clippy、wasm32-unknown-unknown" \
      nookrel.base="rust@sha256:391b75c3f92c9be38199a8c5b93a4e05394f1b33e288aac99f327706f918a578"
RUN rustup component add rustfmt clippy \
 && rustup target add wasm32-unknown-unknown

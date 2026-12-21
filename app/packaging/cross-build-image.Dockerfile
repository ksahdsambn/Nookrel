# Nookrel 双架构交叉编译镜像：基于已固定的 nookrel-build/rust:1.100.1-slim-trixie，
# 仅在镜像层内加装 musl-tools、gcc-aarch64-linux-gnu、libc6-dev-arm64-cross 及对应 Rust 目标。
FROM nookrel-build/rust:1.100.1-slim-trixie
LABEL org.opencontainers.image.title="nookrel-build-rust-cross" \
      org.opencontainers.image.description="Nookrel 双架构构建镜像：x86_64-unknown-linux-musl 与 aarch64-unknown-linux-gnu"
RUN apt-get update \
 && apt-get install -y --no-install-recommends musl-tools gcc-aarch64-linux-gnu libc6-dev-arm64-cross \
 && rm -rf /var/lib/apt/lists/*
RUN rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-gnu

# Contributing to Nookrel

Thank you for your interest in contributing to Nookrel!

## Prerequisites

- **Rust** stable toolchain (`rustfmt`, `clippy`, and `wasm32-unknown-unknown` target — pure Rust build, no `cmake` or `make` required)
- **Node.js** `24.23.0` (see `app/web/.nvmrc`) and `npm`

## Local Build & Test

```bash
# 1. Compile shared workbook WASM calculation core
node scripts/build-wasm.mjs

# 2. Frontend typecheck, unit tests, bilingual i18n check, and production bundle
cd app/web
npm ci
npm run check
npm test
npm run build
cd ../..

# 3. Check bilingual i18n catalogs & pre-compress embedded web assets
node scripts/check-i18n.mjs
node scripts/precompress-web.mjs

# 4. License compliance, backend formatting, lint (workspace + wasm32), and tests
node scripts/check-licenses.mjs
cd app
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy -p nookrel-domain --target wasm32-unknown-unknown -- -D warnings
cargo test --workspace --locked
```

> **Tip**: On a clean `git clone`, `cargo check`, `cargo clippy`, and `cargo test` in `app/` also work immediately without running Vite first (`app/crates/nookrel-web/build.rs` generates a valid self-contained asset fallback stub when `embedded/` is absent).

## Guidelines

- **Never commit secrets**, `.env` files, `*.key` files, generated `embedded/` or `.wasm` build artifacts, personal server IPs, or local machine paths.
- Keep both **Simplified Chinese (`zh-CN`)** and **English (`en`)** UI copy in 100% parity (`node scripts/check-i18n.mjs`).
- All new features and bug fixes must include automated tests and pass `cargo clippy -D warnings`, `cargo test --workspace --locked`, `npm run check`, and `npm test`.
- Contributions are licensed under the project's **Apache License 2.0 (`Apache-2.0`)** license ([LICENSE](LICENSE)).

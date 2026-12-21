# Contributing to Nookrel

Thank you for your interest in contributing to Nookrel!

## Prerequisites

- **Rust** stable toolchain (`rustfmt`, `clippy`, `cmake`, `make`)
- **Node.js** 24+ and `npm`

## Local Build & Test

```bash
# Frontend typecheck, unit tests, and production bundle
cd app/web
npm ci
npm run check
npm run test:run
npm run build
cd ../..

# Pre-compress embedded web assets for Rust single-binary build
node scripts/precompress-web.mjs

# Backend formatting, lint, and full workspace tests
cd app
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## Guidelines

- **Never commit secrets**, `.env` files, `*.key` files, personal server IPs, or local machine paths.
- Keep both **Simplified Chinese (`zh-CN`)** and **English (`en`)** UI copy in parity with zero missing translation keys.
- All new features and bug fixes must include automated tests and pass `cargo clippy -D warnings`, `cargo test`, `svelte-check`, and `vitest`.
- Contributions are licensed under the project's **GNU AGPLv3** license ([LICENSE](LICENSE)).

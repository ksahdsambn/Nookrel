## Summary / 变更摘要

<!-- Describe what this PR changes and why. / 简述本次 PR 的改动内容与动机。 -->

## Linked Issue / 关联 Issue

<!-- e.g., Fixes #123 or Related to #456 / 例如：Fixes #123 -->
- Fixes #

## Type of Change / 变更类型

- [ ] Bug fix (non-breaking change that fixes an issue) / 缺陷修复
- [ ] New feature (non-breaking change that adds functionality) / 新增功能
- [ ] Security or operations hardening / 安全或运维加固
- [ ] Performance or refactoring / 性能优化或重构
- [ ] Documentation or community governance / 文档或社区规范
- [ ] Breaking change (fix or feature causing existing behavior to change) / 破坏性变更

## Testing & Verification Notes / 测试与验证说明

<!-- Describe how you tested the changes (unit, integration, E2E, manual UI in zh-CN & en, dark & light themes). / 说明测试方法与覆盖情况（含中英文与深浅主题验证）。 -->

## CI & Quality Checklist / CI 与质量自查清单

Before requesting review, please confirm all applicable checks pass locally:

- [ ] Frontend typecheck passes (`cd app/web && npm run check`)
- [ ] Frontend unit tests pass (`cd app/web && npm test`)
- [ ] Bilingual `zh-CN` / `en` i18n parity check passes (`node scripts/check-i18n.mjs`)
- [ ] Third-party license compliance check passes (`node scripts/check-licenses.mjs`)
- [ ] Rust formatting passes (`cd app && cargo fmt --all -- --check`)
- [ ] Rust Clippy lint passes with zero warnings (`cd app && cargo clippy --workspace --all-targets -- -D warnings` and `cargo clippy -p nookrel-domain --target wasm32-unknown-unknown -- -D warnings`)
- [ ] Rust workspace tests pass (`cd app && cargo test --workspace --locked`)
- [ ] **Zero secrets & clean artifacts**: No `.env`, `*.key`, `*.pem`, credentials, personal IPs/paths, or generated `embedded/` / `.wasm` build artifacts are committed
- [ ] **License**: I confirm my contribution is submitted under the project's **Apache License 2.0 (`Apache-2.0`)** license ([LICENSE](../LICENSE))

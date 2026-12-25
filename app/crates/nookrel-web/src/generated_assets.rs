// Populated at build time by `app/crates/nookrel-web/build.rs`:
// - Uses `embedded/manifest.rs` when `scripts/precompress-web.mjs` has been run.
// - Falls back to a minimal self-contained asset table on a clean `git clone` so
//   `cargo check`, `cargo clippy`, and `cargo test` succeed without building Vite first.
include!(concat!(env!("OUT_DIR"), "/generated_assets.rs"));

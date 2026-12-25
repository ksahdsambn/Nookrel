# Nookrel 第三方依赖许可与归属声明

本文件由 `scripts/check-licenses.mjs` 依据锁文件与内嵌资源自动生成并核验（Cargo 303 项，npm 102 项，合计 405 项，另含 2 项随仓捆绑/移植开源归属）。
所有依赖与随仓素材许可均已核对与仓库主许可 `GNU AGPL-3.0-only` 兼容，零禁止许可（无 `GPL-2.0-only`、`BUSL/BSL-1.1`、`SSPL`、`CC-BY-NC`）。

## 随仓移植代码与内嵌字体归属声明

### 1. `liquid-glass-js`（MIT License）

- **位置**：`app/web/src/ui/liquidGlass.ts`（折射位移场数学模型移植与适配）
- **上游仓库**：<https://github.com/armagan/liquid-glass-js>
- **版权与许可**：`Copyright (c) 2025 Armagan Amcalar`，采用 **MIT** 许可授权。

### 2. `GNU Unifont`（SIL Open Font License 1.1 — `OFL-1.1`）

- **位置**：`app/assets/fonts/unifont.otf`（离线 PDF 导出 TrueType/OpenType 字形子集化嵌入源）
- **上游主页**：<https://unifoundry.com/unifont/>
- **版权与许可**：`Copyright (C) 1998-2024 Roman Czyborra, Paul Hardy, Qianqian Fang, and contributors`，采用 **OFL-1.1** 许可授权（允许随软件捆绑、子集嵌入与再分发，不得单独售卖字体文件本身）。

## 补充传递依赖许可族说明

- `BSD-2-Clause`、`BSD-3-Clause`、`ISC`、`Zlib`、`0BSD`、`CDLA-Permissive-2.0`、`MIT-0`、`Unicode-3.0`、`MPL-2.0`、`OFL-1.1`：标准开源宽松/文件级弱著佐权许可，保留版权与许可声明即可与 `AGPL-3.0-only` 兼容再分发。

## 逐包锁定清单

| 生态 | 包名 | 版本 | SPDX 许可表达式 |
| --- | --- | --- | --- |
| cargo | aho-corasick | 1.1.5 | Unlicense OR MIT |
| cargo | argon2 | 0.6.0 | MIT OR Apache-2.0 |
| cargo | arrayvec | 0.7.9 | MIT OR Apache-2.0 |
| cargo | async-trait | 0.1.92 | MIT OR Apache-2.0 |
| cargo | atoi_simd | 0.18.1 | MIT OR Apache-2.0 |
| cargo | atomic-waker | 1.1.2 | Apache-2.0 OR MIT |
| cargo | autocfg | 1.5.1 | Apache-2.0 OR MIT |
| cargo | aws-lc-rs | 1.20.0 | ISC AND (Apache-2.0 OR ISC) |
| cargo | aws-lc-sys | 0.48.0 | ISC AND (Apache-2.0 OR ISC) AND Apache-2.0 AND MIT AND BSD-3-Clause AND (Apache-2.0 OR ISC OR MIT) AND (Apache-2.0 OR ISC OR MIT-0) |
| cargo | axum | 0.8.9 | MIT |
| cargo | axum-core | 0.5.6 | MIT |
| cargo | axum-extra | 0.12.6 | MIT |
| cargo | base64 | 0.23.1 | MIT OR Apache-2.0 |
| cargo | base64ct | 1.8.3 | Apache-2.0 OR MIT |
| cargo | bitflags | 2.13.2 | MIT OR Apache-2.0 |
| cargo | blake2 | 0.11.0 | MIT OR Apache-2.0 |
| cargo | blake3 | 1.8.9 | CC0-1.0 OR Apache-2.0 OR Apache-2.0 WITH LLVM-exception |
| cargo | block-buffer | 0.12.2 | MIT OR Apache-2.0 |
| cargo | bumpalo | 3.20.4 | MIT OR Apache-2.0 |
| cargo | byteorder | 1.5.1 | Unlicense OR MIT |
| cargo | bytes | 1.12.2 | MIT |
| cargo | calamine | 0.40.0 | MIT |
| cargo | calendrical_calculations | 0.2.4 | Apache-2.0 |
| cargo | cc | 1.14.0 | MIT OR Apache-2.0 |
| cargo | cfb | 0.17.0 | MIT |
| cargo | cfg_aliases | 0.2.2 | MIT |
| cargo | cfg-if | 1.0.5 | MIT OR Apache-2.0 |
| cargo | chacha20 | 0.10.2 | MIT OR Apache-2.0 |
| cargo | cmake | 0.1.58 | MIT OR Apache-2.0 |
| cargo | cmov | 0.5.4 | Apache-2.0 OR MIT |
| cargo | codepage | 0.1.3 | Apache-2.0 OR MIT |
| cargo | combine | 4.6.10 | MIT |
| cargo | const-oid | 0.10.3 | Apache-2.0 OR MIT |
| cargo | constant_time_eq | 0.6.2 | CC0-1.0 OR MIT-0 OR Apache-2.0 |
| cargo | cookie | 0.18.4 | MIT OR Apache-2.0 |
| cargo | core_detect | 1.0.0 | MIT/Apache-2.0 |
| cargo | core_maths | 0.1.1 | MIT |
| cargo | core-foundation | 0.10.1 | MIT OR Apache-2.0 |
| cargo | core-foundation-sys | 0.8.7 | MIT OR Apache-2.0 |
| cargo | cpufeatures | 0.3.2 | MIT OR Apache-2.0 |
| cargo | crc32fast | 1.5.6 | MIT OR Apache-2.0 |
| cargo | crypto-common | 0.2.2 | MIT OR Apache-2.0 |
| cargo | csv | 1.4.0 | Unlicense/MIT |
| cargo | csv-core | 0.1.13 | Unlicense/MIT |
| cargo | ctutils | 0.4.9 | Apache-2.0 OR MIT |
| cargo | debug_unsafe | 0.1.4 | MIT OR Apache-2.0 |
| cargo | deranged | 0.5.9 | MIT OR Apache-2.0 |
| cargo | digest | 0.11.3 | MIT OR Apache-2.0 |
| cargo | displaydoc | 0.2.7 | MIT OR Apache-2.0 |
| cargo | dunce | 1.0.5 | CC0-1.0 OR MIT-0 OR Apache-2.0 |
| cargo | dyn-clone | 1.0.20 | MIT OR Apache-2.0 |
| cargo | either | 1.19.0 | MIT OR Apache-2.0 |
| cargo | encoding_rs | 0.8.44 | (Apache-2.0 OR MIT) AND BSD-3-Clause |
| cargo | equivalent | 1.0.3 | Apache-2.0 OR MIT |
| cargo | errno | 0.3.15 | MIT OR Apache-2.0 |
| cargo | fallible-iterator | 0.3.0 | MIT/Apache-2.0 |
| cargo | fallible-streaming-iterator | 0.1.9 | MIT/Apache-2.0 |
| cargo | fast-float2 | 0.2.4 | MIT OR Apache-2.0 |
| cargo | find-msvc-tools | 0.1.18 | MIT OR Apache-2.0 |
| cargo | fixed_decimal | 0.7.3 | Unicode-3.0 |
| cargo | flate2 | 1.1.11 | MIT OR Apache-2.0 |
| cargo | fnv | 1.0.7 | Apache-2.0 / MIT |
| cargo | form_urlencoded | 1.2.3 | MIT OR Apache-2.0 |
| cargo | futures | 0.3.34 | MIT OR Apache-2.0 |
| cargo | futures-channel | 0.3.34 | MIT OR Apache-2.0 |
| cargo | futures-core | 0.3.34 | MIT OR Apache-2.0 |
| cargo | futures-executor | 0.3.34 | MIT OR Apache-2.0 |
| cargo | futures-io | 0.3.34 | MIT OR Apache-2.0 |
| cargo | futures-macro | 0.3.34 | MIT OR Apache-2.0 |
| cargo | futures-sink | 0.3.34 | MIT OR Apache-2.0 |
| cargo | futures-task | 0.3.34 | MIT OR Apache-2.0 |
| cargo | futures-util | 0.3.34 | MIT OR Apache-2.0 |
| cargo | getrandom | 0.2.17 | MIT OR Apache-2.0 |
| cargo | getrandom | 0.4.4 | MIT OR Apache-2.0 |
| cargo | hashbrown | 0.17.2 | MIT OR Apache-2.0 |
| cargo | http | 1.6.0 | MIT OR Apache-2.0 |
| cargo | http-body | 1.1.0 | MIT |
| cargo | http-body-util | 0.1.5 | MIT |
| cargo | httparse | 1.10.1 | MIT OR Apache-2.0 |
| cargo | httpdate | 1.0.3 | MIT OR Apache-2.0 |
| cargo | hybrid-array | 0.4.16 | MIT OR Apache-2.0 |
| cargo | hyper | 1.13.1 | MIT |
| cargo | hyper-rustls | 0.27.10 | Apache-2.0 OR ISC OR MIT |
| cargo | hyper-util | 0.1.22 | MIT |
| cargo | icu | 2.4.0 | Unicode-3.0 |
| cargo | icu_calendar | 2.4.0 | Unicode-3.0 |
| cargo | icu_calendar_data | 2.4.0 | Unicode-3.0 |
| cargo | icu_casemap | 2.4.0 | Unicode-3.0 |
| cargo | icu_casemap_data | 2.4.0 | Unicode-3.0 |
| cargo | icu_collator | 2.4.1 | Unicode-3.0 |
| cargo | icu_collator_data | 2.4.0 | Unicode-3.0 |
| cargo | icu_collections | 2.4.0 | Unicode-3.0 |
| cargo | icu_datetime | 2.4.0 | Unicode-3.0 |
| cargo | icu_datetime_data | 2.4.0 | Unicode-3.0 |
| cargo | icu_decimal | 2.4.0 | Unicode-3.0 |
| cargo | icu_decimal_data | 2.4.0 | Unicode-3.0 |
| cargo | icu_experimental | 0.7.0 | Unicode-3.0 |
| cargo | icu_experimental_data | 0.7.0 | Unicode-3.0 |
| cargo | icu_list | 2.4.0 | Unicode-3.0 |
| cargo | icu_list_data | 2.4.0 | Unicode-3.0 |
| cargo | icu_locale | 2.4.0 | Unicode-3.0 |
| cargo | icu_locale_core | 2.4.0 | Unicode-3.0 |
| cargo | icu_locale_data | 2.4.0 | Unicode-3.0 |
| cargo | icu_locale_fallback | 2.4.0 | Unicode-3.0 |
| cargo | icu_locale_fallback_data | 2.4.0 | Unicode-3.0 |
| cargo | icu_normalizer | 2.4.0 | Unicode-3.0 |
| cargo | icu_normalizer_data | 2.4.0 | Unicode-3.0 |
| cargo | icu_pattern | 0.5.1 | Unicode-3.0 |
| cargo | icu_plurals | 2.4.0 | Unicode-3.0 |
| cargo | icu_plurals_data | 2.4.0 | Unicode-3.0 |
| cargo | icu_properties | 2.4.0 | Unicode-3.0 |
| cargo | icu_properties_data | 2.4.0 | Unicode-3.0 |
| cargo | icu_provider | 2.4.0 | Unicode-3.0 |
| cargo | icu_segmenter | 2.4.0 | Unicode-3.0 |
| cargo | icu_segmenter_data | 2.4.0 | Unicode-3.0 |
| cargo | icu_time | 2.4.0 | Unicode-3.0 |
| cargo | icu_time_data | 2.4.0 | Unicode-3.0 |
| cargo | idna | 1.1.0 | MIT OR Apache-2.0 |
| cargo | idna_adapter | 1.2.2 | Apache-2.0 OR MIT |
| cargo | indexmap | 2.15.0 | Apache-2.0 OR MIT |
| cargo | ipnet | 2.12.3 | MIT OR Apache-2.0 |
| cargo | itoa | 1.0.19 | MIT OR Apache-2.0 |
| cargo | jiff | 1.1.1 | Unlicense OR MIT |
| cargo | jiff-core | 1.1.1 | Unlicense OR MIT |
| cargo | jiff-static | 1.1.1 | Unlicense OR MIT |
| cargo | jni | 0.22.4 | MIT OR Apache-2.0 |
| cargo | jni-macros | 0.22.4 | MIT OR Apache-2.0 |
| cargo | jni-sys | 0.4.1 | MIT OR Apache-2.0 |
| cargo | jni-sys-macros | 0.4.1 | MIT OR Apache-2.0 |
| cargo | jobserver | 0.1.35 | MIT OR Apache-2.0 |
| cargo | js-sys | 0.3.107 | MIT OR Apache-2.0 |
| cargo | lazy_static | 1.5.1 | MIT OR Apache-2.0 |
| cargo | libc | 0.2.191 | MIT OR Apache-2.0 |
| cargo | libm | 0.2.16 | MIT |
| cargo | libsqlite3-sys | 0.41.0 | MIT |
| cargo | litemap | 0.8.3 | Unicode-3.0 |
| cargo | log | 0.4.35 | MIT OR Apache-2.0 |
| cargo | matchers | 0.2.0 | MIT |
| cargo | matchit | 0.8.4 | MIT AND BSD-3-Clause |
| cargo | memchr | 2.8.4 | Unlicense OR MIT |
| cargo | mime | 0.3.18 | MIT OR Apache-2.0 |
| cargo | mio | 1.2.6 | MIT |
| cargo | multer | 3.1.0 | MIT |
| cargo | multiversion_no_op | 1.0.0 | Apache-2.0 OR MIT |
| cargo | nix | 0.32.0 | MIT |
| cargo | num-bigint | 0.4.8 | MIT OR Apache-2.0 |
| cargo | num-conv | 0.2.2 | MIT OR Apache-2.0 |
| cargo | num-integer | 0.1.47 | MIT OR Apache-2.0 |
| cargo | num-rational | 0.4.2 | MIT OR Apache-2.0 |
| cargo | num-traits | 0.2.19 | MIT OR Apache-2.0 |
| cargo | once_cell | 1.21.4 | MIT OR Apache-2.0 |
| cargo | openssl-probe | 0.2.2 | MIT OR Apache-2.0 |
| cargo | password-hash | 0.6.1 | MIT OR Apache-2.0 |
| cargo | pastey | 0.2.3 | MIT OR Apache-2.0 |
| cargo | percent-encoding | 2.3.2 | MIT OR Apache-2.0 |
| cargo | phc | 0.6.1 | Apache-2.0 OR MIT |
| cargo | pin-project-lite | 0.2.19 | Apache-2.0 OR MIT |
| cargo | pkg-config | 0.3.34 | MIT OR Apache-2.0 |
| cargo | portable-atomic | 1.15.0 | Apache-2.0 OR MIT |
| cargo | portable-atomic-util | 0.2.8 | Apache-2.0 OR MIT |
| cargo | potential_utf | 0.1.6 | Unicode-3.0 |
| cargo | powerfmt | 0.2.1 | MIT OR Apache-2.0 |
| cargo | proc-macro2 | 1.0.107 | MIT OR Apache-2.0 |
| cargo | quick-xml | 0.42.0 | MIT |
| cargo | quote | 1.0.47 | MIT OR Apache-2.0 |
| cargo | r-efi | 7.2.0 | MIT OR Apache-2.0 OR LGPL-2.1-or-later |
| cargo | rand | 0.10.5 | MIT OR Apache-2.0 |
| cargo | rand_core | 0.10.1 | MIT OR Apache-2.0 |
| cargo | ref-cast | 1.0.27 | MIT OR Apache-2.0 |
| cargo | ref-cast-impl | 1.0.27 | MIT OR Apache-2.0 |
| cargo | regex-automata | 0.4.19 | MIT OR Apache-2.0 |
| cargo | regex-syntax | 0.8.12 | MIT OR Apache-2.0 |
| cargo | reqwest | 0.13.5 | MIT OR Apache-2.0 |
| cargo | ring | 0.17.14 | Apache-2.0 AND ISC |
| cargo | rmcp | 3.13.0 | Apache-2.0 |
| cargo | rusqlite | 0.44.0 | MIT |
| cargo | rust_decimal | 1.43.0 | MIT |
| cargo | rust_xlsxwriter | 0.106.0 | MIT OR Apache-2.0 |
| cargo | rustc_version | 0.4.1 | MIT OR Apache-2.0 |
| cargo | rustls | 0.23.49 | Apache-2.0 OR ISC OR MIT |
| cargo | rustls-native-certs | 0.8.5 | Apache-2.0 OR ISC OR MIT |
| cargo | rustls-pemfile | 2.2.0 | Apache-2.0 OR ISC OR MIT |
| cargo | rustls-pki-types | 1.16.0 | MIT OR Apache-2.0 |
| cargo | rustls-platform-verifier | 0.7.1 | MIT OR Apache-2.0 |
| cargo | rustls-platform-verifier-android | 0.2.0 | MIT OR Apache-2.0 |
| cargo | rustls-webpki | 0.103.17 | ISC |
| cargo | rustversion | 1.0.23 | MIT OR Apache-2.0 |
| cargo | ryu | 1.0.23 | Apache-2.0 OR BSL-1.0 |
| cargo | same-file | 1.0.6 | Unlicense/MIT |
| cargo | schannel | 0.1.31 | MIT |
| cargo | schemars | 1.2.3 | MIT |
| cargo | schemars_derive | 1.2.3 | MIT |
| cargo | scopeguard | 1.2.0 | MIT OR Apache-2.0 |
| cargo | security-framework | 3.7.0 | MIT OR Apache-2.0 |
| cargo | security-framework-sys | 2.17.0 | MIT OR Apache-2.0 |
| cargo | semver | 1.0.28 | MIT OR Apache-2.0 |
| cargo | serde | 1.0.230 | MIT OR Apache-2.0 |
| cargo | serde_core | 1.0.230 | MIT OR Apache-2.0 |
| cargo | serde_derive | 1.0.230 | MIT OR Apache-2.0 |
| cargo | serde_derive_internals | 0.30.0 | MIT OR Apache-2.0 |
| cargo | serde_json | 1.0.157 | MIT OR Apache-2.0 |
| cargo | serde_path_to_error | 0.1.20 | MIT OR Apache-2.0 |
| cargo | serde_urlencoded | 0.7.1 | MIT/Apache-2.0 |
| cargo | sha2 | 0.11.3 | MIT OR Apache-2.0 |
| cargo | sharded-slab | 0.1.7 | MIT |
| cargo | shlex | 2.0.1 | MIT OR Apache-2.0 |
| cargo | signal-hook-registry | 1.4.9 | MIT OR Apache-2.0 |
| cargo | simd_cesu8 | 1.2.1 | Apache-2.0 OR MIT |
| cargo | simd-adler32 | 0.3.10 | MIT |
| cargo | simdutf8 | 0.1.5 | MIT OR Apache-2.0 |
| cargo | slab | 0.4.12 | MIT |
| cargo | smallvec | 1.16.6 | MIT OR Apache-2.0 |
| cargo | socket2 | 0.6.7 | MIT OR Apache-2.0 |
| cargo | spin | 0.9.9 | MIT |
| cargo | sse-stream | 0.2.6 | MIT OR Apache-2.0 |
| cargo | stable_deref_trait | 1.2.1 | MIT OR Apache-2.0 |
| cargo | subtle | 2.6.1 | BSD-3-Clause |
| cargo | syn | 2.0.119 | MIT OR Apache-2.0 |
| cargo | syn | 3.0.10 | MIT OR Apache-2.0 |
| cargo | sync_wrapper | 1.0.3 | Apache-2.0 |
| cargo | synstructure | 0.14.0 | MIT |
| cargo | thiserror | 2.0.21 | MIT OR Apache-2.0 |
| cargo | thiserror-impl | 2.0.21 | MIT OR Apache-2.0 |
| cargo | thread_local | 1.1.10 | MIT OR Apache-2.0 |
| cargo | time | 0.3.55 | MIT OR Apache-2.0 |
| cargo | time-core | 0.1.9 | MIT OR Apache-2.0 |
| cargo | time-macros | 0.2.32 | MIT OR Apache-2.0 |
| cargo | tinystr | 0.8.5 | Unicode-3.0 |
| cargo | tinyvec | 1.13.3 | Zlib OR Apache-2.0 OR MIT |
| cargo | tokio | 1.54.2 | MIT |
| cargo | tokio-macros | 2.7.2 | MIT |
| cargo | tokio-rustls | 0.26.6 | MIT OR Apache-2.0 |
| cargo | tokio-stream | 0.1.19 | MIT |
| cargo | tokio-util | 0.7.20 | MIT |
| cargo | tower | 0.5.3 | MIT |
| cargo | tower-http | 0.6.11 | MIT |
| cargo | tower-http | 0.7.1 | MIT |
| cargo | tower-layer | 0.3.3 | MIT |
| cargo | tower-service | 0.3.3 | MIT |
| cargo | tracing | 0.1.44 | MIT |
| cargo | tracing-attributes | 0.1.32 | MIT |
| cargo | tracing-core | 0.1.37 | MIT |
| cargo | tracing-subscriber | 0.3.23 | MIT |
| cargo | try-lock | 0.2.5 | MIT |
| cargo | typed-path | 0.13.0 | MIT OR Apache-2.0 |
| cargo | typenum | 1.20.1 | MIT OR Apache-2.0 |
| cargo | unicode-general-category | 1.1.0 | Apache-2.0 |
| cargo | unicode-ident | 1.0.27 | (MIT OR Apache-2.0) AND Unicode-3.0 |
| cargo | unicode-normalization | 0.1.26 | (MIT OR Apache-2.0) AND Unicode-3.0 |
| cargo | untrusted | 0.7.1 | ISC |
| cargo | untrusted | 0.9.0 | ISC |
| cargo | url | 2.5.9 | MIT OR Apache-2.0 |
| cargo | utf_types | 1.0.0 | Apache-2.0 OR MIT |
| cargo | utf16_iter | 1.1.0 | Apache-2.0 OR MIT |
| cargo | utf8_iter | 1.1.0 | Apache-2.0 OR MIT |
| cargo | utoipa | 6.0.0 | MIT OR Apache-2.0 |
| cargo | utoipa-gen | 6.0.1 | MIT OR Apache-2.0 |
| cargo | uuid | 1.29.3 | Apache-2.0 OR MIT |
| cargo | vcpkg | 0.2.15 | MIT/Apache-2.0 |
| cargo | version_check | 0.9.5 | MIT/Apache-2.0 |
| cargo | walkdir | 2.5.1 | Unlicense/MIT |
| cargo | want | 0.3.2 | MIT |
| cargo | wasi | 0.11.1+wasi-snapshot-preview1 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT |
| cargo | wasm-bindgen | 0.2.130 | MIT OR Apache-2.0 |
| cargo | wasm-bindgen-futures | 0.4.80 | MIT OR Apache-2.0 |
| cargo | wasm-bindgen-macro | 0.2.130 | MIT OR Apache-2.0 |
| cargo | wasm-bindgen-macro-support | 0.2.130 | MIT OR Apache-2.0 |
| cargo | wasm-bindgen-shared | 0.2.130 | MIT OR Apache-2.0 |
| cargo | wasm-streams | 0.5.0 | MIT OR Apache-2.0 |
| cargo | web-sys | 0.3.107 | MIT OR Apache-2.0 |
| cargo | web-time | 1.1.0 | MIT OR Apache-2.0 |
| cargo | webpki-root-certs | 1.0.12 | CDLA-Permissive-2.0 |
| cargo | winapi-util | 0.1.11 | Unlicense OR MIT |
| cargo | windows_aarch64_gnullvm | 0.52.6 | MIT OR Apache-2.0 |
| cargo | windows_aarch64_msvc | 0.52.6 | MIT OR Apache-2.0 |
| cargo | windows_i686_gnu | 0.52.6 | MIT OR Apache-2.0 |
| cargo | windows_i686_gnullvm | 0.52.6 | MIT OR Apache-2.0 |
| cargo | windows_i686_msvc | 0.52.6 | MIT OR Apache-2.0 |
| cargo | windows_x86_64_gnu | 0.52.6 | MIT OR Apache-2.0 |
| cargo | windows_x86_64_gnullvm | 0.52.6 | MIT OR Apache-2.0 |
| cargo | windows_x86_64_msvc | 0.52.6 | MIT OR Apache-2.0 |
| cargo | windows-link | 0.2.1 | MIT OR Apache-2.0 |
| cargo | windows-sys | 0.52.0 | MIT OR Apache-2.0 |
| cargo | windows-sys | 0.61.2 | MIT OR Apache-2.0 |
| cargo | windows-targets | 0.52.6 | MIT OR Apache-2.0 |
| cargo | write16 | 1.0.0 | Apache-2.0 OR MIT |
| cargo | writeable | 0.6.4 | Unicode-3.0 |
| cargo | yoke | 0.8.4 | Unicode-3.0 |
| cargo | yoke-derive | 0.8.4 | Unicode-3.0 |
| cargo | zerofrom | 0.1.8 | Unicode-3.0 |
| cargo | zerofrom-derive | 0.1.8 | Unicode-3.0 |
| cargo | zeroize | 1.9.2 | Apache-2.0 OR MIT |
| cargo | zeroize_derive | 1.5.0 | Apache-2.0 OR MIT |
| cargo | zerotrie | 0.2.5 | Unicode-3.0 |
| cargo | zerovec | 0.11.9 | Unicode-3.0 |
| cargo | zerovec-derive | 0.11.7 | Unicode-3.0 |
| cargo | zip | 9.9.0 | MIT |
| cargo | zlib-rs | 0.6.9 | Zlib |
| cargo | zmij | 1.0.23 | MIT |
| cargo | zopfli | 0.8.4 | Apache-2.0 |
| cargo | zstd | 0.14.5 | BSD-3-Clause |
| cargo | zstd-safe | 8.4.0 | BSD-3-Clause |
| cargo | zstd-sys | 2.2.0+zstd.1.6.0 | BSD-3-Clause AND BSD-2-Clause |
| npm | @jridgewell/gen-mapping | 0.3.13 | MIT |
| npm | @jridgewell/remapping | 2.3.5 | MIT |
| npm | @jridgewell/resolve-uri | 3.1.3 | MIT |
| npm | @jridgewell/sourcemap-codec | 1.6.0 | MIT |
| npm | @jridgewell/trace-mapping | 0.3.31 | MIT |
| npm | @oxc-project/types | 0.161.0 | MIT |
| npm | @playwright/test | 1.66.0 | Apache-2.0 |
| npm | @rolldown/binding-android-arm-eabi | 1.4.0 | MIT |
| npm | @rolldown/binding-android-arm64 | 1.4.0 | MIT |
| npm | @rolldown/binding-darwin-arm64 | 1.4.0 | MIT |
| npm | @rolldown/binding-darwin-x64 | 1.4.0 | MIT |
| npm | @rolldown/binding-freebsd-x64 | 1.4.0 | MIT |
| npm | @rolldown/binding-linux-arm-gnueabihf | 1.4.0 | MIT |
| npm | @rolldown/binding-linux-arm64-gnu | 1.4.0 | MIT |
| npm | @rolldown/binding-linux-arm64-musl | 1.4.0 | MIT |
| npm | @rolldown/binding-linux-ppc64-gnu | 1.4.0 | MIT |
| npm | @rolldown/binding-linux-s390x-gnu | 1.4.0 | MIT |
| npm | @rolldown/binding-linux-x64-gnu | 1.4.0 | MIT |
| npm | @rolldown/binding-linux-x64-musl | 1.4.0 | MIT |
| npm | @rolldown/binding-openharmony-arm64 | 1.4.0 | MIT |
| npm | @rolldown/binding-wasm32-wasi | 1.4.0 | MIT |
| npm | @rolldown/binding-win32-arm64-msvc | 1.4.0 | MIT |
| npm | @rolldown/binding-win32-x64-msvc | 1.4.0 | MIT |
| npm | @rolldown/pluginutils | 1.1.2 | MIT |
| npm | @sveltejs/acorn-typescript | 1.0.13 | MIT |
| npm | @sveltejs/load-config | 0.2.4 | MIT |
| npm | @sveltejs/vite-plugin-svelte | 7.3.3 | MIT |
| npm | @types/chai | 5.2.3 | MIT |
| npm | @types/deep-eql | 4.0.2 | MIT |
| npm | @types/estree | 1.0.11 | MIT |
| npm | @vitest/mocker | 5.1.2 | MIT |
| npm | @vitest/spy | 5.1.2 | MIT |
| npm | acorn | 8.19.2 | MIT |
| npm | aria-query | 5.3.1 | Apache-2.0 |
| npm | assertion-error | 2.0.1 | MIT |
| npm | axe-core | 4.14.1 | MPL-2.0 |
| npm | axobject-query | 4.1.0 | Apache-2.0 |
| npm | chai | 6.3.0 | MIT |
| npm | chokidar | 4.0.3 | MIT |
| npm | clsx | 2.1.1 | MIT |
| npm | detect-libc | 2.1.2 | Apache-2.0 |
| npm | devalue | 6.0.4 | MIT |
| npm | es-module-lexer | 2.3.2 | MIT |
| npm | esm-env | 1.2.2 | MIT |
| npm | esrap | 2.4.2 | MIT |
| npm | estree-walker | 3.0.3 | MIT |
| npm | expect-type | 1.4.0 | Apache-2.0 |
| npm | fdir | 6.5.0 | MIT |
| npm | fsevents | 2.3.3 | MIT |
| npm | is-reference | 3.0.3 | MIT |
| npm | lightningcss | 1.33.0 | MPL-2.0 |
| npm | lightningcss-android-arm64 | 1.33.0 | MPL-2.0 |
| npm | lightningcss-darwin-arm64 | 1.33.0 | MPL-2.0 |
| npm | lightningcss-darwin-x64 | 1.33.0 | MPL-2.0 |
| npm | lightningcss-freebsd-x64 | 1.33.0 | MPL-2.0 |
| npm | lightningcss-linux-arm-gnueabihf | 1.33.0 | MPL-2.0 |
| npm | lightningcss-linux-arm64-gnu | 1.33.0 | MPL-2.0 |
| npm | lightningcss-linux-arm64-musl | 1.33.0 | MPL-2.0 |
| npm | lightningcss-linux-x64-gnu | 1.33.0 | MPL-2.0 |
| npm | lightningcss-linux-x64-musl | 1.33.0 | MPL-2.0 |
| npm | lightningcss-win32-arm64-msvc | 1.33.0 | MPL-2.0 |
| npm | lightningcss-win32-x64-msvc | 1.33.0 | MPL-2.0 |
| npm | locate-character | 3.0.0 | MIT |
| npm | magic-string | 0.30.21 | MIT |
| npm | magic-string | 1.4.5 | MIT |
| npm | magic-string | 1.4.5 | MIT |
| npm | mri | 1.2.0 | MIT |
| npm | nanoid | 3.3.20 | MIT |
| npm | napi-windows-process-start-time | 0.1.0 | MIT |
| npm | obug | 3.0.0 | MIT |
| npm | orderedmap | 2.1.1 | MIT |
| npm | picocolors | 1.1.1 | ISC |
| npm | picomatch | 4.0.7 | MIT |
| npm | playwright | 1.66.0 | Apache-2.0 |
| npm | playwright-core | 1.66.0 | Apache-2.0 |
| npm | postcss | 8.5.35 | MIT |
| npm | prosemirror-commands | 1.7.2 | MIT |
| npm | prosemirror-history | 1.5.3 | MIT |
| npm | prosemirror-inputrules | 1.7.0 | MIT |
| npm | prosemirror-keymap | 1.2.3 | MIT |
| npm | prosemirror-model | 1.25.13 | MIT |
| npm | prosemirror-state | 1.4.4 | MIT |
| npm | prosemirror-transform | 1.13.0 | MIT |
| npm | prosemirror-view | 1.44.3 | MIT |
| npm | readdirp | 4.1.2 | MIT |
| npm | rolldown | 1.4.0 | MIT |
| npm | rope-sequence | 1.3.4 | MIT |
| npm | sade | 1.8.1 | MIT |
| npm | source-map-js | 1.3.0 | BSD-3-Clause |
| npm | std-env | 4.3.0 | MIT |
| npm | svelte | 5.61.0 | MIT |
| npm | svelte-check | 4.8.0 | MIT |
| npm | tinybench | 6.2.5 | MIT |
| npm | tinyexec | 1.5.1 | MIT |
| npm | tinyglobby | 0.2.17 | MIT |
| npm | typescript | 6.0.3 | Apache-2.0 |
| npm | vite | 8.4.2 | MIT |
| npm | vitefu | 1.1.4 | MIT |
| npm | vitest | 5.1.2 | MIT |
| npm | w3c-keyname | 2.2.8 | MIT |
| npm | why-is-node-running | 3.2.1 | MIT |
| npm | zimmerframe | 1.1.5 | MIT |

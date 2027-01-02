<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/nookrel-banner-dark.png" />
    <source media="(prefers-color-scheme: light)" srcset="assets/nookrel-banner-light.png" />
    <img src="assets/nookrel-banner-dark.png" alt="Nookrel — Self-Hosted Single-Process Project Workspace in Rust, Svelte 5 &amp; SQLite with Docs, Tables, Workbooks, AI &amp; MCP" width="100%" />
  </picture>
</p>

<h1 align="center">Nookrel</h1>

<p align="center">
  <strong>A place for every project. Your projects. Your workspace. Your data.</strong>
</p>

<p align="center">
  Self-hosted, single-process project collaboration workspace built in <strong>Rust + Svelte 5 + SQLite (WAL &amp; FTS5)</strong> — uniting <strong>Projects, Tasks, Docs, Immutable Files, Structured Tables, Rust/WASM Spreadsheets, Built-in AI &amp; an 81-Tool Remote MCP Server</strong> in one &lt;50 MiB container or native Linux binary.
</p>

<p align="center">
  <a href="https://github.com/ksahdsambn/Nookrel/releases"><img src="https://img.shields.io/github/v/release/ksahdsambn/Nookrel?style=flat-square&amp;color=38bdf8&amp;label=Release" alt="Latest GitHub Release" /></a>
  <a href="https://github.com/ksahdsambn/Nookrel/actions/workflows/ci-and-release.yml"><img src="https://img.shields.io/github/actions/workflow/status/ksahdsambn/Nookrel/ci-and-release.yml?branch=main&amp;style=flat-square&amp;label=CI" alt="CI and Release Status" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-Apache%202.0-2dd4bf?style=flat-square" alt="License: Apache-2.0" /></a>
  <a href="https://very-tobi-my-project-2026-948d8182.koyeb.app" target="_blank"><img src="https://img.shields.io/badge/Live%20Demo-Try%20Now-0ea5e9?style=flat-square" alt="Live Demo" /></a>
  <a href="https://github.com/ksahdsambn/Nookrel/pkgs/container/nookrel"><img src="https://img.shields.io/badge/Docker-AMD64%20%7C%20ARM64%20%3C50%20MiB-2563eb?style=flat-square" alt="Docker AMD64 and ARM64 under 50 MiB" /></a>
  <br />
  <img src="https://img.shields.io/badge/Stack-Rust%20%2B%20Svelte%205%20%2B%20SQLite%20WAL%2FFTS5-f97316?style=flat-square" alt="Rust + Svelte 5 + SQLite WAL/FTS5" />
  <img src="https://img.shields.io/badge/Idle%20RAM-%3C35%20MiB-10b981?style=flat-square" alt="Idle RAM under 35 MiB" />
  <img src="https://img.shields.io/badge/MCP-81%20Tools%20%C2%B7%20OpenAPI%203.1-8b5cf6?style=flat-square" alt="Remote MCP 81 Tools and OpenAPI 3.1" />
  <a href="#中文"><img src="https://img.shields.io/badge/i18n-English%20%7C%20%E7%AE%80%E4%BD%93%E4%B8%AD%E6%96%87-14b8a6?style=flat-square" alt="Bilingual English and Simplified Chinese" /></a>
</p>

<p align="center">
  <strong><a href="#english">English</a></strong> &nbsp;·&nbsp; <strong><a href="#中文">简体中文</a></strong>
</p>

<p align="center">
  <a href="#en-demo">Live Demo</a> ·
  <a href="#en-visual-tour">Visual Tour</a> ·
  <a href="#en-features">Core Features</a> ·
  <a href="#en-comparison">Why Nookrel</a> ·
  <a href="#en-use-cases">Use Cases</a> ·
  <a href="#en-architecture">Architecture &amp; Benchmarks</a> ·
  <a href="#en-security">Security &amp; Ops</a> ·
  <a href="#en-quickstart">Quick Start</a> ·
  <a href="#en-api-mcp">API &amp; MCP</a> ·
  <a href="#en-brand">Brand Kit</a> ·
  <a href="#en-faq">FAQ</a> ·
  <a href="#en-docs">Docs</a>
</p>

---

<a id="english"></a>

## What Is Nookrel?

**Nookrel** (`v0.4.10`, **Apache-2.0**) is an open-source, **self-hosted project management and team collaboration workspace** engineered from the ground up in **Rust**, **Svelte 5**, and **bundled SQLite (WAL + FTS5)**. Designed as a lightweight, sovereign, all-in-one alternative to fragmented cloud SaaS tools (**Notion**, **Linear**, **Airtable**, **Google Sheets**) and heavy multi-container self-hosted stacks (**Plane**, **AppFlowy**, **OpenProject**), Nookrel compiles into a **single resident process** listening on **one HTTP port**.

- **Zero external infrastructure at runtime**: No PostgreSQL, MySQL, Redis, Elasticsearch, RabbitMQ, MinIO, Node.js, Python, or headless Chromium sidecars.
- **Runs effortlessly on $5 hardware**: `< 35 MiB` idle RSS on a 1 vCPU / 1 GiB no-swap VPS (tested down to 512 MiB native & 256 MiB container), `< 2s` cold start, and a `< 50 MiB` compressed multi-arch Docker image (`linux/amd64` & `linux/arm64`).
- **Complete workspace depth**: Private isolated projects, List/Kanban/Calendar tasks, ProseMirror rich docs with native pure-Rust CJK/Latin PDF export, content-addressed 1 GiB resumable file vault, 5-view structured tables with exact-decimal formulas & sensitive-column isolation, 61-function Rust/WASM online spreadsheets, BYO-LLM AI change plans, and a production **81-tool Remote MCP server** + **74-endpoint REST API v1**.
- **First-class bilingual UX**: 3,201 i18n keys at 1:1 parity across **English (`en`)** and **Simplified Chinese (`zh-CN`)**, backed by a 194-term glossary and WCAG AA / `axe-core` accessibility verification.

---

<a id="en-demo"></a>

## Live Demo

Explore Nookrel's **iOS 26 Liquid Glass** interface, Dual-Mode Tables, Rust/WASM Workbooks, Docs, and Agent governance directly in your browser — zero installation required:

| Field | Value |
| --- | --- |
| **Demo URL** | [https://very-tobi-my-project-2026-948d8182.koyeb.app](https://very-tobi-my-project-2026-948d8182.koyeb.app) |
| **Username** | `nookrel` |
| **Password** | `nookrel@admin` |

> [!WARNING]
> **Public Demo Notice**: This is a shared public evaluation instance and its data may be reset periodically. **Do not upload confidential, personal, or production data.**

---

<a id="en-visual-tour"></a>

## Visual Tour — iOS 26 Liquid Glass Dual-Theme UI

Nookrel ships an original **iOS 26 Liquid Glass** design system featuring **Deep Obsidian Dark** and **Pearl Frost Light** dual themes, 60fps Web Worker refraction rendering, and **zero external fonts or third-party CDNs** — everything is embedded and pre-compressed right inside the binary for air-gapped or low-latency environments.

<p align="center">
  <img src="assets/showcase/workspace-dual-theme.png" alt="Nookrel iOS 26 Liquid Glass dual-theme workspace showing Deep Obsidian Dark and Pearl Frost Light modes" width="100%" />
</p>

- **4 Fixed Global Navigations**: `Projects` · `Progress` · `Activity` · `Me` (`项目` · `进展` · `动态` · `我自己`) keep cognitive load low across every project.
- **Instant Bilingual & Theme Switching**: Switch between `en` / `zh-CN` and Dark / Light themes per user with zero layout shift.
- **Accessible by Default**: High-contrast tokens verified against **WCAG AA** and automated **`axe-core`** checks.

---

<a id="en-features"></a>

## Core Features Illustrated

### 1. Projects, Tasks, Rich Docs & Immutable File Center

<p align="center">
  <img src="assets/showcase/docs-tasks-files.png" alt="Nookrel projects, tasks in List/Kanban/Calendar views, ProseMirror rich document editor with pure-Rust PDF export, and immutable file center" width="100%" />
</p>

- **Projects & Collaboration**:
  - Single root team hosting strictly isolated private projects — unauthorized access always returns `404` with zero metadata leakage.
  - Customizable project home modules, reusable project templates, structure-only project copying, project archiving, and a 30-day recycle bin.
  - **Atomic Member Deletion (`v0.4.10`)**: Cleanly remove members with deterministic task and Agent handover so no ownership or audit trail is orphaned.
- **Tasks & Progress**:
  - **3 synchronized views**: List, Kanban Board, and Calendar, plus nested subtasks, non-cyclic task dependencies, and timezone-aware recurring tasks.
  - Accurate top-level progress rollups across authorized projects, threaded comments, and **SSE real-time notifications**.
- **ProseMirror Block Docs & Pure-Rust PDF**:
  - Slash commands, Markdown shortcuts, tables, checklists, link/image pickers, **offline local draft protection**, **single-writer edit leases**, and version diff & restore.
  - Faithful **Markdown & DOCX round-trip** plus a **built-in pure-Rust PDF engine** (`ttf-parser` + `subsetter` + `GNU Unifont` OFL-1.1) embedding subsetted **CJK + Latin** glyphs completely offline — zero Chromium or LaTeX required.
- **Content-Addressed Immutable File Center**:
  - Resumable chunked uploads up to **1 GiB**, immutable content-addressed original objects, version history, and **zero public static hotlinks** (every download enforces live project authorization).

---

### 2. Dual-Mode Tables: Structured Database Tables & Full Online Workbooks

<p align="center">
  <img src="assets/showcase/dual-mode-tables.png" alt="Nookrel dual-mode tables: 5-view structured database tables with sensitive column controls and 61-function Rust/WASM online spreadsheets" width="100%" />
</p>

Nookrel eliminates the painful choice between an Airtable-style relational database and an Excel-style freeform spreadsheet by shipping **both** natively:

- **Structured Data Tables**:
  - Stable record & field IDs with **Excel-style 1-click inline editing**, quick-add rows, and a **bidirectional virtual grid** tested at **100,000 rows × 50 fields** (indexed filter/sort P95 `< 2s`).
  - **5 Views**: Grid, Kanban, Calendar, Gallery, and Form.
  - **20+ Strong Field Types**: Leading-zero-preserving text/IDs, URL/email/phone, exact `rust_decimal` integer/decimal/percent/**currency (strictly preventing cross-currency mixing)**, checkbox, single/multi select, date/datetime/duration, member/agent/task/document/attachment references, auto-number, audit fields, and AI autofill.
  - **Cross-Table Relations & Deterministic Formulas**: Same-project `1-1` / `1-N` / `N-M` relations, `lookup`, `rollup`, and **8 categories of deterministic field formulas** with static AST validation and cycle detection.
  - **Sensitive Columns (`is_sensitive=1`)**: Guaranteed **zero-leak** across UI, full-text search, formulas, rollups, exports, AI prompts, and Webhooks.
  - **Zero-Write Dry-Run Import & Soft-Delete Recycle Bin**: CSV/XLSX import with `plan` preview, partial row retry, rollback, and **50 MB (`68,445` rows) O(1)-memory streaming CSV import**.
- **Full Online Workbooks (Same-Source Rust + WASM Engine)**:
  - Multi-sheet spreadsheets powered by the shared `nookrel-domain` **61-function calculation engine** compiled identically to server Rust and browser WASM (`XLOOKUP`, `FILTER`, `SORT`, `UNIQUE`, `SEQUENCE`, `LET`, `PMT`, `NPV`, `IRR`, `SUMIFS`, `COUNTIFS`, `AVERAGEIFS`, `NETWORKDAYS`, `WORKDAY`, `EOMONTH`, `DATEDIF`, and more).
  - Charts, pivot tables, and **faithful XLSX round-trip** that preserves the immutable original `.xlsx`, generates a structured `XlsxCompatReport`, and hard-blocks VBA macros and ZIP bombs.
  - Verified performance: **100,000 cells / 10,000 formulas across 5 sheets** recalculate in `~1.1s` (server Rust) and `~1.3s` (browser WASM).

---

### 3. Built-in AI & Governed External Agents (81 MCP Tools + 74 REST Endpoints)

<p align="center">
  <img src="assets/showcase/ai-mcp-agents.png" alt="Nookrel built-in BYO-LLM AI change plans and governed external Agent architecture with 81 Remote MCP tools, 74 REST API v1 endpoints, and signed Webhooks" width="100%" />
</p>

- **Built-in BYO-LLM AI Copilot (Optional & 100% Offline-Safe)**:
  - Connect your own OpenAI-compatible or native LLM endpoints with editable/rotatable/deletable encrypted keys and strict **SSRF allowlist** protection.
  - Every AI write generates a **change plan diff preview** with **per-item human approval** and **reversible operation batches**.
  - Runs **100% offline** with all core collaboration features intact when no LLM is configured.
- **Governed External Agents & Human-in-the-Loop Dispatch**:
  - Dedicated **Agent identities** scoped to explicit projects and resource categories — Agents can **never** hold `root_admin` privileges.
  - Full **Task Dispatch → Claim → Lease Renew → Delivery → Human Review** loop (`409 AGENT_TASK_REQUIRES_DELIVERY_FLOW` hard-blocks Agents from bypassing human review via direct completion).
  - **81 Remote MCP Tools** (`nookrel.*`) over native Rust Streamable HTTP (`/mcp`) with **OAuth 2.1 + PKCE `S256` (RFC 9728)** or `nka_mcp_*` Bearer tokens.
  - **74 REST API v1 Endpoints** (`/api/v1/ext/**`, OpenAPI 3.1.0 at `/api/v1/openapi.json`) with `Idempotency-Key`, optimistic locking (`expected_version`), and cursor pagination.
  - **HMAC-SHA256 Signed Webhooks** with anti-replay timestamps, per-hop redirect SSRF protection, exponential backoff, and dead-letter manual resend — plus **1-click Emergency Revoke** that terminates all Agent credentials and active dispatches in one atomic transaction.

---

<a id="en-comparison"></a>

## Why Nookrel? Core Advantages & Comparison Matrix

Most self-hosted workspaces force a painful trade-off: either give up spreadsheets, rich docs, and AI/MCP governance, or maintain a 6-container cluster eating 4–8 GiB of RAM just to stay idle. Nookrel delivers the full workspace in one ultra-lean Rust binary.

| Evaluation Criterion | **Nookrel (`v0.4.10`)** | **Cloud SaaS** *(Notion / Linear / Airtable)* | **Heavy Self-Hosted Stacks** *(Plane / AppFlowy / OpenProject)* |
| --- | --- | --- | --- |
| **Deployment Footprint** | **1 process, 1 port, 1 SQLite DB** (`< 50 MiB` image, native binary or Docker) | Vendor-hosted multi-tenant cloud | 4–10+ containers (PostgreSQL, Redis, MinIO, queues, workers, search) |
| **Idle Memory (RAM)** | **`< 35 MiB` idle RSS** (runs on 512 MiB–1 GiB no-swap VPS) | N/A (SaaS) | Typically `2 GiB – 8+ GiB` RAM at idle |
| **Cold Start Time** | **`< 2s`** | N/A | `30s – 180s+` across dependent services |
| **Data Sovereignty & Air-Gap** | **100% local**, zero external fonts/CDNs, zero cloud telemetry | Data stored on third-party vendor servers | Self-hosted, often requires external fonts/OAuth/S3 services |
| **Docs + Tables + Real Spreadsheets** | **All built-in**: ProseMirror Docs + Pure-Rust PDF + 5-view Tables + **61-fn Rust/WASM Workbooks** | Split across 2–3 separate paid subscriptions | Usually strong in 1 area (issues *or* docs); lacks full WASM spreadsheet engine |
| **Native MCP & Agent Governance** | **81 Remote MCP tools** (`/mcp`, OAuth 2.1 + PKCE), 74 REST APIs, `409` human review gate, 1-click Emergency Revoke | Partial or beta APIs; limited self-hosted governance | Basic REST/webhooks; rarely ships native MCP + lease/delivery review loop |
| **Sensitive Column Zero-Leak** | **Enforced natively (`is_sensitive=1`)** across UI, FTS5, formulas, exports, AI & Webhooks | Plan-gated or partial | Rarely enforced across search, formulas, and AI channels |
| **Zero-Secret Container Security** | **Read-only rootfs**, `--cap-drop=ALL`, isolated `master.key`/`backup.key` (`:ro`), zero baked secrets | Shared vendor infrastructure | Frequently relies on plaintext `.env` DB passwords & multi-service secrets |
| **Backup & Disaster Recovery** | **Streaming encrypted offline backups** + quarantined restore + auto `auth_generation` session revocation | Vendor-managed exports (limited fidelity) | Requires coordinated `pg_dump` + object store snapshots + Redis flush |
| **Per-Seat Licensing Cost** | **Free & Open Source (`Apache-2.0`)** — zero per-seat fees | `$10–$25+ / user / month` per tool | Open-core paywalls for SSO, audit logs, AI, or advanced views |

---

<a id="en-use-cases"></a>

## Scope of Application, Ideal Use Cases & Explicit Non-Goals

<p align="center">
  <img src="assets/showcase/use-cases-comparison.png" alt="Nookrel scope of application, ideal team use cases, and comparison against SaaS and heavy self-hosted stacks" width="100%" />
</p>

### 6 Best-Fit Scenarios

1. **Lean Engineering & Product Teams (5–100 Members)**: Consolidate sprint tasks, technical specs, structured issue/CRM tables, and release spreadsheets on a single `$5–$10/mo` VPS with zero DevOps drag.
2. **AI-Native & Agent-Assisted Workflows**: Let coding agents, Claude Desktop, Cursor, or custom MCP clients read context, execute structured edits, and deliver tasks through Nookrel's **81-tool Remote MCP server** under strict human review gates and instant revocation.
3. **Privacy-First & Air-Gapped Intranets**: Law firms, research labs, financial ops, and sovereign enterprises needing **zero external CDNs/fonts**, offline pure-Rust CJK/Latin PDF export, encrypted backups, and strict `is_sensitive=1` field isolation.
4. **Bilingual Cross-Border Teams (`en` / `zh-CN`)**: Distributed English and Chinese teams collaborating in one workspace with 3,201 1:1 localized UI keys and consistent 194-term domain terminology.
5. **Spreadsheet-Heavy Operations Moving Off Fragile Files**: Teams managing pricing models, inventory, or project budgets who need **exact `rust_decimal` currency math**, **61-function Excel-compatible workbooks**, and immutable `.xlsx` archiving.
6. **Homelabbers, Indie Studios & Solopreneurs**: Run a full Notion + Linear + Airtable + Excel replacement on a Raspberry Pi (`linux/arm64`), mini-PC, or 512 MiB–1 GiB cloud instance alongside your existing services.

### Explicit Non-Goals (Transparent Boundaries)

To stay fast, reliable, and single-process, Nookrel **intentionally does NOT aim to be**:

- **A multi-tenant public SaaS platform**: Nookrel is built for **one root team** per instance hosting up to ~100 members and ~100 isolated projects — not thousands of unrelated tenant organizations.
- **A real-time CRDT Google Docs / Figma multiplayer canvas**: Document editing uses a deterministic **single-writer edit lease + offline local drafts + version diff/restore** rather than high-memory CRDT sync clusters.
- **A macro-executing Excel server or BI data warehouse**: VBA macros (`.xlsm`) and external workbook data connections are deliberately blocked for security; structured tables target operational scale (tested at 100k rows × 50 fields), not petabyte OLAP lakes.
- **A built-in Git forge, CI runner, or video conferencing suite**: Pair Nookrel with GitHub/GitLab/Gitea via signed Webhooks, REST API v1, or Remote MCP.

---

<a id="en-architecture"></a>

## Single-Process Architecture, Tech Stack & Verified Benchmarks

<p align="center">
  <img src="assets/showcase/architecture-security.png" alt="Nookrel single-process Rust, Svelte 5, SQLite WAL/FTS5, and Rust/WASM architecture with zero-secret security model" width="100%" />
</p>

### Technology Stack

| Layer | Technologies & Implementation Details |
| --- | --- |
| **Backend Core** | Single-process **Rust** (`Axum 0.8`, `Tokio`, `Tower`), HTTP/SSE/MCP/REST unified on one port |
| **Database & Search** | Bundled **SQLite (`rusqlite`)** in **WAL mode** + **FTS5** full-text search + typed column indexes (`tbl_typed_indexes`) |
| **Cryptography & Compression** | **Argon2id** password hashing, **rustls** TLS, **BLAKE3** content hashing, **Zstandard** streaming compression, envelope encryption |
| **Math & Pure-Rust PDF** | **`rust_decimal`** exact currency/numeric arithmetic; pure-Rust **`ttf-parser` + `subsetter` + `GNU Unifont` (OFL-1.1)** offline CJK + Latin PDF generator |
| **Frontend UI** | Embedded, pre-compressed **Svelte 5** (Runes), strict TypeScript, **Vite 8**, **ProseMirror**, **iOS 26 Liquid Glass** dual themes, 60fps Web Worker refraction, **zero external fonts/CDNs** |
| **Shared Spreadsheet Core** | **`nookrel-domain`** Rust crate compiled natively for the server and to **WebAssembly (WASM)** for the browser — 100% identical 61-function recalculation |
| **Packaging & Distribution** | Multi-arch **`ghcr.io/ksahdsambn/nookrel:latest`** (`linux/amd64`, `linux/arm64`, read-only rootfs, `--cap-drop=ALL`, non-root) & native Linux binaries + hardened `systemd` + `SHA256SUMS.txt` |

### Verified Benchmarks & Production Scale Limits

All numbers below are verified directly against Nookrel's automated integration, scale, and soak test suites (no synthetic guesses):

| Metric / Workload | Verified Result | Notes |
| --- | --- | --- |
| **Idle Memory (RSS)** | **`< 35 MiB`** | Measured on 1 vCPU / 1 GiB no-swap host; low-spec challenge verified down to **512 MiB native** & **256 MiB container** |
| **Cold Start Time** | **`< 2s`** | Single binary startup + SQLite WAL readiness probe (`/health/ready`) |
| **Compressed Docker Image** | **`< 50 MiB`** | Multi-arch `linux/amd64` & `linux/arm64`, zero runtime sidecars |
| **Structured Table Scale** | **100,000 rows × 50 fields** | Indexed filter/sort **P95 `< 2s`** on a single SQLite database |
| **Workbook Recalculation** | **`~1.1s` Server Rust / `~1.3s` Browser WASM** | **100,000 cells / 10,000 formulas** across 5 linked sheets |
| **Large File Uploads** | **1 GiB resumable chunked uploads** | Content-addressed immutable storage with SHA-256 / BLAKE3 integrity |
| **Streaming CSV Import** | **50 MB (`68,445` rows)** | Constant **O(1) memory** streaming parser with batched typed index sync |
| **Multi-User & Concurrency** | **100 members · 100 projects · 30 concurrent identities** | Verified with cross-channel RBAC isolation (`404` zero-leak) |
| **Long-Running Stability** | **72-hour continuous soak test** | Verified zero memory leak, stable WAL checkpointing, and uninterrupted SSE/API responsiveness |

---

<a id="en-security"></a>

## Zero-Secret Security & Built-in Operations

> [!IMPORTANT]
> **Zero-Secret Image & Repository Principle**: Neither this repository nor any official or self-built Docker image contains default passwords, hardcoded keys, or third-party credentials.

1. **Physically Isolated Dual Root Keys (`master.key` & `backup.key`)**:
   - Mandatory in `production` and `staging`, generated locally on the host (`0400`/`0600`), stored outside data/backup volumes, and mounted read-only (`:ro`) or under `/etc/nookrel/`.
   - All third-party secrets (LLM API keys, SMTP TLS/AUTH credentials, Webhook signing secrets) are entered post-setup in Web System Settings and **envelope-encrypted** inside SQLite using `master.key`.
2. **One-Time Sealed Bootstrap Token (`NOOKREL_OWNER_INIT_TOKEN`)**:
   - Once the first root administrator is initialized, the bootstrap endpoint is **atomically and permanently sealed** in SQLite. If unset on a fresh database, Nookrel prints a one-time token to stdout at startup.
3. **3-Channel Credential Isolation**:
   - Web session cookies, REST API keys (`nka_rest_*`), and MCP/OAuth 2.1 tokens (`nka_mcp_*`) are strictly isolated and non-interchangeable. API/MCP tokens are shown in plaintext **once** at creation and stored strictly as SHA-256 hashes.
4. **Hardened Container & `systemd` Runtime**:
   - Docker runs non-root (`NOOKREL_UID:NOOKREL_GID`), `read_only: true`, `cap_drop: [ALL]`, `no-new-privileges:true`, and `tmpfs` `/tmp` (`noexec,nosuid`), binding to `127.0.0.1:8080` by default behind your TLS reverse proxy.
5. **Built-in Observability, Storage Guardrails & Disaster Recovery**:
   - **12 runtime metrics** + **7-category storage metering** with automatic **`75%` warning → `90%` degraded protection → Safe Read-Only (Safe-RO)** guardrails to prevent disk-full database corruption.
   - **Streaming encrypted offline backups** (`backup.key`) and **quarantined restore** that automatically increments `auth_generation` (instantly invalidating all old sessions, API keys, OAuth tokens, and pausing outbound Webhooks/automations until admin verification).

---

<a id="en-quickstart"></a>

## Quick Start & Deployment

### Option 1: Docker Compose (Recommended — Official GHCR Image)

```bash
# 1. Clone the repository
git clone https://github.com/ksahdsambn/Nookrel.git
cd Nookrel

# 2. Generate unique local master.key, backup.key (0600), and .env (auto-aligns host/container UID:GID)
chmod +x scripts/init-instance.sh
./scripts/init-instance.sh

# 3. Pull the multi-arch image (< 50 MiB) and start (binds 127.0.0.1:8080 by default)
docker compose pull
docker compose up -d
```

> [!TIP]
> Prefer building the multi-stage container locally from source (compiles WASM, Svelte 5 frontend, and Rust binary in one self-contained BuildKit build)?
> ```bash
> docker build -f app/packaging/Dockerfile.source -t nookrel:latest .
> ```

### Option 2: Linux VPS Native Single Binary (`systemd`)

Download `nookrel-linux-amd64` or `nookrel-linux-arm64` alongside `SHA256SUMS.txt` from [GitHub Releases](https://github.com/ksahdsambn/Nookrel/releases):

```bash
sha256sum -c SHA256SUMS.txt --ignore-missing
sudo bash app/packaging/systemd/install.sh ./nookrel-linux-amd64 app/packaging/systemd/nookrel.service
sudo cat /etc/nookrel/nookrel.env
sudo systemctl start nookrel
sudo systemctl status nookrel
```

### Option 3: Build from Source (Local Development)

Prerequisites: Stable Rust toolchain with `wasm32-unknown-unknown` target (no `cmake` or `make` needed) and Node.js `24.23.0`+.

```bash
node scripts/build-wasm.mjs
cd app/web && npm ci && npm run build && cd ../..
node scripts/precompress-web.mjs
cd app && cargo build --release --locked --bin nookrel
```

### Post-Setup Checklist

1. **Terminate HTTPS** in front of `127.0.0.1:8080` using Nginx, Caddy, or Traefik, and set `NOOKREL_EXTERNAL_URL` in `.env` (or `/etc/nookrel/nookrel.env`).
2. **Initialize the First Root Admin** in the browser using `NOOKREL_OWNER_INIT_TOKEN` from `.env`, then back up the issued **Admin Recovery Credential**, `master.key`, and `backup.key` offline in a vault separate from your server.
3. **Lock Down Bootstrap Config**: Set `NOOKREL_ALLOW_FIRST_INIT=false` and clear `NOOKREL_OWNER_INIT_TOKEN` in `.env`.
4. **Optional Integrations**: Configure SMTP, BYO-LLM endpoints, or External Agents & Webhooks inside **System Settings** whenever needed.

---

<a id="en-api-mcp"></a>

## Open API, Remote MCP (81 Tools) & Integrations

Nookrel serves its Web App, **74 REST API v1 endpoints** (`/api/v1/ext/**`, OpenAPI 3.1.0 at `/api/v1/openapi.json`), and **native Rust Streamable HTTP MCP server** (`/mcp`) on the exact same port.

### 81 Remote MCP Tools across 7 Functional Groups + Diagnostics

`tools/list` dynamically filters exposed tools to the authenticated Agent's granted projects and scopes:

| Group | Count | Registered Tool Namespace (`nookrel.*`) |
| --- | --- | --- |
| **1. Projects & Search** | 8 | `projects.{list,get,request_create,progress,activity}`, `projects.members.{list_changes,request_change}`, `search.query` |
| **2. Tasks, Comments & Agent Dispatch** | 15 | `tasks.{list,get,create,update,complete}`, `tasks.comments.{list,create}`, `agent.tasks.{poll,claim,renew,progress,block,pause_approval,deliver,deliveries.list}` |
| **3. Docs** | 7 | `docs.{list,get,read_blocks,create,diff_preview,local_edit,versions}` |
| **4. Structured Tables** | 15 | `tables.{list,create,export,schema.get,fields.create,fields.update,formulas.set,formulas.validate,relations.create,views.list,views.create,records.query,records.batch,records.aggregate,autofill.run}` |
| **5. Workbooks** | 14 | `workbooks.{list,create,export,recalc,verify,sheets.list,sheets.create,ranges.read,ranges.write,ranges.append,ranges.format,ranges.formula,versions.list,versions.save}` |
| **6. Files** | 7 | `files.{list,versions,parse_status,download,upload.create,upload.chunk,upload.complete}` |
| **7. Plans, Approvals & Runs** | 9 | `plans.{create,submit}`, `approvals.get`, `runs.{get,cancel,retry,request_restore}`, `resources.versions`, `result_refs.get` |
| **Read-Only Diagnostics** | 6 | `diag.{projects_scope,progress_probe,tasks_probe,tables_probe,workbooks_probe,files_probe}` |

### Quick REST API v1 & Remote MCP Examples

**1. Fetch OpenAPI 3.1.0 Spec & Query Projects via REST API v1 (`nka_rest_*`)**:

```bash
# Discover OpenAPI 3.1.0 schema
curl -sS "https://your-nookrel.example.com/api/v1/openapi.json" | head -c 400

# List authorized projects with cursor pagination and language negotiation
curl -sS "https://your-nookrel.example.com/api/v1/ext/projects?limit=20" \
  -H "Authorization: Bearer nka_rest_YOUR_API_KEY" \
  -H "Accept-Language: en"
```

**2. Connect Any MCP Client via Streamable HTTP (`/mcp`)**:

```json
{
  "mcpServers": {
    "nookrel": {
      "url": "https://your-nookrel.example.com/mcp",
      "headers": {
        "Authorization": "Bearer nka_mcp_YOUR_MCP_TOKEN"
      }
    }
  }
}
```

Or invoke `tools/list` directly over JSON-RPC (also supports **OAuth 2.1 + PKCE `S256`** via RFC 9728 metadata at `/.well-known/oauth-protected-resource`):

```bash
curl -sS -X POST "https://your-nookrel.example.com/mcp" \
  -H "Authorization: Bearer nka_mcp_YOUR_MCP_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}'
```

> Full REST, MCP, OAuth 2.1, Agent Dispatch lifecycle, and HMAC-SHA256 Webhook verification specs live in [05-api-mcp-agents-webhooks.md](app/docs/delivery/05-api-mcp-agents-webhooks.md).

---

<a id="en-brand"></a>

## Brand Assets & Logos

Official vector logos, wordmarks, adaptive banners, and OpenGraph social cards are bundled in `assets/`. See [docs/BRAND_KIT.md](docs/BRAND_KIT.md) for color tokens, clear-space rules, and usage guidelines.

| Asset | Preview | File Path | Usage |
| --- | :---: | --- | --- |
| **App Icon (Dark Theme)** | <img src="assets/nookrel-logo.svg" alt="Nookrel logo for dark backgrounds" width="56" /> | [`assets/nookrel-logo.svg`](assets/nookrel-logo.svg) | Dark surfaces, avatars, favicons |
| **App Icon (Light Theme)** | <img src="assets/nookrel-logo-light.svg" alt="Nookrel logo for light backgrounds" width="56" /> | [`assets/nookrel-logo-light.svg`](assets/nookrel-logo-light.svg) | Light surfaces, print, documentation |
| **Wordmark (Dark Theme)** | <img src="assets/nookrel-logo-wordmark.svg" alt="Nookrel wordmark for dark backgrounds" width="180" /> | [`assets/nookrel-logo-wordmark.svg`](assets/nookrel-logo-wordmark.svg) | Dark headers, decks, README banners |
| **Wordmark (Light Theme)** | <img src="assets/nookrel-logo-wordmark-light.svg" alt="Nookrel wordmark for light backgrounds" width="180" /> | [`assets/nookrel-logo-wordmark-light.svg`](assets/nookrel-logo-wordmark-light.svg) | Light headers, press kits |
| **OpenGraph Card (EN)** | <img src="assets/nookrel-og-image.png" alt="Nookrel English OpenGraph social preview card" width="220" /> | [`assets/nookrel-og-image.png`](assets/nookrel-og-image.png) | English GitHub social preview (`1280×640`) |
| **OpenGraph Card (ZH)** | <img src="assets/nookrel-og-image-zh.png" alt="Nookrel Simplified Chinese OpenGraph social preview card" width="220" /> | [`assets/nookrel-og-image-zh.png`](assets/nookrel-og-image-zh.png) | Chinese GitHub social preview (`1280×640`) |

---

<a id="en-faq"></a>

## Frequently Asked Questions

<details>
<summary><strong>Can Nookrel run completely offline without an LLM, SMTP server, or internet access?</strong></summary>

Yes. Every core workspace capability — projects, tasks, ProseMirror docs, pure-Rust CJK/Latin PDF export, immutable file storage, structured tables, 61-function Rust/WASM spreadsheets, full-text search, and local encrypted backups — runs **100% offline** with zero external fonts, CDNs, or cloud calls. AI endpoints, SMTP, and external Webhooks are strictly opt-in.
</details>

<details>
<summary><strong>How much RAM and CPU does Nookrel actually require in production?</strong></summary>

Nookrel idles at **`< 35 MiB` RSS** on a **1 vCPU / 1 GiB no-swap** host (and has passed low-spec testing down to **512 MiB native** and **256 MiB container**). Heavy operations (such as 50 MB streaming CSV imports or 100k-cell workbook recalculations) are automatically gated by concurrency and memory-pressure guardrails so logins and everyday reads stay responsive.
</details>

<details>
<summary><strong>Why SQLite (WAL + FTS5) instead of PostgreSQL? Will it bottleneck my team?</strong></summary>

For single-team deployments (up to 100 members, 100 projects, and 30 concurrent identities), bundled SQLite in WAL mode eliminates network hops, connection poolers, and external DB ops while delivering sub-millisecond reads, atomic single-file backups, and verified **P95 `< 2s`** indexed filter/sort on **100,000-row × 50-field** tables.
</details>

<details>
<summary><strong>How does Nookrel prevent AI or external MCP Agents from leaking sensitive data or making unapproved edits?</strong></summary>

Three defense-in-depth layers protect your data:
1. **Sensitive Columns (`is_sensitive=1`)** are strictly stripped across search, formulas, exports, AI prompts, and Webhooks.
2. **Write Approvals**: External Agent writes require either a single-use human-signed `approval_uid` or an explicit, minimal-scope low-risk pre-authorization; Agent task completion is hard-blocked (`409`) from bypassing human delivery review.
3. **Instant Kill Switch**: 1-click **Emergency Revoke** atomically cancels all REST keys, MCP tokens, OAuth grants, and active dispatches for an Agent.
</details>

<details>
<summary><strong>What is the difference between Structured Tables and Online Workbooks?</strong></summary>

**Structured Tables** behave like an Airtable/relational database: strict typed columns, cross-table relations, rollups, 5 views (Grid/Kanban/Calendar/Gallery/Form), sensitive-column rules, and 100k-row scalability. **Online Workbooks** behave like Excel: freeform multi-sheet grids with cell-level formatting, charts, pivot tables, 61 dynamic-array/financial/lookup formulas running identically in Rust & WASM, and faithful `.xlsx` round-trip.
</details>

<details>
<summary><strong>How are backups and disaster recovery handled?</strong></summary>

Nookrel streams encrypted offline backups using an isolated `backup.key` stored separately from `master.key` and your data volume. Restoring a backup runs through a **quarantined restore** flow that automatically bumps `auth_generation` (invalidating all legacy sessions and tokens) and pauses outbound Webhooks/automations until the root administrator confirms readiness.
</details>

---

<a id="en-docs"></a>

## Documentation Index & Community

| Category | Resource | Description |
| --- | --- | --- |
| **Delivery & Ops Index** | [app/docs/delivery/README.md](app/docs/delivery/README.md) | Complete index of production delivery, deployment & runbook manuals |
| **01 · Artifacts & Releases** | [01-artifacts-and-manifests.md](app/docs/delivery/01-artifacts-and-manifests.md) | Linux `amd64`/`arm64` binaries, `< 50 MiB` multi-arch image & `SHA256SUMS.txt` |
| **02 · Deployment & Operations** | [02-deployment-and-operations.md](app/docs/delivery/02-deployment-and-operations.md) | `systemd`, Docker Compose, TLS reverse proxy, key isolation, upgrades & restore |
| **03 · Permissions & Tables** | [03-app-permissions-fields-compat.md](app/docs/delivery/03-app-permissions-fields-compat.md) | RBAC matrix, 20+ field types, formulas, 61-fn workbook compatibility & CSV/XLSX import |
| **04 · Bilingual i18n** | [04-bilingual-i18n-and-glossary.md](app/docs/delivery/04-bilingual-i18n-and-glossary.md) | 3,201 `en`/`zh-CN` keys, 194-term glossary & `check-i18n.mjs` verification |
| **05 · API, MCP & Webhooks** | [05-api-mcp-agents-webhooks.md](app/docs/delivery/05-api-mcp-agents-webhooks.md) | 74 REST API v1 endpoints, 81 MCP tools, OAuth 2.1 + PKCE, Agent dispatch & Webhooks |
| **06 · Monitoring & Runbook** | [06-monitoring-and-fault-runbook.md](app/docs/delivery/06-monitoring-and-fault-runbook.md) | 12 runtime metrics, 7 storage categories, Safe-RO protection & 8 fault runbooks |
| **07 · Licensing & Source** | [07-cost-licensing-and-source.md](app/docs/delivery/07-cost-licensing-and-source.md) | Apache-2.0 license terms, cost breakdown & third-party attribution |
| **Architecture & Brand** | [docs/Nookrel-PRD.md](docs/Nookrel-PRD.md) · [docs/Nookrel-Implementation-Plan.md](docs/Nookrel-Implementation-Plan.md) · [docs/BRAND_KIT.md](docs/BRAND_KIT.md) | Product requirements, technical implementation plan & brand guidelines |
| **Project Governance** | [CHANGELOG.md](CHANGELOG.md) · [CONTRIBUTING.md](CONTRIBUTING.md) · [SECURITY.md](SECURITY.md) · [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md) · [SUPPORT.md](SUPPORT.md) · [CITATION.cff](CITATION.cff) | Release history, contribution workflow, vulnerability reporting, community & citation |
| **Licensing & Notices** | [LICENSE](LICENSE) · [NOTICE](NOTICE) · [app/THIRD-PARTY-NOTICES.md](app/THIRD-PARTY-NOTICES.md) | **Apache License 2.0 (`Apache-2.0`)**, notice file & third-party attributions |

---

<br />

<a id="中文"></a>

<p align="center">
  <strong><a href="#english">English</a></strong> &nbsp;·&nbsp; <strong><a href="#中文">简体中文</a></strong>
</p>

<p align="center">
  <a href="#zh-demo">在线演示</a> ·
  <a href="#zh-visual-tour">视觉导览</a> ·
  <a href="#zh-features">核心特性</a> ·
  <a href="#zh-comparison">为什么选择 Nookrel</a> ·
  <a href="#zh-use-cases">适用场景与边界</a> ·
  <a href="#zh-architecture">单进程架构与实测基准</a> ·
  <a href="#zh-security">零密钥安全与运维</a> ·
  <a href="#zh-quickstart">快速部署</a> ·
  <a href="#zh-api-mcp">开放 API 与 MCP</a> ·
  <a href="#zh-brand">品牌素材</a> ·
  <a href="#zh-faq">常见问题</a> ·
  <a href="#zh-docs">文档总览</a>
</p>

# Nookrel（简体中文）

> **A place for every project. Your projects. Your workspace. Your data.**

## 什么是 Nookrel？

**Nookrel**（最新版本 `v0.4.10`，开源协议：**Apache-2.0**）是一个基于 **Rust + Svelte 5 + 内置 SQLite（WAL + FTS5）** 从零构建的开源**自托管单进程项目协作工作区**。作为云端 SaaS 工具（**Notion / Linear / Airtable / 在线表格**）与重型多容器开源栈（**Plane / AppFlowy / OpenProject**）的轻量级全栈替代方案，Nookrel 将完整的项目协作、文档、文件、双模式表格、内置 AI 与远程 MCP 服务器编译进**单个常驻进程**，仅监听**一个端口**。

- **运行时零外部依赖**：无需单独部署 PostgreSQL、MySQL、Redis、Elasticsearch、消息队列、MinIO、Node.js、Python 或无头 Chromium。
- **极低资源占用**：在单核 1 GiB 无 Swap 宿主机上闲置内存 **`< 35 MiB` RSS**（低配挑战实测下探至 512 MiB 原生主机与 256 MiB 容器），冷启动 **`< 2s`**，多架构压缩 Docker 镜像 **`< 50 MiB`**（`linux/amd64` & `linux/arm64`）。
- **全能工作区深度**：私有隔离项目、三视图任务、ProseMirror 块级文档与纯 Rust 离线中英文 PDF 导出、1 GiB 分片断点续传不可变文件中心、五视图结构化数据表（精确十进制公式 + 敏感列零泄露）、61 函数同源 Rust/WASM 在线工作簿、自有 LLM AI 变更计划，以及生产级 **81 工具远程 MCP 服务器** + **74 接口 REST API v1**。
- **原生中英双语体验**：**3,201 条** i18n 键值严格 1:1 对齐（`en` / `zh-CN`），配套 **194 条统一术语表**，通过 **WCAG AA** 与 **`axe-core`** 无障碍验证。

---

<a id="zh-demo"></a>

## 在线演示（Live Demo）

无需部署即可直接在浏览器中体验 Nookrel 的 **iOS 26 Liquid Glass** 双主题界面、双模式表格、Rust/WASM 工作簿、文档导出与 Agent 治理全套能力：

| 项目 | 信息 |
| --- | --- |
| **演示地址** | [https://very-tobi-my-project-2026-948d8182.koyeb.app](https://very-tobi-my-project-2026-948d8182.koyeb.app) |
| **用户名** | `nookrel` |
| **密码** | `nookrel@admin` |

> [!WARNING]
> **公共演示提示**：该环境为公开共享体验实例，演示数据可能会被定期重置。**请勿上传任何机密、个人隐私或生产业务数据。**

---

<a id="zh-visual-tour"></a>

## 视觉导览 — iOS 26 Liquid Glass 双主题工作台

Nookrel 打造了独具质感的 **iOS 26 Liquid Glass** 视觉体系，原生内置 **Deep Obsidian Dark（深邃黑曜石暗色）** 与 **Pearl Frost Light（珠光凝霜亮色）** 双主题，采用 **60fps Web Worker 折射渲染**，且**零外部字体、零第三方 CDN 请求**——所有静态前端资源均预压缩并内嵌在单二进制中，内网与离线环境同样丝滑秒开。

<p align="center">
  <img src="assets/showcase/workspace-dual-theme.png" alt="Nookrel iOS 26 Liquid Glass 双主题工作区展示：深邃黑曜石暗色模式与珠光凝霜亮色模式" width="100%" />
</p>

- **4 个固定全局主导航**：`项目` · `进展` · `动态` · `我自己`（`Projects` · `Progress` · `Activity` · `Me`），结构清晰稳定、零认知负担。
- **个人级主题与语言瞬时切换**：每位成员可独立切换中/英文与暗/亮主题，切换流畅无闪烁。
- **默认无障碍合规**：全站色彩对比度与交互语义经过 **WCAG AA** 与 **`axe-core`** 自动化校验。

---

<a id="zh-features"></a>

## 核心特性图解

### 1. 项目协作、任务推进、富文本文档与不可变文件中心

<p align="center">
  <img src="assets/showcase/docs-tasks-files.png" alt="Nookrel 项目协作、清单看板日历三视图任务、ProseMirror 富文本文档纯 Rust PDF 导出与不可变文件中心" width="100%" />
</p>

- **项目与团队治理**：
  - 单根团队下多私有隔离项目，未授权访问一律返回 `404`，零元数据泄露。
  - 支持自定义项目主页模块、项目模板、仅结构复制、项目归档与 30 天回收站。
  - **原子化成员删除与交接（`v0.4.10`）**：删除成员时原子化完成任务与 Agent 归属交接，避免责任悬空或审计断链。
- **任务与真实进展**：
  - **清单 / 看板 / 日历**三视图无缝切换，支持子任务、无环前置依赖、时区感知的重复任务。
  - 顶层聚合有权项目的真实推进指标，配套任务评论讨论串与 **SSE 实时通知**。
- **ProseMirror 块级文档与纯 Rust PDF 引擎**：
  - 支持斜杠命令、Markdown 快捷语法、表格、待办清单、链接/图片选择器、**本地离线草稿防丢**、**单写编辑租约**与历史版本对比/恢复。
  - 支持 **Markdown / DOCX 高保真往返**，内置纯 Rust PDF 引擎（`ttf-parser` + `subsetter` + `GNU Unifont` OFL-1.1），**完全离线嵌入中英文（CJK + Latin）子集字形**，无需 Chromium 或 LaTeX。
- **内容寻址不可变文件中心**：
  - 支持最高 **1 GiB 分片断点续传**、内容寻址不可变原件存储、多版本历史，**零公开静态直链**（每次下载均实时校验项目权限）。

---

### 2. 双模式表格：结构化数据表 + 完整在线工作簿

<p align="center">
  <img src="assets/showcase/dual-mode-tables.png" alt="Nookrel 双模式表格：五视图结构化数据表、敏感列权限隔离与 61 函数 Rust/WASM 在线工作簿" width="100%" />
</p>

Nookrel 无需你在「类 Airtable 结构化数据库」与「类 Excel 自由工作簿」之间二选一，两种形态原生共存、各展所长：

- **结构化数据表（Structured Tables）**：
  - 稳定记录与字段标识、**类 Excel 单击行内编辑**与快速新增行、**双向虚拟滚动网格**，实测支撑 **10 万行 × 50 字段**（索引筛选/排序 P95 `< 2s`）。
  - **5 种视图**：网格 / 看板 / 日历 / 画廊 / 表单。
  - **20+ 种强类型字段**：严格保留前导零的文本/编号、URL/邮箱/电话、基于 **`rust_decimal` 的精确十进制数值与货币（严禁跨币种混算）**、复选框、单选/多选、日期/日期时间/时长、成员/Agent/任务/文档/附件引用、自动编号、只读审计字段及 AI 自动填充列。
  - **跨表关联与确定性公式**：同项目 `1-1` / `1-N` / `N-M` 关联、`lookup`、`rollup` 与 **8 大类确定性字段公式**（编译期 AST 校验 + 循环依赖环路检测）。
  - **敏感列全渠道零泄露（`is_sensitive=1`）**：跨界面、全文检索、公式、汇总、导出、AI 上下文与 Webhook 统一脱敏/拦截。
  - **零写入导入演练与回收站**：CSV/XLSX 支持零写入变更计划预览（`plan`）、失败行重试、完整回滚，实测 **50 MB（`68,445` 行）O(1) 内存流式 CSV 导入**。
- **完整在线工作簿（Full Online Workbooks）**：
  - 由同一套 **`nookrel-domain` Rust/WASM 61 函数计算内核**驱动（前后端零分叉），原生支持 `XLOOKUP`、`FILTER`、`SORT`、`UNIQUE`、`SEQUENCE`、`LET`、`PMT`、`NPV`、`IRR`、`SUMIFS`、`NETWORKDAYS`、`EOMONTH`、`DATEDIF` 等动态数组、财务、统计、查找与日期函数。
  - 支持多工作表、图表、透视表及 **高保真 XLSX 往返**——永久保留不可变原始 `.xlsx`，输出结构化兼容性报告（`XlsxCompatReport`），强制拦截 VBA 宏与 ZIP 炸弹。
  - 实测性能：**10 万单元格 / 1 万公式跨 5 Sheet** 全量重算服务端 Rust 仅需 `~1.1s`，浏览器 WASM 仅需 `~1.3s`。

---

### 3. 内置 AI 与受控外部 Agent（81 个远程 MCP 工具 + 74 条 REST API）

<p align="center">
  <img src="assets/showcase/ai-mcp-agents.png" alt="Nookrel 内置自有 LLM 变更审批与受控外部 Agent 体系：81 个远程 MCP 工具、74 条 REST API v1 与签名 Webhook" width="100%" />
</p>

- **内置自有 LLM AI 助手（按需启用，不配也能 100% 离线）**：
  - 支持接入自有 OpenAI 兼容或原生模型接口，密钥由本实例主密钥信封加密存储，支持编辑/轮换/删除及严格 **SSRF 白名单**防护。
  - 所有 AI 写操作均先生成**变更计划差异预览（Diff Preview）**，支持**逐项人类审批**与**可恢复操作批次**。
- **外部 Agent 身份治理与人机协同交付闭环**：
  - 独立 **Agent 身份**，按项目与资源类型精细授权，**永不可获得 `root_admin` 权限**。
  - 完整的 **任务派发 → 原子认领 → 租约续期 → 交付提交 → 人类审核**闭环（直接绕过审阅调用完成接口将被 `409 AGENT_TASK_REQUIRES_DELIVERY_FLOW` 硬拦截）。
  - **81 个远程 MCP 工具**（`nookrel.*`）：原生纯 Rust Streamable HTTP（`/mcp`），支持 **OAuth 2.1 + PKCE `S256`（RFC 9728）** 与专用 `nka_mcp_*` Bearer Token。
  - **74 条 REST API v1 接口**（`/api/v1/ext/**`，OpenAPI 3.1.0 契约位于 `/api/v1/openapi.json`）：原生支持 `Idempotency-Key` 幂等、乐观锁（`expected_version`）与游标分页。
  - **HMAC-SHA256 签名 Webhook**：带防重放时间戳、逐跳重定向 SSRF 拦截、指数退避重试与死信队列手动重发；支持 **一键紧急吊销（Emergency Revoke）**，单事务秒级作废该 Agent 全部凭据并中止进行中派单。

---

<a id="zh-comparison"></a>

## 为什么选择 Nookrel？核心优势与横向对比

传统的自托管协作工具往往让你陷入两难：要么功能残缺（缺少真正好用的表格、工作簿或 MCP 治理），要么动辄 6–10 个容器、空载就吃掉 4–8 GiB 内存。Nookrel 用单进程 Rust 架构同时拿下了**极致轻量**与**深度完整**。

| 评估维度 | **Nookrel（`v0.4.10`）** | **云端 SaaS** *（Notion / Linear / Airtable）* | **重型自托管栈** *（Plane / AppFlowy / OpenProject）* |
| --- | --- | --- | --- |
| **部署架构** | **单进程、单端口、单 SQLite**（`< 50 MiB` 镜像，支持原生二进制与 Docker） | 厂商托管多租户云服务 | 4–10+ 容器（PostgreSQL、Redis、MinIO、队列、Worker、检索） |
| **闲置内存占用** | **`< 35 MiB` RSS**（512 MiB–1 GiB 无 Swap 机器流畅运行） | 不适用（SaaS） | 闲置通常占用 `2 GiB – 8+ GiB` 内存 |
| **冷启动时间** | **`< 2s`** | 不适用 | 多服务依赖拉起通常需 `30s – 180s+` |
| **数据主权与离线能力** | **100% 本地自托管**，零外部字体/CDN，零遥测，支持纯内网离线 | 数据存储在第三方厂商云端 | 虽可自托管，常依赖外网字体、OAuth 或对象存储 |
| **文档 + 数据表 + 真工作簿** | **原生三位一体**：ProseMirror 文档 + 纯 Rust PDF + 五视图数据表 + **61 函数 Rust/WASM 工作簿** | 需分别付费订阅 2–3 款不同产品 | 多偏重单一赛道（任务 *或* 文档），缺少完整 WASM 工作簿引擎 |
| **原生 MCP 与 Agent 治理** | **81 个远程 MCP 工具**（`/mcp`，OAuth 2.1 + PKCE）、74 条 REST API、`409` 人工审阅闸门、一键紧急吊销 | 接口分散或权限粒度受限 | 仅提供基础 REST/Webhook，缺少原生 MCP 与派单审阅闭环 |
| **敏感列零泄露保护** | **底层强制（`is_sensitive=1`）**覆盖 UI、FTS5 检索、公式、导出、AI 与 Webhook | 往往限高阶套餐或局部支持 | 极少跨检索、公式与 AI 通道统一拦截 |
| **零密钥安全与容器加固** | **只读根文件系统**、`--cap-drop=ALL`、双根密钥只读隔离（`:ro`）、零镜像密钥 | 共享厂商云基础设施 | 常见 `.env` 明文数据库口令与多组件密钥暴露面 |
| **备份与灾备恢复** | **流式加密离线备份** + 隔离演练恢复 + 自动递增 `auth_generation` 吊销历史凭据 | 厂商托管导出（结构保真度有限） | 需人工编排 `pg_dump` + 对象存储快照 + 缓存清理 |
| **授权与长期成本** | **完全开源（`Apache-2.0`）**，商用友好，零按席位订阅费 | 每人每月 `$10–$25+` × 多款工具 | Open-core 常见将 SSO、审计、AI 或高级视图锁定在付费版 |

---

<a id="zh-use-cases"></a>

## 适用范围、最佳场景与明确非目标

<p align="center">
  <img src="assets/showcase/use-cases-comparison.png" alt="Nookrel 适用范围、典型团队使用场景与竞品边界对比图" width="100%" />
</p>

### 6 大最佳适用场景

1. **精干研发与产品团队（5–100 人）**：把需求任务、技术文档、缺陷/CRM 数据表和发版排期工作簿整合到一台低成本 VPS 上，免去复杂集群运维负担。
2. **AI 原生与多 Agent 协同团队**：通过 **81 个远程 MCP 工具**接入 Claude Desktop、Cursor 或自研 Agent，在**变更预览审批、交付审核闸门与一键紧急吊销**保护下安全读写项目资产。
3. **高隐私、合规与离线内网组织**：律所、科研院所、财务运营及政企内网，需要**零外链字体/CDN**、离线纯 Rust 中英文 PDF 导出、双密钥信封加密备份以及 `is_sensitive=1` 敏感列零泄露。
4. **中英双语跨国协作团队（`en` / `zh-CN`）**：3,201 条 1:1 对齐的界面词典与 194 条统一术语表，让中英文成员在同一项目空间无障碍协作。
5. **重度表格与预算核算团队**：告别散落微信/邮件的本地 Excel 文件，用 **`rust_decimal` 精确币种运算**、**61 函数同源工作簿**与不可变 `.xlsx` 原件归档实现可追溯协同。
6. **Homelab、独立工作室与个人开发者**：在树莓派（`linux/arm64`）、迷你主机或 512 MiB–1 GiB 云主机上零压力运行全套 Notion + Linear + Airtable + Excel 替代方案。

### 明确非目标（坦诚的能力边界）

为了保持单进程架构的极致稳定、低内存与高可预测性，Nookrel **明确不以以下方向为目标**：

- **超大规模多租户公有 SaaS 平台**：Nookrel 面向**单实例单根团队**（实测规模 100 成员 / 100 私有项目），而非承载成千上万互不关联组织的公有云平台。
- **高内存实时多人 CRDT 画布（如 Google Docs / Figma 同屏光标）**：文档采用确定性的**单写编辑租约 + 本地离线草稿 + 版本对比恢复**机制，确保低配主机下的高一致性与零冲突覆盖。
- **可执行宏的 Excel 服务器或 PB 级数仓**：出于安全考虑，VBA 宏（`.xlsm`）与工作簿外部数据连接会被强制阻断；结构化数据表聚焦业务级规模（实测 10 万行 × 50 字段），不替代 ClickHouse / Snowflake 等分析型数仓。
- **内置 Git 代码托管、CI 运行器或音视频会议**：推荐通过签名 Webhook、REST API v1 或远程 MCP 与 GitHub / GitLab / Gitea 协同联动。

---

<a id="zh-architecture"></a>

## 单进程架构、技术栈与实测基准

<p align="center">
  <img src="assets/showcase/architecture-security.png" alt="Nookrel 单进程 Rust、Svelte 5、SQLite WAL/FTS5 与 Rust/WASM 同源计算架构及零密钥安全体系" width="100%" />
</p>

### 核心技术栈

| 架构层次 | 核心技术与实现细节 |
| --- | --- |
| **后端单进程内核** | **Rust**（`Axum 0.8`、`Tokio`、`Tower`），Web、SSE、REST API v1 与远程 MCP 统一运行在单端口 |
| **存储与全文检索** | 内置 **SQLite（`rusqlite`）**，启用 **WAL 模式** + **FTS5** 全文索引 + 强类型列索引（`tbl_typed_indexes`） |
| **密码学与压缩** | **Argon2id** 密码哈希、**rustls** TLS、**BLAKE3** 内容校验、**Zstandard** 流式压缩、双密钥信封加密 |
| **精确计算与 PDF 引擎** | **`rust_decimal`** 精确十进制/币种计算；纯 Rust **`ttf-parser` + `subsetter` + `GNU Unifont`（OFL-1.1）**离线中英文字集嵌入 PDF 导出 |
| **嵌入式前端** | 预压缩内嵌 **Svelte 5**（Runes）、严格 TypeScript、**Vite 8**、**ProseMirror**、**iOS 26 Liquid Glass** 双主题、60fps Web Worker 折射渲染、**零外部字体/CDN** |
| **同源工作簿内核** | **`nookrel-domain`** Rust Crate 同时编译至服务端原生代码与浏览器 **WASM**，确保 61 个公式前后端 100% 一致 |
| **分发与容器加固** | 多架构 **`ghcr.io/ksahdsambn/nookrel:latest`**（`linux/amd64`、`linux/arm64`，只读根文件系统、`--cap-drop=ALL`、非 root）及 Linux 原生单二进制 + 加固 `systemd` + `SHA256SUMS.txt` |

### 实测性能基准与承载规模

以下全部指标均来自随仓自动化集成、压力与长稳回归测试的真实数据：

| 测试项 / 业务负载 | 实测结果 | 说明 |
| --- | --- | --- |
| **闲置内存（RSS）** | **`< 35 MiB`** | 单核 1 GiB 无 Swap 主机实测；低配挑战已验证至 **512 MiB 原生主机** 与 **256 MiB 容器** |
| **冷启动耗时** | **`< 2s`** | 单二进制拉起至 SQLite WAL 就绪探针（`/health/ready`）通过 |
| **压缩 Docker 镜像体积** | **`< 50 MiB`** | `linux/amd64` & `linux/arm64` 多架构单镜像，零外挂依赖 |
| **结构化数据表规模** | **100,000 行 × 50 字段** | 单 SQLite 主库索引筛选/排序 **P95 `< 2s`** |
| **工作簿复杂公式重算** | **服务端 Rust `~1.1s` / 浏览器 WASM `~1.3s`** | 跨 5 Sheet **100,000 单元格 / 10,000 公式**完整依赖图复算 |
| **大文件分片上传** | **1 GiB 分片断点续传** | 内容寻址不可变对象存储，SHA-256 / BLAKE3 完整性校验 |
| **流式 CSV 导入** | **50 MB（`68,445` 行）** | **O(1) 恒定内存**流式解析，分批提交并同步强类型索引 |
| **多成员并发隔离** | **100 成员 · 100 项目 · 30 并发身份** | 全通道 RBAC 权限严格隔离，越权 `404` 零泄露 |
| **长稳耐力测试** | **72 小时连续 Soak 测试** | 无内存泄漏、WAL 检查点稳定、SSE 与 API 持续健康响应 |

---

<a id="zh-security"></a>

## 零密钥安全架构与内置运维保障

> [!IMPORTANT]
> **零镜像密钥原则**：本代码仓库与任何官方或自建 Docker 镜像均不包含任何默认密码、硬编码密钥或第三方凭据。

1. **物理隔离双根密钥（`master.key` & `backup.key`）**：
   - `production` / `staging` 环境强制同时配置，在宿主机本地随机生成（权限 `0400`/`0600`），路径独立于数据卷与备份卷，以只读方式（`:ro` 或 `/etc/nookrel/`）注入。
   - AI 模型 Key、SMTP TLS/认证凭据、Webhook 签名密钥等均在上线后通过 Web 系统设置录入，并由 `master.key` 信封加密存入 SQLite。
2. **一次性永久封锁初始化口令（`NOOKREL_OWNER_INIT_TOKEN`）**：
   - 首位根管理员创建完成后，初始化入口在 SQLite 中原子永久封锁；若空库启动未预设该变量，控制台将自动打印一次性初始化口令。
3. **三通道凭据严格隔离**：
   - Web 会话 Cookie、REST API Key（`nka_rest_*`）与 MCP / OAuth 2.1 令牌（`nka_mcp_*`）严禁混用；API/MCP 凭据仅在签发瞬间展示一次明文，落库仅存 SHA-256 哈希。
4. **最小权限容器与 `systemd` 运行时**：
   - 容器默认非 root（`NOOKREL_UID:NOOKREL_GID`）、`read_only: true`、`cap_drop: [ALL]`、`no-new-privileges:true`、`/tmp` 挂载 `tmpfs`（`noexec,nosuid`），且默认仅监听 `127.0.0.1:8080`。
5. **内置监控、存储自保护与灾备恢复**：
   - 内置 **12 项运行指标** 与 **7 类存储分类计量**，支持 **`75%` 告警 → `90%` 降级保护 → 安全只读（Safe-RO）**分级防爆盘机制。
   - 支持 **`backup.key` 流式加密离线备份** 与 **隔离灾备恢复**，恢复时自动递增 `auth_generation` 一键作废所有历史会话与令牌，并自动暂停出站 Webhook 与自动化规则等待管理员确认。

---

<a id="zh-quickstart"></a>

## 快速开始与部署

### 方式一：Docker Compose 部署（推荐，直接拉取 GHCR 官方镜像）

```bash
# 1. 克隆仓库
git clone https://github.com/ksahdsambn/Nookrel.git
cd Nookrel

# 2. 生成本地独有 master.key、backup.key (0600) 与 .env（自动对齐宿主机/容器 UID:GID）
chmod +x scripts/init-instance.sh
./scripts/init-instance.sh

# 3. 拉取多架构镜像（< 50 MiB）并启动服务（默认仅监听 127.0.0.1:8080）
docker compose pull
docker compose up -d
```

> [!TIP]
> 如需从源码在本地自包含构建镜像（多阶段 BuildKit 编译 WASM、前端与 Rust 后端）：
> ```bash
> docker build -f app/packaging/Dockerfile.source -t nookrel:latest .
> ```

### 方式二：Linux VPS 原生单二进制（`systemd`）

从 [GitHub Releases](https://github.com/ksahdsambn/Nookrel/releases) 下载对应架构的 `nookrel-linux-amd64` 或 `nookrel-linux-arm64` 以及 `SHA256SUMS.txt`：

```bash
sha256sum -c SHA256SUMS.txt --ignore-missing
sudo bash app/packaging/systemd/install.sh ./nookrel-linux-amd64 app/packaging/systemd/nookrel.service
sudo cat /etc/nookrel/nookrel.env
sudo systemctl start nookrel
sudo systemctl status nookrel
```

### 方式三：从源码本地编译开发

环境要求：Rust 稳定版工具链（含 `wasm32-unknown-unknown` 目标，无需 `cmake`/`make`）、Node.js `24.23.0`+。

```bash
node scripts/build-wasm.mjs
cd app/web && npm ci && npm run build && cd ../..
node scripts/precompress-web.mjs
cd app && cargo build --release --locked --bin nookrel
```

### 上线后检查清单

1. **配置 HTTPS 反向代理**：在 `127.0.0.1:8080` 前配置 Nginx / Caddy / Traefik 终止 HTTPS，并在 `.env`（或 `/etc/nookrel/nookrel.env`）中填写实际 `NOOKREL_EXTERNAL_URL`。
2. **创建首位根管理员并备份密钥**：使用 `.env` 中的 `NOOKREL_OWNER_INIT_TOKEN` 完成初始化，随后将页面签发的**管理员恢复凭据**、`master.key` 与 `backup.key` 离线异地保管。
3. **关闭首次初始化开关**：初始化完成后将 `.env` 中的 `NOOKREL_ALLOW_FIRST_INIT=false` 并清空 `NOOKREL_OWNER_INIT_TOKEN`。
4. **按需配置扩展集成**：后续可随时在 Web 后台「系统设置」中配置 SMTP 邮局、自有 LLM 模型或外部 Agent / Webhook。

---

<a id="zh-api-mcp"></a>

## 开放 API、远程 MCP（81 工具）与集成示例

Nookrel 在同一端口同时提供 Web 应用、**74 条外部 REST API v1 接口**（`/api/v1/ext/**`，OpenAPI 3.1.0 契约位于 `/api/v1/openapi.json`）以及 **原生纯 Rust Streamable HTTP MCP 服务器**（`/mcp`）。

### 7 大业务分组 + 只读诊断探针（共 81 个 `nookrel.*` MCP 工具）

`tools/list` 按调用方 Agent 实际被授予的项目与作用域动态裁剪可见工具：

| 功能分组 | 数量 | 已注册工具命名空间（`nookrel.*`） |
| --- | --- | --- |
| **1. 项目与检索** | 8 | `projects.{list,get,request_create,progress,activity}`, `projects.members.{list_changes,request_change}`, `search.query` |
| **2. 任务、评论与 Agent 派发** | 15 | `tasks.{list,get,create,update,complete}`, `tasks.comments.{list,create}`, `agent.tasks.{poll,claim,renew,progress,block,pause_approval,deliver,deliveries.list}` |
| **3. 文档** | 7 | `docs.{list,get,read_blocks,create,diff_preview,local_edit,versions}` |
| **4. 结构化数据表** | 15 | `tables.{list,create,export,schema.get,fields.create,fields.update,formulas.set,formulas.validate,relations.create,views.list,views.create,records.query,records.batch,records.aggregate,autofill.run}` |
| **5. 工作簿** | 14 | `workbooks.{list,create,export,recalc,verify,sheets.list,sheets.create,ranges.read,ranges.write,ranges.append,ranges.format,ranges.formula,versions.list,versions.save}` |
| **6. 文件** | 7 | `files.{list,versions,parse_status,download,upload.create,upload.chunk,upload.complete}` |
| **7. 执行计划、审批与恢复** | 9 | `plans.{create,submit}`, `approvals.get`, `runs.{get,cancel,retry,request_restore}`, `resources.versions`, `result_refs.get` |
| **只读诊断探针** | 6 | `diag.{projects_scope,progress_probe,tasks_probe,tables_probe,workbooks_probe,files_probe}` |

### 快速调用示例（REST API v1 & 远程 MCP）

**1. 获取 OpenAPI 3.1.0 契约并查询项目列表（`nka_rest_*`）**：

```bash
# 拉取 OpenAPI 3.1.0 机器可读契约
curl -sS "https://your-nookrel.example.com/api/v1/openapi.json" | head -c 400

# 使用 REST API Key 分页查询有权访问的项目
curl -sS "https://your-nookrel.example.com/api/v1/ext/projects?limit=20" \
  -H "Authorization: Bearer nka_rest_YOUR_API_KEY" \
  -H "Accept-Language: zh-CN"
```

**2. 将任意 MCP 客户端接入 Streamable HTTP（`/mcp`）**：

```json
{
  "mcpServers": {
    "nookrel": {
      "url": "https://your-nookrel.example.com/mcp",
      "headers": {
        "Authorization": "Bearer nka_mcp_YOUR_MCP_TOKEN"
      }
    }
  }
}
```

也可直接通过 JSON-RPC 调用 `tools/list`（同时完整支持基于 RFC 9728 `/.well-known/oauth-protected-resource` 的 **OAuth 2.1 + PKCE `S256`** 授权流）：

```bash
curl -sS -X POST "https://your-nookrel.example.com/mcp" \
  -H "Authorization: Bearer nka_mcp_YOUR_MCP_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}'
```

> 完整的 REST、MCP、OAuth 2.1、Agent 派单交付闭环与 HMAC-SHA256 Webhook 验签规范请参阅 [05-api-mcp-agents-webhooks.md](app/docs/delivery/05-api-mcp-agents-webhooks.md)。

---

<a id="zh-brand"></a>

## 品牌素材与 Logo 预览

官方矢量 Logo、字标、自适应明暗横幅与中英文社交分享卡片均随仓存放于 `assets/` 目录。色彩规范、留白与使用约束请查阅 [docs/BRAND_KIT.md](docs/BRAND_KIT.md)。

| 素材名称 | 预览 | 文件路径 | 适用场景 |
| --- | :---: | --- | --- |
| **应用图标（暗色背景）** | <img src="assets/nookrel-logo.svg" alt="Nookrel 暗色主题矢量图标" width="56" /> | [`assets/nookrel-logo.svg`](assets/nookrel-logo.svg) | 暗色界面、头像、Favicon |
| **应用图标（亮色背景）** | <img src="assets/nookrel-logo-light.svg" alt="Nookrel 亮色主题矢量图标" width="56" /> | [`assets/nookrel-logo-light.svg`](assets/nookrel-logo-light.svg) | 亮色界面、印刷与文档 |
| **品牌字标（暗色背景）** | <img src="assets/nookrel-logo-wordmark.svg" alt="Nookrel 暗色主题品牌字标" width="180" /> | [`assets/nookrel-logo-wordmark.svg`](assets/nookrel-logo-wordmark.svg) | 暗色页眉、演示文稿、横幅 |
| **品牌字标（亮色背景）** | <img src="assets/nookrel-logo-wordmark-light.svg" alt="Nookrel 亮色主题品牌字标" width="180" /> | [`assets/nookrel-logo-wordmark-light.svg`](assets/nookrel-logo-wordmark-light.svg) | 亮色页眉、媒体素材包 |
| **社交分享卡（英文）** | <img src="assets/nookrel-og-image.png" alt="Nookrel 英文 OpenGraph 社交预览图" width="220" /> | [`assets/nookrel-og-image.png`](assets/nookrel-og-image.png) | 英文 GitHub 社交预览（`1280×640`） |
| **社交分享卡（中文）** | <img src="assets/nookrel-og-image-zh.png" alt="Nookrel 中文 OpenGraph 社交预览图" width="220" /> | [`assets/nookrel-og-image-zh.png`](assets/nookrel-og-image-zh.png) | 中文 GitHub 社交预览（`1280×640`） |

---

<a id="zh-faq"></a>

## 常见问题（FAQ）

<details>
<summary><strong>不配置 AI 大模型、SMTP 邮局，甚至在完全断网的内网里能正常使用吗？</strong></summary>

完全可以。所有核心协作能力——项目、任务、ProseMirror 文档、纯 Rust 中英文 PDF 导出、不可变文件中心、结构化数据表、61 函数 Rust/WASM 在线工作簿、全文检索和本地加密备份——均 **100% 离线可用**，且前端零外链字体、零第三方 CDN。AI、SMTP 与 Webhook 均为纯可选扩展。
</details>

<details>
<summary><strong>生产环境实际需要多大内存与 CPU？1 核 1G 服务器够用吗？</strong></summary>

非常宽裕。Nookrel 在 **1 vCPU / 1 GiB 无 Swap** 主机上闲置内存 **`< 35 MiB` RSS**，并已通过 **512 MiB 原生主机**与 **256 MiB 容器**低配压测。对于 50 MB CSV 导入或 10 万单元格重算等重任务，系统内置并发闸门与内存水位保护，确保日常登录与浏览始终丝滑。
</details>

<details>
<summary><strong>为什么使用内置 SQLite（WAL + FTS5）而不是 PostgreSQL？性能会成为瓶颈吗？</strong></summary>

面向单团队协作（实测 100 成员、100 私有项目、30 并发身份），内置 SQLite WAL 省去了跨网络查询、连接池与独立数据库运维成本，同时实现亚毫秒级读取、单文件原子快照备份，以及 **10 万行 × 50 字段**结构化数据表索引筛选/排序 **P95 `< 2s`** 的出色表现。
</details>

<details>
<summary><strong>接入 AI 或外部 MCP Agent 时，如何防止敏感数据泄露或越权误改？</strong></summary>

系统具备三层纵深防护：
1. **敏感列强制隔离（`is_sensitive=1`）**：跨界面、检索、公式、导出、AI 上下文与 Webhook 全链路零泄露。
2. **写入审批与人工验收闸门**：外部写操作须持有单次消费的人类签名 `approval_uid` 或最小权限预授权；Agent 不可跳过人类交付审核直接标记任务完成（`409` 硬拦截）。
3. **一键紧急吊销**：单事务秒级作废指定 Agent 的全部 REST Key、MCP Token、OAuth 委托并中止所有进行中的派单任务。
</details>

<details>
<summary><strong>「结构化数据表」和「在线工作簿」有什么区别，应该怎么选？</strong></summary>

**结构化数据表**类似 Airtable / 业务数据库：强调强类型字段、跨表关联、汇总公式、五种业务视图（网格/看板/日历/画廊/表单）、敏感列权限与 10 万行级查询；**在线工作簿**类似 Excel：强调自由多 Sheet 排版、单元格样式、图表、透视表、61 个前后端同源 Rust/WASM 复杂公式与 `.xlsx` 原件高保真往返。
</details>

<details>
<summary><strong>备份与灾备恢复是如何保障数据安全的？</strong></summary>

Nookrel 使用与 `master.key` 物理隔离的独立 `backup.key` 执行流式加密离线备份。恢复时通过**隔离恢复流程**校验完整性，并自动递增 `auth_generation` 作废所有历史登录会话、API Key 与 OAuth 令牌，同时将出站 Webhook 与自动化规则置为暂停态，待根管理员复核后再开启。
</details>

---

<a id="zh-docs"></a>

## 文档总览与社区资源

| 类别 | 文档入口 | 核心覆盖内容 |
| --- | --- | --- |
| **交付与运维总索引** | [app/docs/delivery/README.md](app/docs/delivery/README.md) | 全部交付规范、部署指南与故障处置手册总入口 |
| **01 · 程序产物与镜像** | [01-artifacts-and-manifests.md](app/docs/delivery/01-artifacts-and-manifests.md) | Linux `amd64`/`arm64` 单文件、`SHA256SUMS.txt` 与 `< 50 MiB` 多架构镜像规范 |
| **02 · 部署与日常运维** | [02-deployment-and-operations.md](app/docs/delivery/02-deployment-and-operations.md) | `systemd`、Docker Compose、HTTPS 反代、双密钥隔离、升级回退与灾备恢复 |
| **03 · 权限、字段与兼容** | [03-app-permissions-fields-compat.md](app/docs/delivery/03-app-permissions-fields-compat.md) | 角色权限矩阵、20+ 字段与公式目录、61 函数工作簿兼容边界与导入错误码 |
| **04 · 双语本地化与术语** | [04-bilingual-i18n-and-glossary.md](app/docs/delivery/04-bilingual-i18n-and-glossary.md) | 3,201 条中英键值清单、194 条统一术语表与 `check-i18n.mjs` 自动化检查 |
| **05 · API、MCP 与 Webhook** | [05-api-mcp-agents-webhooks.md](app/docs/delivery/05-api-mcp-agents-webhooks.md) | 74 条 REST API v1、81 个远程 MCP 工具、OAuth 2.1 + PKCE、Agent 派发与签名 Webhook |
| **06 · 监控与故障处置** | [06-monitoring-and-fault-runbook.md](app/docs/delivery/06-monitoring-and-fault-runbook.md) | 12 项运行指标、7 类存储计量、Safe-RO 防护与 8 类故障处置手册 |
| **07 · 费用、许可与源码** | [07-cost-licensing-and-source.md](app/docs/delivery/07-cost-licensing-and-source.md) | Apache-2.0 许可条款、运行成本构成与第三方依赖归属 |
| **架构设计与品牌指南** | [docs/Nookrel-PRD.md](docs/Nookrel-PRD.md) · [docs/Nookrel-Implementation-Plan.md](docs/Nookrel-Implementation-Plan.md) · [docs/BRAND_KIT.md](docs/BRAND_KIT.md) | 产品需求规范、架构实施方案与品牌视觉规范 |
| **社区与项目治理** | [CHANGELOG.md](CHANGELOG.md) · [CONTRIBUTING.md](CONTRIBUTING.md) · [SECURITY.md](SECURITY.md) · [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md) · [SUPPORT.md](SUPPORT.md) · [CITATION.cff](CITATION.cff) | 版本更新日志、贡献指南、安全漏洞上报、行为准则、支持与学术引用 |
| **开源许可与声明** | [LICENSE](LICENSE) · [NOTICE](NOTICE) · [app/THIRD-PARTY-NOTICES.md](app/THIRD-PARTY-NOTICES.md) | **Apache License 2.0（`Apache-2.0`）**、归属通知及第三方声明 |

---

<p align="center">
  Licensed under the <a href="LICENSE"><strong>Apache License 2.0 (Apache-2.0)</strong></a> · Notice in <a href="NOTICE"><code>NOTICE</code></a> · Third-Party Notices in <a href="app/THIRD-PARTY-NOTICES.md"><code>app/THIRD-PARTY-NOTICES.md</code></a>
</p>

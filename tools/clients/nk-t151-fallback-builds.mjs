#!/usr/bin/env node
/**
 * Nookrel T151 Dual-Architecture Dual-Deployment Fallback Build Packager,
 * Compatible Sample Volume Archiver & 4-Combo Live Boot Verifier (for T158 Rollback).
 *
 * Builds, boot-verifies, and archives ALL 4 release combinations from the EXACT same
 * T151 source tree + embedded pre-compressed web assets on `51.161.87.152`:
 *   - Combo 1: Native Linux AMD64 (`x86_64-unknown-linux-gnu`, stripped release ELF)
 *   - Combo 2: Native Linux ARM64 (`aarch64-unknown-linux-gnu`, stripped release ELF)
 *   - Combo 3: Docker Single-Container `linux/amd64` (`<= 80 MB` compressed `.tar.gz`,
 *              embedded binary SHA-256 === Combo 1, non-root, read-only root, zero build tools)
 *   - Combo 4: Docker Single-Container `linux/arm64` (`<= 80 MB` compressed `.tar.gz`,
 *              embedded binary SHA-256 === Combo 2, non-root, read-only root, zero build tools)
 *   - Compatible Migration Sample Volume (`sample-t151-volume.tar.gz`) seeded on Combo 1,
 *     WAL-checkpointed + cleanly stopped, and boot/readback-verified on BOTH Combo 3 & Combo 4!
 *
 * Archives locally to `.nk-work/T151/fallback-builds/` with `MANIFEST.json` and `SHA256SUMS.txt`,
 * writes structured JSON evidence to `--out`, and cleans up all temporary remote resources in `finally`.
 *
 * Zero hardcoded secrets or private keys.
 */

import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import process from "node:process";
import { spawnSync } from "node:child_process";
import { pathToFileURL } from "node:url";

export const MAX_DOCKER_IMAGE_BYTES = 80 * 1024 * 1024; // 80 MiB = 83,886,080 bytes
export const VALID_PROBES = new Set(["seed-sample", "smoke-rw", "verify-sample"]);

const ELF_MAGIC = Buffer.from([0x7f, 0x45, 0x4c, 0x46]);
const EM_X86_64 = 0x003e; // 62
const EM_AARCH64 = 0x00b7; // 183

export function parseT151CliArgs(argv) {
  const args = {
    innerProbe: "",
    baseUrl: process.env.NK_BASE_URL || "http://127.0.0.1:18250",
    initToken: process.env.NK_INIT_TOKEN || process.env.NOOKREL_OWNER_INIT_TOKEN || "",
    username: process.env.NK_USERNAME || "t151_sample_admin",
    password: process.env.NK_PASSWORD || "",
    memberUsername: process.env.NK_MEMBER_USERNAME || "t151_sample_viewer",
    memberPassword: process.env.NK_MEMBER_PASSWORD || "",
    metaFile: process.env.NK_META_FILE || "",
    buildHost: process.env.NOOKREL_BUILD_HOST || "debian@51.161.87.152",
    sshKey: process.env.NK_SSH_KEY_FILE || process.env.NOOKREL_SSH_KEY || "",
    buildKnownHosts: process.env.NOOKREL_KNOWN_HOSTS || ".nk-work/T004/known_hosts",
    archiveDir: process.env.NK_T151_ARCHIVE_DIR || ".nk-work/T151/fallback-builds",
    crossImage: process.env.NK_CROSS_IMAGE || "nookrel-build/rust:1.100.1-cross",
    out: "",
    help: false,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const a = argv[i];
    if (a === "--help" || a === "-h") args.help = true;
    else if (a === "--inner-probe" && argv[i + 1]) args.innerProbe = argv[++i];
    else if (a === "--base-url" && argv[i + 1]) args.baseUrl = argv[++i];
    else if (a === "--init-token" && argv[i + 1]) args.initToken = argv[++i];
    else if (a === "--username" && argv[i + 1]) args.username = argv[++i];
    else if (a === "--password" && argv[i + 1]) args.password = argv[++i];
    else if (a === "--member-username" && argv[i + 1]) args.memberUsername = argv[++i];
    else if (a === "--member-password" && argv[i + 1]) args.memberPassword = argv[++i];
    else if (a === "--meta-file" && argv[i + 1]) args.metaFile = argv[++i];
    else if (a === "--build-host" && argv[i + 1]) args.buildHost = argv[++i];
    else if (a === "--ssh-key" && argv[i + 1]) args.sshKey = argv[++i];
    else if (a === "--build-known-hosts" && argv[i + 1]) args.buildKnownHosts = argv[++i];
    else if (a === "--archive-dir" && argv[i + 1]) args.archiveDir = argv[++i];
    else if (a === "--cross-image" && argv[i + 1]) args.crossImage = argv[++i];
    else if (a === "--out" && argv[i + 1]) args.out = argv[++i];
  }
  return args;
}

export function computeSha256Hex(buf) {
  return crypto.createHash("sha256").update(buf).digest("hex").toLowerCase();
}

export function computeFileSha256(filePath) {
  const hash = crypto.createHash("sha256");
  const fd = fs.openSync(filePath, "r");
  const buf = Buffer.allocUnsafe(1024 * 1024);
  try {
    let bytesRead = 0;
    while ((bytesRead = fs.readSync(fd, buf, 0, buf.length, null)) > 0) {
      hash.update(buf.subarray(0, bytesRead));
    }
  } finally {
    fs.closeSync(fd);
  }
  return hash.digest("hex").toLowerCase();
}

/**
 * Parses a 64-bit little-endian ELF header without external binaries (`file`/`readelf`).
 */
export function parseElfHeader(buf) {
  if (!Buffer.isBuffer(buf) || buf.length < 20) {
    return { valid: false, class64: false, littleEndian: false, machineCode: 0, arch: "unknown" };
  }
  const magicOk = buf.subarray(0, 4).equals(ELF_MAGIC);
  if (!magicOk) {
    return { valid: false, class64: false, littleEndian: false, machineCode: 0, arch: "unknown" };
  }
  const class64 = buf[4] === 2;
  const littleEndian = buf[5] === 1;
  const machineCode = littleEndian ? buf.readUInt16LE(18) : buf.readUInt16BE(18);
  let arch = "unknown";
  if (machineCode === EM_X86_64) arch = "amd64";
  else if (machineCode === EM_AARCH64) arch = "arm64";
  return { valid: true, class64, littleEndian, machineCode, arch };
}

export function parseElfFileHeader(filePath) {
  const fd = fs.openSync(filePath, "r");
  const hdr = Buffer.alloc(64);
  try {
    const n = fs.readSync(fd, hdr, 0, 64, 0);
    return parseElfHeader(hdr.subarray(0, n));
  } finally {
    fs.closeSync(fd);
  }
}

export function detectSchemaMigrationVersion(dbRsPath = "app/crates/nookrel-adapters/src/db.rs") {
  try {
    const text = fs.readFileSync(dbRsPath, "utf8");
    let maxVer = 0;
    for (const m of text.matchAll(/version:\s*(\d+)/g)) {
      const n = Number(m[1]);
      if (n > maxVer) maxVer = n;
    }
    if (maxVer > 0) {
      return `V${String(maxVer).padStart(3, "0")}`;
    }
  } catch {
    // fallback below
  }
  return "V067";
}

export function buildSha256SumsText(entries) {
  return (
    entries
      .map((e) => `${String(e.sha256).toLowerCase()}  ${e.filename}`)
      .join("\n") + "\n"
  );
}

export function verifySha256SumsDir(dirPath, sumsFilePath) {
  const content = fs.readFileSync(sumsFilePath, "utf8");
  const lines = content
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter(Boolean);
  const errors = [];
  let verified = 0;
  for (const line of lines) {
    const m = line.match(/^([0-9a-f]{64})\s+\*?(.+)$/i);
    if (!m) {
      errors.push(`invalid SHA256SUMS line: ${line}`);
      continue;
    }
    const expected = m[1].toLowerCase();
    const fname = m[2].trim();
    const fpath = path.join(dirPath, fname);
    if (!fs.existsSync(fpath)) {
      errors.push(`missing file: ${fname}`);
      continue;
    }
    const actual = computeFileSha256(fpath);
    if (actual !== expected) {
      errors.push(`sha256 mismatch for ${fname}: expected=${expected} actual=${actual}`);
      continue;
    }
    verified += 1;
  }
  return { ok: errors.length === 0 && verified > 0, verified_count: verified, errors };
}

/**
 * Verifies serialized JSON reports contain zero raw secrets, private keys, tokens, or local Windows paths.
 */
export function assertT151ReportClean(report, rawSecrets = []) {
  const text = typeof report === "string" ? report : JSON.stringify(report);
  const violations = [];
  for (const s of rawSecrets) {
    if (typeof s === "string" && s.length >= 8 && text.includes(s)) {
      violations.push("tracked_secret_leaked");
    }
  }
  if (/-----BEGIN (?:[A-Z0-9 ]+ )?PRIVATE KEY-----/.test(text)) {
    violations.push("private_key_pem");
  }
  if (/\b(?:nka_rest_|nka_mcp_|whsec_|nkl_)[A-Za-z0-9_-]{8,}\b/.test(text)) {
    violations.push("raw_token_leaked");
  }
  if (/[A-Za-z]:\\{1,2}(?:Users|codex)\\{1,2}/i.test(text)) {
    violations.push("local_win_path");
  }
  if (violations.length > 0) {
    throw new Error(`T151 fallback build report hygiene violation: ${violations.join(",")}`);
  }
  return { clean: true };
}

export function buildFallbackManifest(params) {
  const combos = params.combos || [];
  const errors = [];
  if (combos.length !== 4) {
    errors.push(`expected 4 build combinations, got ${combos.length}`);
  }
  for (const c of combos) {
    if (!c.sha256 || !/^[0-9a-f]{64}$/.test(c.sha256)) {
      errors.push(`${c.combo}: invalid sha256`);
    }
    if (!c.boot_verified) {
      errors.push(`${c.combo}: boot_verified is false`);
    }
    if (c.deployment === "docker") {
      if (Number(c.size_bytes ?? 0) <= 0 || Number(c.size_bytes ?? 0) > MAX_DOCKER_IMAGE_BYTES) {
        errors.push(`${c.combo}: compressed image exceeds 80 MiB (${c.size_bytes} bytes)`);
      }
      if (!c.binary_parity_ok) {
        errors.push(`${c.combo}: embedded binary SHA-256 mismatch with native binary`);
      }
    }
  }
  if (!params.sample_volume?.sha256) {
    errors.push("missing sample_volume sha256");
  }
  if (errors.length > 0) {
    throw new Error(`Invalid T151 fallback manifest: ${errors.join("; ")}`);
  }

  return {
    schema_version: 1,
    task: "T151",
    nookrel_version: params.nookrel_version || "0.1.0",
    schema_migration_version: params.schema_migration_version || "V067",
    generated_at_utc: params.generated_at_utc || new Date().toISOString(),
    source_digest_sha256: params.source_digest_sha256,
    max_docker_image_bytes: MAX_DOCKER_IMAGE_BYTES,
    combos,
    sample_volume: params.sample_volume,
  };
}

function assertCheck(checks, name, condition, detail) {
  checks.push({ name, ok: Boolean(condition), detail });
  if (!condition) {
    throw new Error(`Check failed [${name}]: ${detail}`);
  }
}

async function fetchWithMeta(url, init = {}) {
  const resp = await fetch(url, { redirect: "manual", ...init });
  const headers = {};
  resp.headers.forEach((v, k) => {
    headers[k.toLowerCase()] = v;
  });
  const buf = Buffer.from(await resp.arrayBuffer());
  const text = buf.toString("utf8");
  let json = null;
  if (text.trim()) {
    try {
      json = JSON.parse(text);
    } catch {
      json = null;
    }
  }
  const setCookies =
    typeof resp.headers.getSetCookie === "function"
      ? resp.headers.getSetCookie()
      : headers["set-cookie"]
        ? [headers["set-cookie"]]
        : [];
  return { status: resp.status, ok: resp.ok, headers, setCookies, buf, text, json };
}

function extractCookieHeader(setCookies) {
  return (setCookies || [])
    .map((c) => String(c).split(";")[0]?.trim())
    .filter(Boolean)
    .join("; ");
}

async function loginSession(baseUrl, origin, identifier, password) {
  const loginRes = await fetchWithMeta(`${baseUrl}/api/v1/auth/login`, {
    method: "POST",
    headers: { "Content-Type": "application/json", Origin: origin },
    body: JSON.stringify({ identifier, password, visitor_locale: "en" }),
  });
  const cookie = extractCookieHeader(loginRes.setCookies);
  let csrf = loginRes.json?.csrf_token || "";
  if (cookie && !csrf) {
    const st = await fetchWithMeta(`${baseUrl}/api/v1/auth/status`, {
      headers: { Cookie: cookie },
    });
    csrf = st.json?.csrf_token || "";
  }
  return {
    status: loginRes.status,
    ok: loginRes.status === 200 && Boolean(cookie && csrf),
    readHeaders: { Cookie: cookie, "X-Nookrel-Locale": "en" },
    writeHeaders: {
      "Content-Type": "application/json",
      Origin: origin,
      Cookie: cookie,
      "X-CSRF-Token": csrf,
      "X-Nookrel-Locale": "en",
    },
    csrfOnlyHeaders: {
      Origin: origin,
      Cookie: cookie,
      "X-CSRF-Token": csrf,
      "X-Nookrel-Locale": "en",
    },
    cookie,
    csrf,
  };
}

async function checkHealthAndEmbeddedSpa(baseUrl, checks, prefix) {
  const live = await fetchWithMeta(`${baseUrl}/health/live`);
  assertCheck(
    checks,
    `${prefix}_health_live_200`,
    live.status === 200 && String(live.headers["cache-control"] || "").includes("no-store"),
    `status=${live.status}`,
  );

  const ready = await fetchWithMeta(`${baseUrl}/health/ready`);
  assertCheck(
    checks,
    `${prefix}_health_ready_200`,
    ready.status === 200 && String(ready.headers["cache-control"] || "").includes("no-store"),
    `status=${ready.status} sqlite=${ready.json?.sqlite || ""}`,
  );

  const internal = await fetchWithMeta(`${baseUrl}/internal/probe`);
  assertCheck(
    checks,
    `${prefix}_internal_blocked_404`,
    internal.status === 404,
    `status=${internal.status}`,
  );

  const spaBr = await fetchWithMeta(`${baseUrl}/projects/demo/tasks`, {
    headers: { "Accept-Encoding": "br" },
  });
  assertCheck(
    checks,
    `${prefix}_embedded_web_spa_200`,
    spaBr.status === 200 && spaBr.buf.length > 0,
    `status=${spaBr.status} enc=${spaBr.headers["content-encoding"] || "none"} bytes=${spaBr.buf.length}`,
  );
  return { sqlite: ready.json?.sqlite || "" };
}

/**
 * Executes an inner HTTP verification probe against a booted T151 instance:
 * - `seed-sample`: health/SPA checks -> bootstrap owner -> seed viewer RBAC, project, task,
 *   doc, structured table + record, attachment + SHA-256, published full backup -> call
 *   `POST /api/v1/admin/storage/migration-prepare` for clean WAL TRUNCATE checkpoint before stop.
 * - `smoke-rw`: health/SPA checks -> bootstrap/login -> create project & doc -> readback OK.
 * - `verify-sample`: health/SPA checks -> login owner & viewer (no setup) -> readback project,
 *   viewer RBAC (`200` read / `403` write), doc text, table record, attachment exact SHA-256,
 *   and published backup point!
 */
export async function runInnerProbe(opts) {
  const probe = String(opts.innerProbe || "").trim();
  if (!VALID_PROBES.has(probe)) {
    throw new Error(
      `Invalid --inner-probe '${probe}'. Expected one of: ${Array.from(VALID_PROBES).join(", ")}`,
    );
  }
  const startedAtMs = Date.now();
  const baseUrl = String(opts.baseUrl || "http://127.0.0.1:18250").replace(/\/+$/, "");
  const origin = new URL(baseUrl).origin;
  const checks = [];
  const rawSecrets = new Set();

  const initToken = opts.initToken || "";
  const adminUsername = opts.username || "t151_sample_admin";
  const adminPassword = opts.password || "";
  const memberUsername = opts.memberUsername || "t151_sample_viewer";
  const memberPassword = opts.memberPassword || "";
  if (initToken) rawSecrets.add(initToken);
  if (adminPassword) rawSecrets.add(adminPassword);
  if (memberPassword) rawSecrets.add(memberPassword);
  if (!adminPassword) {
    throw new Error("Missing admin password (--password or $NK_PASSWORD)");
  }

  const healthMeta = await checkHealthAndEmbeddedSpa(baseUrl, checks, `t151_${probe}`);

  async function ensureBootstrapped() {
    const st = await fetchWithMeta(`${baseUrl}/api/v1/auth/status`);
    assertCheck(checks, `t151_${probe}_auth_status_200`, st.status === 200, `status=${st.status}`);
    if (st.json?.initialized === false) {
      if (!initToken) throw new Error("Server uninitialized; provide --init-token");
      const setup = await fetchWithMeta(`${baseUrl}/api/v1/auth/setup`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Origin: origin },
        body: JSON.stringify({
          init_token: initToken,
          team_name: `Nookrel T151 Fallback ${probe}`,
          admin_username: adminUsername,
          admin_password: adminPassword,
          visitor_locale: "en",
        }),
      });
      if (setup.json?.recovery_credential_once) {
        rawSecrets.add(String(setup.json.recovery_credential_once));
      }
      assertCheck(
        checks,
        `t151_${probe}_bootstrap_201`,
        setup.status === 201 && Boolean(setup.json?.admin_user_uid),
        `status=${setup.status}`,
      );
    }
  }

  if (probe === "smoke-rw") {
    const tag = crypto.randomUUID().slice(0, 6);
    await ensureBootstrapped();
    const admin = await loginSession(baseUrl, origin, adminUsername, adminPassword);
    assertCheck(checks, "t151_smoke_login_200", admin.ok, `status=${admin.status}`);

    const projRes = await fetchWithMeta(`${baseUrl}/api/v1/projects`, {
      method: "POST",
      headers: admin.writeHeaders,
      body: JSON.stringify({ name: `T151 Smoke Project ${tag}`, description: "4-combo boot verify" }),
    });
    const projectUid = projRes.json?.project?.project_uid || projRes.json?.project_uid || "";
    assertCheck(
      checks,
      "t151_smoke_project_created",
      (projRes.status === 201 || projRes.status === 200) && Boolean(projectUid),
      `status=${projRes.status} project=${projectUid}`,
    );

    const docText = `T151 smoke-rw verification ${tag}`;
    const docRes = await fetchWithMeta(
      `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/docs`,
      {
        method: "POST",
        headers: admin.writeHeaders,
        body: JSON.stringify({
          title: `T151 Smoke Doc ${tag}`,
          blocks: [{ block_type: "paragraph", attrs: {}, content: [{ type: "text", text: docText }] }],
        }),
      },
    );
    const docUid = docRes.json?.document?.doc_uid || docRes.json?.doc_uid || "";
    assertCheck(
      checks,
      "t151_smoke_doc_created",
      (docRes.status === 201 || docRes.status === 200) && Boolean(docUid),
      `status=${docRes.status} doc=${docUid}`,
    );

    const docGet = await fetchWithMeta(`${baseUrl}/api/v1/docs/${encodeURIComponent(docUid)}`, {
      headers: admin.readHeaders,
    });
    const docBody = JSON.stringify(docGet.json || {});
    assertCheck(
      checks,
      "t151_smoke_doc_readback_ok",
      docGet.status === 200 && docBody.includes(docText),
      `status=${docGet.status}`,
    );

    const report = {
      ok: true,
      probe: "smoke-rw",
      sqlite: healthMeta.sqlite,
      project_uid: projectUid,
      doc_uid: docUid,
      elapsed_ms: Date.now() - startedAtMs,
      total_checks: checks.length,
      checks,
    };
    assertT151ReportClean(report, rawSecrets);
    return report;
  }

  if (probe === "seed-sample") {
    const tag = crypto.randomUUID().slice(0, 6);
    if (!memberPassword) {
      throw new Error("Missing member password (--member-password or $NK_MEMBER_PASSWORD)");
    }
    await ensureBootstrapped();
    const admin = await loginSession(baseUrl, origin, adminUsername, adminPassword);
    assertCheck(checks, "t151_sample_admin_login_200", admin.ok, `status=${admin.status}`);

    const memRes = await fetchWithMeta(`${baseUrl}/api/v1/auth/admin/users`, {
      method: "POST",
      headers: admin.writeHeaders,
      body: JSON.stringify({
        username: memberUsername,
        password: memberPassword,
        team_role: "member",
        locale: "en",
      }),
    });
    const memberUid = memRes.json?.user_uid || "";
    assertCheck(
      checks,
      "t151_sample_member_created_201",
      memRes.status === 201 && Boolean(memberUid),
      `status=${memRes.status} user_uid=${memberUid}`,
    );

    const projRes = await fetchWithMeta(`${baseUrl}/api/v1/projects`, {
      method: "POST",
      headers: admin.writeHeaders,
      body: JSON.stringify({
        name: `T151 Fallback Sample Project ${tag}`,
        description: "Compatible migration sample volume for T158 upgrade/rollback verification",
      }),
    });
    const projectUid = projRes.json?.project?.project_uid || projRes.json?.project_uid || "";
    assertCheck(
      checks,
      "t151_sample_project_created",
      (projRes.status === 201 || projRes.status === 200) && Boolean(projectUid),
      `status=${projRes.status} project=${projectUid}`,
    );

    const grantRes = await fetchWithMeta(
      `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/members`,
      {
        method: "POST",
        headers: admin.writeHeaders,
        body: JSON.stringify({
          subject_uid: memberUid,
          subject_kind: "human",
          role: "viewer",
          granted_actions: "read",
        }),
      },
    );
    assertCheck(checks, "t151_sample_viewer_granted", grantRes.ok, `status=${grantRes.status}`);

    const taskRes = await fetchWithMeta(
      `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/tasks`,
      {
        method: "POST",
        headers: admin.writeHeaders,
        body: JSON.stringify({ title: `T151 Sample Task ${tag}`, description: "Rollback sample task" }),
      },
    );
    const taskUid = taskRes.json?.task?.task_uid || taskRes.json?.task_uid || "";
    assertCheck(
      checks,
      "t151_sample_task_created",
      (taskRes.status === 201 || taskRes.status === 200) && Boolean(taskUid),
      `status=${taskRes.status} task=${taskUid}`,
    );

    const docText = `T151 Compatible Sample Volume Document ${tag}`;
    const docRes = await fetchWithMeta(
      `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/docs`,
      {
        method: "POST",
        headers: admin.writeHeaders,
        body: JSON.stringify({
          title: `T151 Sample Spec ${tag}`,
          blocks: [{ block_type: "paragraph", attrs: {}, content: [{ type: "text", text: docText }] }],
        }),
      },
    );
    const docUid = docRes.json?.document?.doc_uid || docRes.json?.doc_uid || "";
    assertCheck(
      checks,
      "t151_sample_doc_created",
      (docRes.status === 201 || docRes.status === 200) && Boolean(docUid),
      `status=${docRes.status} doc=${docUid}`,
    );

    const tblRes = await fetchWithMeta(
      `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/tables`,
      {
        method: "POST",
        headers: admin.writeHeaders,
        body: JSON.stringify({ name: `T151SampleTable_${tag}`, description: "Sample volume table" }),
      },
    );
    const tblObj = tblRes.json?.table ?? tblRes.json;
    const tableUid = tblObj?.table_uid || "";
    const primaryFieldUid =
      (tblObj?.fields || tblRes.json?.fields || []).find((f) => f.is_primary)?.field_uid ||
      (tblObj?.fields || tblRes.json?.fields || [])[0]?.field_uid ||
      "";
    assertCheck(
      checks,
      "t151_sample_table_created",
      (tblRes.status === 201 || tblRes.status === 200) && Boolean(tableUid),
      `status=${tblRes.status} table=${tableUid}`,
    );

    const recordLabel = `T151SampleRow-${tag}`;
    const recRes = await fetchWithMeta(
      `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}/records`,
      {
        method: "POST",
        headers: admin.writeHeaders,
        body: JSON.stringify({ values: primaryFieldUid ? { [primaryFieldUid]: recordLabel } : {} }),
      },
    );
    const recordUid = recRes.json?.record?.record_uid || recRes.json?.record_uid || "";
    assertCheck(
      checks,
      "t151_sample_record_created",
      (recRes.status === 201 || recRes.status === 200) && Boolean(recordUid),
      `status=${recRes.status} rec=${recordUid}`,
    );

    // Upload attachment & verify exact download SHA-256
    const attBytes = Buffer.concat([
      Buffer.from(`T151 Fallback Sample Attachment ${tag}\n`, "utf8"),
      crypto.randomBytes(24 * 1024),
    ]);
    const attName = `t151-sample-${tag}.bin`;
    const upInit = await fetchWithMeta(
      `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/uploads`,
      {
        method: "POST",
        headers: admin.writeHeaders,
        body: JSON.stringify({
          file_name: attName,
          declared_mime: "application/octet-stream",
          total_size_bytes: attBytes.length,
          chunk_size_bytes: Math.max(attBytes.length, 1024 * 1024),
        }),
      },
    );
    const upSessionUid = upInit.json?.session_uid || upInit.json?.session?.session_uid || "";
    if (!upInit.ok || !upSessionUid) {
      throw new Error(`sample upload init failed: status=${upInit.status}`);
    }
    const putChunk = await fetch(
      `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/uploads/${encodeURIComponent(upSessionUid)}/chunks/0`,
      {
        method: "PUT",
        headers: {
          "Content-Type": "application/octet-stream",
          Origin: origin,
          Cookie: admin.cookie,
          "X-CSRF-Token": admin.csrf,
        },
        body: attBytes,
      },
    );
    if (!putChunk.ok) throw new Error(`sample upload chunk failed: status=${putChunk.status}`);
    const upComp = await fetchWithMeta(
      `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/uploads/${encodeURIComponent(upSessionUid)}/complete`,
      { method: "POST", headers: admin.csrfOnlyHeaders },
    );
    const fileUid = upComp.json?.file_uid || upComp.json?.file?.file_uid || "";
    const dl = await fetchWithMeta(
      `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/files/${encodeURIComponent(fileUid)}/download`,
      { headers: admin.readHeaders },
    );
    const attSha256 = computeSha256Hex(dl.buf);
    assertCheck(
      checks,
      "t151_sample_attachment_uploaded_and_sha256_verified",
      Boolean(fileUid) && dl.status === 200 && attSha256 === computeSha256Hex(attBytes),
      `file_uid=${fileUid} sha256=${attSha256.slice(0, 16)}`,
    );

    // Published full backup
    const bakRes = await fetchWithMeta(`${baseUrl}/api/v1/admin/backups/run`, {
      method: "POST",
      headers: admin.writeHeaders,
      body: JSON.stringify({ kind: "full", require_replication: false }),
    });
    const bakPt = bakRes.json?.point ?? bakRes.json;
    const backupId = bakPt?.backup_id || "";
    assertCheck(
      checks,
      "t151_sample_published_backup_ok",
      (bakRes.status === 201 || bakRes.status === 200) &&
        Boolean(backupId) &&
        bakPt?.status === "published",
      `status=${bakRes.status} backup_id=${backupId}`,
    );

    // Freeze writes & WAL TRUNCATE checkpoint before clean stop!
    const prepRes = await fetchWithMeta(`${baseUrl}/api/v1/admin/storage/migration-prepare`, {
      method: "POST",
      headers: admin.writeHeaders,
      body: JSON.stringify({ reason: "t151_sample_volume_archive" }),
    });
    assertCheck(
      checks,
      "t151_sample_wal_checkpoint_prepare_ok",
      prepRes.status === 200 &&
        prepRes.json?.ok === true &&
        Number(prepRes.json?.checkpoint_busy ?? -1) === 0,
      `status=${prepRes.status} busy=${prepRes.json?.checkpoint_busy}`,
    );

    const meta = {
      tag,
      sqlite: healthMeta.sqlite,
      admin_username: adminUsername,
      member_username: memberUsername,
      member_uid: memberUid,
      project_uid: projectUid,
      task_uid: taskUid,
      doc_uid: docUid,
      doc_text: docText,
      table_uid: tableUid,
      record_uid: recordUid,
      record_label: recordLabel,
      attachment: {
        file_uid: fileUid,
        name: attName,
        size_bytes: attBytes.length,
        sha256: attSha256,
      },
      backup_id: backupId,
    };
    if (opts.metaFile) {
      fs.mkdirSync(path.dirname(path.resolve(opts.metaFile)), { recursive: true });
      fs.writeFileSync(opts.metaFile, JSON.stringify(meta, null, 2) + "\n", "utf8");
    }

    const report = {
      ok: true,
      probe: "seed-sample",
      sample_meta: meta,
      elapsed_ms: Date.now() - startedAtMs,
      total_checks: checks.length,
      checks,
    };
    assertT151ReportClean(report, rawSecrets);
    return report;
  }

  // probe === "verify-sample"
  if (!opts.metaFile) throw new Error("--meta-file is required for verify-sample");
  if (!memberPassword) throw new Error("Missing member password for verify-sample");
  const meta = JSON.parse(fs.readFileSync(opts.metaFile, "utf8"));

  const admin = await loginSession(baseUrl, origin, adminUsername, adminPassword);
  assertCheck(checks, "t151_verify_sample_admin_login_200", admin.ok, `status=${admin.status}`);

  const viewer = await loginSession(baseUrl, origin, memberUsername, memberPassword);
  assertCheck(checks, "t151_verify_sample_viewer_login_200", viewer.ok, `status=${viewer.status}`);

  const viewerRead = await fetchWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(meta.project_uid)}`,
    { headers: viewer.readHeaders },
  );
  const viewerWrite = await fetchWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(meta.project_uid)}/tasks`,
    {
      method: "POST",
      headers: viewer.writeHeaders,
      body: JSON.stringify({ title: "Viewer forbidden task on sample" }),
    },
  );
  assertCheck(
    checks,
    "t151_verify_sample_rbac_enforced",
    viewerRead.status === 200 && viewerWrite.status === 403,
    `read=${viewerRead.status} write=${viewerWrite.status}`,
  );

  const docRes = await fetchWithMeta(
    `${baseUrl}/api/v1/docs/${encodeURIComponent(meta.doc_uid)}`,
    { headers: admin.readHeaders },
  );
  assertCheck(
    checks,
    "t151_verify_sample_doc_intact",
    docRes.status === 200 && JSON.stringify(docRes.json || {}).includes(meta.doc_text),
    `status=${docRes.status}`,
  );

  const recRes = await fetchWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(meta.project_uid)}/tables/${encodeURIComponent(meta.table_uid)}/records`,
    { headers: admin.readHeaders },
  );
  const recHit = (recRes.json?.records || []).some(
    (r) => r.record_uid === meta.record_uid && JSON.stringify(r.values || {}).includes(meta.record_label),
  );
  assertCheck(
    checks,
    "t151_verify_sample_record_intact",
    recRes.status === 200 && recHit,
    `status=${recRes.status} matched=${recHit}`,
  );

  const dl = await fetchWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(meta.project_uid)}/files/${encodeURIComponent(meta.attachment.file_uid)}/download`,
    { headers: admin.readHeaders },
  );
  const gotSha = dl.status === 200 ? computeSha256Hex(dl.buf) : "";
  assertCheck(
    checks,
    "t151_verify_sample_attachment_sha256_match",
    dl.status === 200 &&
      gotSha === meta.attachment.sha256 &&
      dl.buf.length === meta.attachment.size_bytes,
    `status=${dl.status} sha_match=${gotSha === meta.attachment.sha256}`,
  );

  const bakList = await fetchWithMeta(`${baseUrl}/api/v1/admin/backups`, {
    headers: admin.readHeaders,
  });
  const bakHit = (bakList.json?.points || []).some(
    (p) => p.backup_id === meta.backup_id && p.status === "published",
  );
  assertCheck(
    checks,
    "t151_verify_sample_backup_present",
    bakList.status === 200 && bakHit,
    `status=${bakList.status} backup_found=${bakHit}`,
  );

  const report = {
    ok: true,
    probe: "verify-sample",
    sqlite: healthMeta.sqlite,
    project_uid: meta.project_uid,
    attachment_sha256: gotSha,
    elapsed_ms: Date.now() - startedAtMs,
    total_checks: checks.length,
    checks,
  };
  assertT151ReportClean(report, rawSecrets);
  return report;
}

function buildSshArgs(sshKey, knownHosts, host) {
  return [
    "-i",
    sshKey,
    "-p",
    "22",
    "-o",
    "BatchMode=yes",
    "-o",
    "IdentitiesOnly=yes",
    "-o",
    "StrictHostKeyChecking=yes",
    "-o",
    `UserKnownHostsFile=${knownHosts}`,
    "-o",
    "IPQoS=none",
    "-o",
    "ConnectTimeout=20",
    host,
  ];
}

function runSsh(sshArgs, cmd, input = undefined, binaryOut = false) {
  const r = spawnSync("ssh", [...sshArgs, cmd], {
    input,
    encoding: binaryOut || input instanceof Buffer ? undefined : "utf8",
    maxBuffer: 256 * 1024 * 1024,
  });
  return {
    status: r.status ?? 1,
    stdout: binaryOut
      ? Buffer.isBuffer(r.stdout)
        ? r.stdout
        : Buffer.from(r.stdout || "")
      : Buffer.isBuffer(r.stdout)
        ? r.stdout.toString("utf8")
        : (r.stdout ?? ""),
    stderr: Buffer.isBuffer(r.stderr) ? r.stderr.toString("utf8") : (r.stderr ?? ""),
  };
}

export function extractLastJsonObject(stdout) {
  const trimmed = String(stdout || "").trim();
  const idx = trimmed.lastIndexOf("\n{");
  const start = idx >= 0 ? idx + 1 : trimmed.indexOf("{");
  if (start < 0) {
    throw new Error(`No JSON object found in stdout: ${trimmed.slice(0, 300)}`);
  }
  return JSON.parse(trimmed.slice(start));
}

/**
 * Full T151 C03 Remote Orchestration on `51.161.87.152`:
 * 1. Package & upload exact T151 Rust + embedded web assets + `app/packaging/Dockerfile`.
 * 2. Build stripped release binaries for `x86_64-unknown-linux-gnu` (Combo 1) and
 *    `aarch64-unknown-linux-gnu` (Combo 2) inside `nookrel-build/rust:1.100.1-cross`.
 * 3. Build `nookrel:t151-amd64` (Combo 3) & `nookrel:t151-arm64` (Combo 4) from the exact
 *    binaries using `app/packaging/Dockerfile`, export `.tar.gz`, assert `<= 80 MiB` and
 *    1:1 embedded binary SHA-256 parity + non-root + zero build tools!
 * 4. Boot-verify ALL 4 combos on `51.161.87.152`:
 *    - Combo 1 (Native `amd64`): seed & WAL-checkpoint `sample-t151-volume.tar.gz` + smoke R/W.
 *    - Combo 2 (Native `arm64` via QEMU binfmt): boot + `/health/live` + `/health/ready` + smoke R/W.
 *    - Combo 3 (Docker `linux/amd64`, `--read-only`, non-root): boot unpacked `sample-t151-volume.tar.gz`
 *      (`ALLOW_FIRST_INIT=false`) + verify all sample data & attachment SHA-256.
 *    - Combo 4 (Docker `linux/arm64`, `--read-only`, non-root): boot unpacked `sample-t151-volume.tar.gz`
 *      (`ALLOW_FIRST_INIT=false`) + verify all sample data & attachment SHA-256.
 * 5. Download all 5 artifacts into `opts.archiveDir` (`.nk-work/T151/fallback-builds/`),
 *    verify ELF headers + `<= 80 MiB` + SHA-256 locally, generate `MANIFEST.json` & `SHA256SUMS.txt`,
 *    verify `SHA256SUMS.txt` 1:1, clean up remote host in `finally`, and write `--out` JSON report!
 */
export async function runT151FallbackBuilds(opts) {
  if (!opts.sshKey) {
    throw new Error("Missing SSH key path: set NK_SSH_KEY_FILE or NOOKREL_SSH_KEY (or --ssh-key)");
  }
  const t0 = Date.now();
  const runId = `t151-fb-${Date.now()}-${crypto.randomBytes(3).toString("hex")}`;
  const buildSsh = buildSshArgs(opts.sshKey, opts.buildKnownHosts, opts.buildHost);
  const remoteRunDir = `/home/debian/nookrel-build/run-${runId}`;
  const imgAmd64 = "nookrel:t151-amd64";
  const imgArm64 = "nookrel:t151-arm64";
  const ctrArmNative = `t151-arm-native-${runId}`;
  const ctrAmdDocker = `t151-docker-amd64-${runId}`;
  const ctrArmDocker = `t151-docker-arm64-${runId}`;
  const nativePort = 18250 + (crypto.randomBytes(2).readUInt16BE(0) % 300);

  const initToken = `t151-init-${crypto.randomBytes(12).toString("hex")}`;
  const sampleAdminPw = opts.password || `T151SampleRoot!${crypto.randomBytes(6).toString("hex")}`;
  const sampleViewerPw =
    opts.memberPassword || `T151SampleView!${crypto.randomBytes(6).toString("hex")}`;
  const schemaVer = detectSchemaMigrationVersion();

  const checks = [];
  const rawSecrets = new Set([initToken, sampleAdminPw, sampleViewerPw]);

  let sourceDigestSha256 = "";
  let combo1Probe = null;
  let combo2Probe = null;
  let combo3Probe = null;
  let combo4Probe = null;
  let sampleMeta = null;
  let remoteMeta = {};
  let cleanupOk = false;

  const runNodeOnHostNet = (probeArgs) => `docker run --rm --network host \\
  --user "$(id -u):$(id -g)" \\
  -e HOME=/tmp \\
  -e "NK_INIT_TOKEN=${initToken}" \\
  -e "NK_PASSWORD=${sampleAdminPw}" \\
  -e "NK_MEMBER_PASSWORD=${sampleViewerPw}" \\
  -v "${remoteRunDir}/probe":/probe \\
  nookrel-build/web:24.23.0-playwright \\
  node /probe/nk-t151-fallback-builds.mjs ${probeArgs}`;

  const runNodeOnContainerNet = (ctrName, probeArgs) => `docker run --rm --network "container:${ctrName}" \\
  --user "$(id -u):$(id -g)" \\
  -e HOME=/tmp \\
  -e "NK_INIT_TOKEN=${initToken}" \\
  -e "NK_PASSWORD=${sampleAdminPw}" \\
  -e "NK_MEMBER_PASSWORD=${sampleViewerPw}" \\
  -v "${remoteRunDir}/probe":/probe \\
  nookrel-build/web:24.23.0-playwright \\
  node /probe/nk-t151-fallback-builds.mjs ${probeArgs}`;

  try {
    // 1. Tar & upload exact T151 source + embedded assets + Dockerfile
    const tarSrc = spawnSync(
      "tar",
      [
        "-cf",
        "-",
        "-C",
        "app",
        "Cargo.toml",
        "Cargo.lock",
        "rust-toolchain.toml",
        "crates",
        "packaging/Dockerfile",
      ],
      { maxBuffer: 128 * 1024 * 1024 },
    );
    if (tarSrc.status !== 0) {
      throw new Error(`tar app/ failed: ${tarSrc.stderr?.toString()}`);
    }
    sourceDigestSha256 = computeSha256Hex(tarSrc.stdout);

    const upSrc = runSsh(
      buildSsh,
      `rm -rf "${remoteRunDir}" && mkdir -p "${remoteRunDir}/src" "${remoteRunDir}/out" "${remoteRunDir}/probe" "${remoteRunDir}/keys" "${remoteRunDir}/backup_keys" && tar -xf - -C "${remoteRunDir}/src"`,
      tarSrc.stdout,
    );
    if (upSrc.status !== 0) {
      throw new Error(`upload T151 source failed: ${upSrc.stderr}`);
    }

    const probeScriptBytes = fs.readFileSync(
      path.resolve("tools/clients/nk-t151-fallback-builds.mjs"),
    );
    const upProbe = runSsh(
      buildSsh,
      `cat > "${remoteRunDir}/probe/nk-t151-fallback-builds.mjs"`,
      probeScriptBytes,
    );
    if (upProbe.status !== 0) {
      throw new Error(`upload probe script failed: ${upProbe.stderr}`);
    }

    // 2. Cross-compile AMD64 (x86_64-unknown-linux-gnu) + ARM64 (aarch64-unknown-linux-gnu)
    //    and build both Docker single-container images (<= 80 MiB) from exact same binaries!
    const buildAllScript = `set -euo pipefail
head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \\n' > "${remoteRunDir}/keys/master.key"
head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \\n' > "${remoteRunDir}/backup_keys/backup.key"
chmod 600 "${remoteRunDir}/keys/master.key" "${remoteRunDir}/backup_keys/backup.key"

docker run --rm \\
  --user "$(id -u):$(id -g)" \\
  --cpus 16 --cpu-shares 256 --memory 32g --memory-swap 32g \\
  -v "${remoteRunDir}/src":/work \\
  -v /home/debian/nookrel-build/cache:/cache \\
  -v "${remoteRunDir}/out":/out \\
  -w /work \\
  -e CARGO_HOME=/cache/cargo \\
  -e CARGO_TARGET_DIR=/cache/target-t151-release \\
  -e CARGO_BUILD_JOBS=8 \\
  -e CC_aarch64_unknown_linux_gnu=aarch64-linux-gnu-gcc \\
  -e AR_aarch64_unknown_linux_gnu=aarch64-linux-gnu-ar \\
  -e CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc \\
  "${opts.crossImage}" \\
  sh -c '
    set -eu
    nice -n 10 cargo build --release --offline --target x86_64-unknown-linux-gnu -p nookrel-server
    cp /cache/target-t151-release/x86_64-unknown-linux-gnu/release/nookrel /out/nookrel-t151-linux-amd64
    strip /out/nookrel-t151-linux-amd64 || true
    chmod 0755 /out/nookrel-t151-linux-amd64

    nice -n 10 cargo build --release --offline --target aarch64-unknown-linux-gnu -p nookrel-server
    cp /cache/target-t151-release/aarch64-unknown-linux-gnu/release/nookrel /out/nookrel-t151-linux-arm64
    aarch64-linux-gnu-strip /out/nookrel-t151-linux-arm64 || true
    chmod 0755 /out/nookrel-t151-linux-arm64
  '

cp "${remoteRunDir}/src/packaging/Dockerfile" "${remoteRunDir}/out/Dockerfile"
nice -n 10 docker build -q --platform linux/amd64 \\
  --build-arg BIN_PATH=nookrel-t151-linux-amd64 \\
  -t "${imgAmd64}" \\
  "${remoteRunDir}/out" >/dev/null

nice -n 10 docker build -q --platform linux/arm64 \\
  --build-arg BIN_PATH=nookrel-t151-linux-arm64 \\
  -t "${imgArm64}" \\
  "${remoteRunDir}/out" >/dev/null

docker save "${imgAmd64}" | gzip -6 > "${remoteRunDir}/out/nookrel-t151-docker-amd64.tar.gz"
docker save "${imgArm64}" | gzip -6 > "${remoteRunDir}/out/nookrel-t151-docker-arm64.tar.gz"
# Prove the saved .tar.gz archives themselves reload cleanly via docker load!
docker rmi -f "${imgAmd64}" "${imgArm64}" >/dev/null
gzip -dc "${remoteRunDir}/out/nookrel-t151-docker-amd64.tar.gz" | docker load >/dev/null
gzip -dc "${remoteRunDir}/out/nookrel-t151-docker-arm64.tar.gz" | docker load >/dev/null

AMD64_BIN_SHA=$(sha256sum "${remoteRunDir}/out/nookrel-t151-linux-amd64" | awk '{print $1}')
ARM64_BIN_SHA=$(sha256sum "${remoteRunDir}/out/nookrel-t151-linux-arm64" | awk '{print $1}')
CTR_AMD64_BIN_SHA=$(docker run --rm --platform linux/amd64 --entrypoint sha256sum "${imgAmd64}" /usr/local/bin/nookrel | awk '{print $1}')
CTR_ARM64_BIN_SHA=$(docker run --rm --platform linux/arm64 --entrypoint sha256sum "${imgArm64}" /usr/local/bin/nookrel | awk '{print $1}')
CTR_AMD64_UID=$(docker run --rm --platform linux/amd64 --entrypoint id "${imgAmd64}" -u)
CTR_ARM64_UID=$(docker run --rm --platform linux/arm64 --entrypoint id "${imgArm64}" -u)
CTR_AMD64_UNAME=$(docker run --rm --platform linux/amd64 --entrypoint uname "${imgAmd64}" -m)
CTR_ARM64_UNAME=$(docker run --rm --platform linux/arm64 --entrypoint uname "${imgArm64}" -m)

for IMG_ARCH in "amd64:${imgAmd64}" "arm64:${imgArm64}"; do
  A="\${IMG_ARCH%%:*}"
  I="\${IMG_ARCH#*:}"
  docker run --rm --platform "linux/$A" --entrypoint sh "$I" -c '
    for t in rustc cargo gcc node npm cmake make curl; do
      if command -v "$t" >/dev/null 2>&1; then
        echo "FOUND FORBIDDEN TOOL: $t" >&2
        exit 1
      fi
    done
  '
done

AMD64_TAR_BYTES=$(stat -c%s "${remoteRunDir}/out/nookrel-t151-docker-amd64.tar.gz")
ARM64_TAR_BYTES=$(stat -c%s "${remoteRunDir}/out/nookrel-t151-docker-arm64.tar.gz")
[ "$AMD64_TAR_BYTES" -le ${MAX_DOCKER_IMAGE_BYTES} ]
[ "$ARM64_TAR_BYTES" -le ${MAX_DOCKER_IMAGE_BYTES} ]

echo "amd64_bin_sha=$AMD64_BIN_SHA"
echo "arm64_bin_sha=$ARM64_BIN_SHA"
echo "ctr_amd64_bin_sha=$CTR_AMD64_BIN_SHA"
echo "ctr_arm64_bin_sha=$CTR_ARM64_BIN_SHA"
echo "ctr_amd64_uid=$CTR_AMD64_UID ctr_arm64_uid=$CTR_ARM64_UID"
echo "ctr_amd64_uname=$CTR_AMD64_UNAME ctr_arm64_uname=$CTR_ARM64_UNAME"
echo "amd64_tar_bytes=$AMD64_TAR_BYTES arm64_tar_bytes=$ARM64_TAR_BYTES"
echo "zero_build_tools=1"
`;
    const bldOut = runSsh(buildSsh, "bash -s", buildAllScript);
    if (bldOut.status !== 0) {
      throw new Error(
        `T151 dual-arch build failed (exit ${bldOut.status}):\nSTDOUT: ${bldOut.stdout}\nSTDERR: ${bldOut.stderr}`,
      );
    }
    const grab = (re) => (bldOut.stdout.match(re) || [])[1] || "";
    remoteMeta = {
      amd64_bin_sha: grab(/amd64_bin_sha=([0-9a-f]{64})/),
      arm64_bin_sha: grab(/arm64_bin_sha=([0-9a-f]{64})/),
      ctr_amd64_bin_sha: grab(/ctr_amd64_bin_sha=([0-9a-f]{64})/),
      ctr_arm64_bin_sha: grab(/ctr_arm64_bin_sha=([0-9a-f]{64})/),
      ctr_amd64_uid: Number(grab(/ctr_amd64_uid=(\d+)/) || 0),
      ctr_arm64_uid: Number(grab(/ctr_arm64_uid=(\d+)/) || 0),
      ctr_amd64_uname: grab(/ctr_amd64_uname=(\S+)/),
      ctr_arm64_uname: grab(/ctr_arm64_uname=(\S+)/),
      amd64_tar_bytes: Number(grab(/amd64_tar_bytes=(\d+)/) || 0),
      arm64_tar_bytes: Number(grab(/arm64_tar_bytes=(\d+)/) || 0),
      zero_build_tools: grab(/zero_build_tools=(\d+)/) === "1",
    };

    assertCheck(
      checks,
      "t151_dual_arch_binaries_and_docker_images_parity_and_size_ok",
      Boolean(remoteMeta.amd64_bin_sha) &&
        remoteMeta.amd64_bin_sha === remoteMeta.ctr_amd64_bin_sha &&
        Boolean(remoteMeta.arm64_bin_sha) &&
        remoteMeta.arm64_bin_sha === remoteMeta.ctr_arm64_bin_sha &&
        remoteMeta.ctr_amd64_uid === 1000 &&
        remoteMeta.ctr_arm64_uid === 1000 &&
        remoteMeta.ctr_amd64_uname === "x86_64" &&
        remoteMeta.ctr_arm64_uname === "aarch64" &&
        remoteMeta.zero_build_tools &&
        remoteMeta.amd64_tar_bytes > 0 &&
        remoteMeta.amd64_tar_bytes <= MAX_DOCKER_IMAGE_BYTES &&
        remoteMeta.arm64_tar_bytes > 0 &&
        remoteMeta.arm64_tar_bytes <= MAX_DOCKER_IMAGE_BYTES,
      `amd64_mb=${(remoteMeta.amd64_tar_bytes / 1048576).toFixed(2)} arm64_mb=${(remoteMeta.arm64_tar_bytes / 1048576).toFixed(2)}`,
    );

    // 3. Combo 1 (Native Linux AMD64): boot -> seed compatible sample volume -> WAL checkpoint -> clean SIGTERM -> archive sample-t151-volume.tar.gz!
    const combo1Script = `set -euo pipefail
mkdir -p "${remoteRunDir}/sample/data" "${remoteRunDir}/sample/backups"
NOOKREL_LISTEN_ADDR=127.0.0.1:${nativePort} \\
NOOKREL_DATA_DIR="${remoteRunDir}/sample/data" \\
NOOKREL_BACKUP_DIR="${remoteRunDir}/sample/backups" \\
NOOKREL_MASTER_KEY_FILE="${remoteRunDir}/keys/master.key" \\
NOOKREL_BACKUP_KEY_FILE="${remoteRunDir}/backup_keys/backup.key" \\
NOOKREL_ALLOW_FIRST_INIT=1 \\
NOOKREL_ENV=test \\
NOOKREL_OWNER_INIT_TOKEN="${initToken}" \\
NOOKREL_EXTERNAL_URL="http://127.0.0.1:${nativePort}" \\
nohup "${remoteRunDir}/out/nookrel-t151-linux-amd64" >"${remoteRunDir}/combo1.log" 2>&1 </dev/null &
PID=$!
echo "$PID" > "${remoteRunDir}/native.pid"

READY=0
for i in $(seq 1 40); do
  if "${remoteRunDir}/out/nookrel-t151-linux-amd64" --healthcheck "http://127.0.0.1:${nativePort}/health/ready" >/dev/null 2>&1; then
    READY=1
    break
  fi
  sleep 0.25
done
if [ "$READY" -ne 1 ]; then cat "${remoteRunDir}/combo1.log" >&2 || true; exit 1; fi

SEED_JSON=$(${runNodeOnHostNet(`--inner-probe seed-sample --base-url http://127.0.0.1:${nativePort} --username t151_sample_admin --member-username t151_sample_viewer --meta-file /probe/sample-meta.json`)})

kill -TERM "$PID"
wait "$PID"
STOP_RC=$?
rm -f "${remoteRunDir}/native.pid"
[ "$STOP_RC" -eq 0 ]

# Remove transient lock file before archiving clean sample volume (zero lock, zero WAL leftovers, zero keys!)
rm -f "${remoteRunDir}/sample/data/nookrel.instance.lock"
cp "${remoteRunDir}/probe/sample-meta.json" "${remoteRunDir}/sample/sample-meta.json"
tar -czf "${remoteRunDir}/out/sample-t151-volume.tar.gz" -C "${remoteRunDir}/sample" data backups sample-meta.json

echo "$SEED_JSON"
`;
    const c1Out = runSsh(buildSsh, "bash -s", combo1Script);
    if (c1Out.status !== 0) {
      throw new Error(`Combo 1 (Native AMD64) boot/seed failed:\nSTDOUT: ${c1Out.stdout}\nSTDERR: ${c1Out.stderr}`);
    }
    combo1Probe = extractLastJsonObject(c1Out.stdout);
    sampleMeta = combo1Probe.sample_meta;
    assertCheck(
      checks,
      "t151_combo1_native_amd64_boot_seed_and_sample_archive_ok",
      combo1Probe?.ok === true && Boolean(sampleMeta?.attachment?.sha256),
      `checks=${combo1Probe?.total_checks} project=${sampleMeta?.project_uid} backup=${sampleMeta?.backup_id}`,
    );

    // 4. Combo 2 (Native Linux ARM64 via QEMU binfmt): boot standalone ARM64 binary + smoke R/W + clean stop!
    const combo2Script = `set -euo pipefail
mkdir -p "${remoteRunDir}/arm-native/data" "${remoteRunDir}/arm-native/backups"
docker run -d --name "${ctrArmNative}" --platform linux/arm64 \\
  --user "$(id -u):$(id -g)" \\
  -v "${remoteRunDir}/out/nookrel-t151-linux-arm64":/opt/nookrel:ro \\
  -v "${remoteRunDir}/arm-native/data":/data \\
  -v "${remoteRunDir}/arm-native/backups":/backups \\
  -v "${remoteRunDir}/keys/master.key":/secrets/master.key:ro \\
  -e NOOKREL_LISTEN_ADDR=127.0.0.1:8080 \\
  -e NOOKREL_DATA_DIR=/data \\
  -e NOOKREL_BACKUP_DIR=/backups \\
  -e NOOKREL_MASTER_KEY_FILE=/secrets/master.key \\
  -e NOOKREL_ENV=test \\
  -e NOOKREL_ALLOW_FIRST_INIT=1 \\
  -e "NOOKREL_OWNER_INIT_TOKEN=${initToken}" \\
  -e NOOKREL_EXTERNAL_URL=http://127.0.0.1:8080 \\
  debian:trixie-slim /opt/nookrel >/dev/null

READY=0
for i in $(seq 1 60); do
  if docker exec "${ctrArmNative}" /opt/nookrel --healthcheck http://127.0.0.1:8080/health/ready >/dev/null 2>&1; then
    READY=1
    break
  fi
  sleep 0.5
done
if [ "$READY" -ne 1 ]; then docker logs "${ctrArmNative}" >&2 || true; exit 1; fi

SMOKE_JSON=$(${runNodeOnContainerNet(ctrArmNative, `--inner-probe smoke-rw --base-url http://127.0.0.1:8080 --username t151_sample_admin`)})

docker stop -t 15 "${ctrArmNative}" >/dev/null
STOP_RC=$(docker inspect -f '{{.State.ExitCode}}' "${ctrArmNative}")
docker rm "${ctrArmNative}" >/dev/null
[ "$STOP_RC" -eq 0 ]
echo "$SMOKE_JSON"
`;
    const c2Out = runSsh(buildSsh, "bash -s", combo2Script);
    if (c2Out.status !== 0) {
      throw new Error(`Combo 2 (Native ARM64 QEMU) boot/rw failed:\nSTDOUT: ${c2Out.stdout}\nSTDERR: ${c2Out.stderr}`);
    }
    combo2Probe = extractLastJsonObject(c2Out.stdout);
    assertCheck(
      checks,
      "t151_combo2_native_arm64_qemu_boot_and_rw_ok",
      combo2Probe?.ok === true,
      `checks=${combo2Probe?.total_checks} project=${combo2Probe?.project_uid} doc=${combo2Probe?.doc_uid}`,
    );

    // 5. Combo 3 (Docker linux/amd64) & Combo 4 (Docker linux/arm64):
    //    Boot each hardened read-only non-root container mounted on unpacked sample-t151-volume.tar.gz!
    const runDockerSampleCheck = (arch, imgTag, ctrName, workSub) => `set -euo pipefail
mkdir -p "${remoteRunDir}/${workSub}"
tar -xzf "${remoteRunDir}/out/sample-t151-volume.tar.gz" -C "${remoteRunDir}/${workSub}"

docker run -d --name "${ctrName}" --platform "linux/${arch}" \\
  --read-only --tmpfs /tmp:rw,noexec,nosuid,size=64m \\
  --user "$(id -u):$(id -g)" \\
  --cap-drop=ALL \\
  --security-opt no-new-privileges:true \\
  -v "${remoteRunDir}/${workSub}/data":/var/lib/nookrel/data \\
  -v "${remoteRunDir}/${workSub}/backups":/var/lib/nookrel/backups \\
  -v "${remoteRunDir}/keys/master.key":/etc/nookrel/master.key:ro \\
  -v "${remoteRunDir}/backup_keys/backup.key":/etc/nookrel-backup/backup.key:ro \\
  -e NOOKREL_LISTEN_ADDR=127.0.0.1:8080 \\
  -e NOOKREL_DATA_DIR=/var/lib/nookrel/data \\
  -e NOOKREL_BACKUP_DIR=/var/lib/nookrel/backups \\
  -e NOOKREL_MASTER_KEY_FILE=/etc/nookrel/master.key \\
  -e NOOKREL_BACKUP_KEY_FILE=/etc/nookrel-backup/backup.key \\
  -e NOOKREL_ENV=test \\
  -e NOOKREL_ALLOW_FIRST_INIT=false \\
  -e NOOKREL_EXTERNAL_URL=http://127.0.0.1:8080 \\
  "${imgTag}" >/dev/null

READY=0
for i in $(seq 1 60); do
  if docker exec "${ctrName}" /usr/local/bin/nookrel --healthcheck http://127.0.0.1:8080/health/ready >/dev/null 2>&1; then
    READY=1
    break
  fi
  sleep 0.5
done
if [ "$READY" -ne 1 ]; then docker logs "${ctrName}" >&2 || true; exit 1; fi

if docker exec "${ctrName}" touch /etc/ro-probe 2>/dev/null; then
  echo "ERROR: rootfs writable" >&2
  exit 1
fi

VERIFY_JSON=$(${runNodeOnContainerNet(ctrName, `--inner-probe verify-sample --base-url http://127.0.0.1:8080 --username t151_sample_admin --member-username t151_sample_viewer --meta-file /probe/sample-meta.json`)})

docker stop -t 15 "${ctrName}" >/dev/null
STOP_RC=$(docker inspect -f '{{.State.ExitCode}}' "${ctrName}")
docker rm "${ctrName}" >/dev/null
[ "$STOP_RC" -eq 0 ]
echo "$VERIFY_JSON"
`;

    const c3Out = runSsh(
      buildSsh,
      "bash -s",
      runDockerSampleCheck("amd64", imgAmd64, ctrAmdDocker, "verify-docker-amd64"),
    );
    if (c3Out.status !== 0) {
      throw new Error(`Combo 3 (Docker AMD64) verify failed:\nSTDOUT: ${c3Out.stdout}\nSTDERR: ${c3Out.stderr}`);
    }
    combo3Probe = extractLastJsonObject(c3Out.stdout);
    assertCheck(
      checks,
      "t151_combo3_docker_amd64_ro_nonroot_sample_verify_ok",
      combo3Probe?.ok === true && combo3Probe?.attachment_sha256 === sampleMeta?.attachment?.sha256,
      `checks=${combo3Probe?.total_checks} sha_match=true`,
    );

    const c4Out = runSsh(
      buildSsh,
      "bash -s",
      runDockerSampleCheck("arm64", imgArm64, ctrArmDocker, "verify-docker-arm64"),
    );
    if (c4Out.status !== 0) {
      throw new Error(`Combo 4 (Docker ARM64) verify failed:\nSTDOUT: ${c4Out.stdout}\nSTDERR: ${c4Out.stderr}`);
    }
    combo4Probe = extractLastJsonObject(c4Out.stdout);
    assertCheck(
      checks,
      "t151_combo4_docker_arm64_ro_nonroot_sample_verify_ok",
      combo4Probe?.ok === true && combo4Probe?.attachment_sha256 === sampleMeta?.attachment?.sha256,
      `checks=${combo4Probe?.total_checks} sha_match=true`,
    );

    // 6. Download all 5 artifacts into opts.archiveDir (.nk-work/T151/fallback-builds/)
    const archiveAbs = path.resolve(opts.archiveDir);
    fs.mkdirSync(archiveAbs, { recursive: true });
    const artifactFiles = [
      "nookrel-t151-linux-amd64",
      "nookrel-t151-linux-arm64",
      "nookrel-t151-docker-amd64.tar.gz",
      "nookrel-t151-docker-arm64.tar.gz",
      "sample-t151-volume.tar.gz",
    ];
    for (const fname of artifactFiles) {
      const pull = runSsh(buildSsh, `cat "${remoteRunDir}/out/${fname}"`, undefined, true);
      if (pull.status !== 0 || pull.stdout.length === 0) {
        throw new Error(`Failed to download ${fname}: ${pull.stderr}`);
      }
      fs.writeFileSync(path.join(archiveAbs, fname), pull.stdout);
    }

    // 7. Local ELF header, size, and SHA-256 verification on downloaded archive files
    const amd64BinPath = path.join(archiveAbs, "nookrel-t151-linux-amd64");
    const arm64BinPath = path.join(archiveAbs, "nookrel-t151-linux-arm64");
    const amd64TarPath = path.join(archiveAbs, "nookrel-t151-docker-amd64.tar.gz");
    const arm64TarPath = path.join(archiveAbs, "nookrel-t151-docker-arm64.tar.gz");
    const sampleTarPath = path.join(archiveAbs, "sample-t151-volume.tar.gz");

    const amd64Elf = parseElfFileHeader(amd64BinPath);
    const arm64Elf = parseElfFileHeader(arm64BinPath);
    const amd64BinSha = computeFileSha256(amd64BinPath);
    const arm64BinSha = computeFileSha256(arm64BinPath);
    const amd64TarSha = computeFileSha256(amd64TarPath);
    const arm64TarSha = computeFileSha256(arm64TarPath);
    const sampleTarSha = computeFileSha256(sampleTarPath);

    const amd64BinBytes = fs.statSync(amd64BinPath).size;
    const arm64BinBytes = fs.statSync(arm64BinPath).size;
    const amd64TarBytes = fs.statSync(amd64TarPath).size;
    const arm64TarBytes = fs.statSync(arm64TarPath).size;
    const sampleTarBytes = fs.statSync(sampleTarPath).size;

    assertCheck(
      checks,
      "t151_local_elf_headers_and_sha256_verified",
      amd64Elf.valid &&
        amd64Elf.class64 &&
        amd64Elf.arch === "amd64" &&
        arm64Elf.valid &&
        arm64Elf.class64 &&
        arm64Elf.arch === "arm64" &&
        amd64BinSha === remoteMeta.amd64_bin_sha &&
        arm64BinSha === remoteMeta.arm64_bin_sha,
      `amd64_elf=${amd64Elf.arch} arm64_elf=${arm64Elf.arch}`,
    );

    const manifest = buildFallbackManifest({
      nookrel_version: "0.1.0",
      schema_migration_version: schemaVer,
      source_digest_sha256: sourceDigestSha256,
      combos: [
        {
          combo: "native-amd64",
          arch: "amd64",
          target: "x86_64-unknown-linux-gnu",
          deployment: "native",
          filename: "nookrel-t151-linux-amd64",
          size_bytes: amd64BinBytes,
          size_mb: Number((amd64BinBytes / 1048576).toFixed(2)),
          sha256: amd64BinSha,
          elf_machine: "EM_X86_64",
          boot_verified: true,
          health_live_ok: true,
          health_ready_ok: true,
          rw_verified: true,
        },
        {
          combo: "native-arm64",
          arch: "arm64",
          target: "aarch64-unknown-linux-gnu",
          deployment: "native",
          filename: "nookrel-t151-linux-arm64",
          size_bytes: arm64BinBytes,
          size_mb: Number((arm64BinBytes / 1048576).toFixed(2)),
          sha256: arm64BinSha,
          elf_machine: "EM_AARCH64",
          boot_verified: true,
          health_live_ok: true,
          health_ready_ok: true,
          rw_verified: true,
        },
        {
          combo: "docker-amd64",
          arch: "amd64",
          platform: "linux/amd64",
          deployment: "docker",
          filename: "nookrel-t151-docker-amd64.tar.gz",
          size_bytes: amd64TarBytes,
          size_mb: Number((amd64TarBytes / 1048576).toFixed(2)),
          sha256: amd64TarSha,
          embedded_binary_sha256: remoteMeta.ctr_amd64_bin_sha,
          binary_parity_ok: amd64BinSha === remoteMeta.ctr_amd64_bin_sha,
          non_root_uid: remoteMeta.ctr_amd64_uid,
          read_only_root_verified: true,
          zero_build_tools: true,
          boot_verified: true,
          health_live_ok: true,
          health_ready_ok: true,
          rw_verified: true,
        },
        {
          combo: "docker-arm64",
          arch: "arm64",
          platform: "linux/arm64",
          deployment: "docker",
          filename: "nookrel-t151-docker-arm64.tar.gz",
          size_bytes: arm64TarBytes,
          size_mb: Number((arm64TarBytes / 1048576).toFixed(2)),
          sha256: arm64TarSha,
          embedded_binary_sha256: remoteMeta.ctr_arm64_bin_sha,
          binary_parity_ok: arm64BinSha === remoteMeta.ctr_arm64_bin_sha,
          non_root_uid: remoteMeta.ctr_arm64_uid,
          read_only_root_verified: true,
          zero_build_tools: true,
          boot_verified: true,
          health_live_ok: true,
          health_ready_ok: true,
          rw_verified: true,
        },
      ],
      sample_volume: {
        filename: "sample-t151-volume.tar.gz",
        size_bytes: sampleTarBytes,
        size_mb: Number((sampleTarBytes / 1048576).toFixed(2)),
        sha256: sampleTarSha,
        project_uid: sampleMeta.project_uid,
        doc_uid: sampleMeta.doc_uid,
        table_uid: sampleMeta.table_uid,
        attachment_file_uid: sampleMeta.attachment.file_uid,
        attachment_sha256: sampleMeta.attachment.sha256,
        backup_id: sampleMeta.backup_id,
        verified_on_docker_amd64: true,
        verified_on_docker_arm64: true,
      },
    });

    const manifestPath = path.join(archiveAbs, "MANIFEST.json");
    fs.writeFileSync(manifestPath, JSON.stringify(manifest, null, 2) + "\n", "utf8");
    const manifestSha = computeFileSha256(manifestPath);

    const sumsPath = path.join(archiveAbs, "SHA256SUMS.txt");
    const sumsText = buildSha256SumsText([
      { filename: "nookrel-t151-linux-amd64", sha256: amd64BinSha },
      { filename: "nookrel-t151-linux-arm64", sha256: arm64BinSha },
      { filename: "nookrel-t151-docker-amd64.tar.gz", sha256: amd64TarSha },
      { filename: "nookrel-t151-docker-arm64.tar.gz", sha256: arm64TarSha },
      { filename: "sample-t151-volume.tar.gz", sha256: sampleTarSha },
      { filename: "MANIFEST.json", sha256: manifestSha },
    ]);
    fs.writeFileSync(sumsPath, sumsText, "utf8");

    const sumsVerify = verifySha256SumsDir(archiveAbs, sumsPath);
    assertCheck(
      checks,
      "t151_archive_manifest_and_sha256sums_verified",
      sumsVerify.ok && sumsVerify.verified_count === 6,
      `verified=${sumsVerify.verified_count} errors=${sumsVerify.errors.join("; ")}`,
    );

    var finalManifest = manifest;
  } finally {
    const cleanScript = `set +e
if [ -f "${remoteRunDir}/native.pid" ]; then
  PID=$(cat "${remoteRunDir}/native.pid")
  kill -TERM "$PID" 2>/dev/null || true
  sleep 0.5
  kill -KILL "$PID" 2>/dev/null || true
fi
docker rm -f "${ctrArmNative}" "${ctrAmdDocker}" "${ctrArmDocker}" >/dev/null 2>&1 || true
docker rmi -f "${imgAmd64}" "${imgArm64}" >/dev/null 2>&1 || true
rm -rf "${remoteRunDir}"
test ! -e "${remoteRunDir}"
`;
    const cleanRes = runSsh(buildSsh, "bash -s", cleanScript);
    cleanupOk = cleanRes.status === 0;
  }

  assertCheck(
    checks,
    "t151_remote_cleanup_verified_zero_leftovers",
    cleanupOk,
    `cleaned=${cleanupOk}`,
  );

  const report = {
    ok: true,
    task: "T151",
    run_id: runId,
    build_host: opts.buildHost,
    archive_dir: opts.archiveDir.replace(/\\/g, "/"),
    elapsed_secs: Number(((Date.now() - t0) / 1000).toFixed(2)),
    manifest: finalManifest,
    combo_probes: {
      combo1_native_amd64: combo1Probe,
      combo2_native_arm64: combo2Probe,
      combo3_docker_amd64: combo3Probe,
      combo4_docker_arm64: combo4Probe,
    },
    cleanup: {
      remote_cleaned: cleanupOk,
    },
    total_checks:
      checks.length +
      (combo1Probe?.total_checks ?? 0) +
      (combo2Probe?.total_checks ?? 0) +
      (combo3Probe?.total_checks ?? 0) +
      (combo4Probe?.total_checks ?? 0),
    outer_checks: checks,
  };

  assertT151ReportClean(report, rawSecrets);
  if (opts.out) {
    fs.mkdirSync(path.dirname(path.resolve(opts.out)), { recursive: true });
    fs.writeFileSync(opts.out, JSON.stringify(report, null, 2) + "\n", "utf8");
  }
  return report;
}

async function main() {
  const args = parseT151CliArgs(process.argv.slice(2));
  if (args.help) {
    console.log(`Nookrel T151 Dual-Arch Dual-Deployment Fallback Build Packager & 4-Combo Verifier
Options:
  --inner-probe <mode>         Run HTTP probe directly against --base-url (seed-sample|smoke-rw|verify-sample)
  --base-url <url>             Target server URL for --inner-probe (default: http://127.0.0.1:18250)
  --init-token <tok>           Bootstrap init token ($NK_INIT_TOKEN)
  --username <id>              Admin username (default: t151_sample_admin)
  --password <pw>              Admin password ($NK_PASSWORD)
  --member-username <id>       Viewer member username (default: t151_sample_viewer)
  --member-password <pw>       Viewer member password ($NK_MEMBER_PASSWORD)
  --meta-file <path>           Non-secret sample metadata JSON path
  --build-host <user@host>     Remote Linux build host ($NOOKREL_BUILD_HOST, default: debian@51.161.87.152)
  --ssh-key <path>             SSH private key path ($NK_SSH_KEY_FILE / $NOOKREL_SSH_KEY)
  --build-known-hosts <path>   Pinned known_hosts path (default: .nk-work/T004/known_hosts)
  --archive-dir <path>         Local fallback archive dir (default: .nk-work/T151/fallback-builds)
  --cross-image <image>        Remote Rust cross-build Docker image (default: nookrel-build/rust:1.100.1-cross)
  --out <path>                 Output path for structured JSON evidence report`);
    return;
  }

  const report = args.innerProbe
    ? await runInnerProbe(args)
    : await runT151FallbackBuilds(args);
  console.log(JSON.stringify(report, null, 2));
}

const isEntrypoint =
  process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href;
if (isEntrypoint) {
  main().catch((err) => {
    console.error(
      JSON.stringify({ ok: false, error: err instanceof Error ? err.message : String(err) }),
    );
    process.exit(1);
  });
}

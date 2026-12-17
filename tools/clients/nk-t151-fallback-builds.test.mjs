import assert from "node:assert/strict";
import crypto from "node:crypto";
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import test from "node:test";

import {
  MAX_DOCKER_IMAGE_BYTES,
  assertT151ReportClean,
  buildFallbackManifest,
  buildSha256SumsText,
  computeFileSha256,
  computeSha256Hex,
  detectSchemaMigrationVersion,
  extractLastJsonObject,
  parseElfHeader,
  parseT151CliArgs,
  runInnerProbe,
  verifySha256SumsDir,
} from "./nk-t151-fallback-builds.mjs";

const FETCH_BAD_PORTS = new Set([
  1719, 1720, 1723, 2049, 3659, 4045, 4190, 5060, 5061, 6000, 6566, 6665,
  6666, 6667, 6668, 6669, 6697, 10080,
]);

async function listenSafe(server) {
  for (let attempt = 0; attempt < 20; attempt += 1) {
    await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
    const addr = server.address();
    if (!FETCH_BAD_PORTS.has(addr.port)) {
      return `http://127.0.0.1:${addr.port}`;
    }
    await new Promise((resolve) => server.close(resolve));
  }
  throw new Error("Could not bind a fetch-safe ephemeral port");
}

function readBodyBytes(req) {
  return new Promise((resolve, reject) => {
    const chunks = [];
    req.on("data", (c) => chunks.push(c));
    req.on("end", () => resolve(Buffer.concat(chunks)));
    req.on("error", reject);
  });
}

function sendJson(res, status, obj, extraHeaders = {}) {
  res.writeHead(status, {
    "Content-Type": "application/json",
    "Cache-Control": "private, no-store, max-age=0",
    ...extraHeaders,
  });
  res.end(JSON.stringify(obj));
}

function makeSyntheticElf(machineCode) {
  const buf = Buffer.alloc(64);
  buf[0] = 0x7f;
  buf[1] = 0x45;
  buf[2] = 0x4c;
  buf[3] = 0x46;
  buf[4] = 0x02; // 64-bit
  buf[5] = 0x01; // little-endian
  buf.writeUInt16LE(machineCode, 18);
  return buf;
}

async function startMockT151Server() {
  const state = {
    initialized: false,
    users: new Map(),
    sessions: new Map(),
    projects: new Map(),
    members: new Map(),
    docs: new Map(),
    tables: new Map(),
    uploads: new Map(),
    files: new Map(),
    backups: [],
    seq: 1,
  };
  const nextUid = (prefix) => `${prefix}_${state.seq++}`;

  const server = http.createServer(async (req, res) => {
    const url = new URL(req.url, "http://127.0.0.1");
    const pathname = url.pathname;
    const method = req.method || "GET";
    const bodyBuf = await readBodyBytes(req);
    const bodyText = bodyBuf.toString("utf8");
    const parseJson = () => (bodyText.trim() ? JSON.parse(bodyText) : {});

    if (method === "GET" && pathname === "/health/live") {
      return sendJson(res, 200, { status: "live" });
    }
    if (method === "GET" && pathname === "/health/ready") {
      return sendJson(res, 200, { status: "ready", sqlite: "3.55.0", default_locale: "zh-CN" });
    }
    if (pathname.startsWith("/internal/")) {
      return sendJson(res, 404, { error: "not found" });
    }
    if (method === "GET" && pathname === "/projects/demo/tasks") {
      res.writeHead(200, {
        "Content-Type": "text/html; charset=utf-8",
        "Cache-Control": "no-cache",
      });
      return res.end("<!doctype html><div id='app'>Nookrel</div>");
    }

    const cookieHdr = req.headers.cookie || "";
    const sessMatch = cookieHdr.match(/nk_sess=([^;\s]+)/);
    const session = sessMatch ? state.sessions.get(sessMatch[1]) : null;

    if (method === "GET" && pathname === "/api/v1/auth/status") {
      return sendJson(res, 200, {
        initialized: state.initialized,
        csrf_token: session?.csrf || "",
      });
    }
    if (method === "POST" && pathname === "/api/v1/auth/setup") {
      const b = parseJson();
      state.initialized = true;
      const uid = nextUid("usr");
      state.users.set(b.admin_username, {
        user_uid: uid,
        username: b.admin_username,
        password: b.admin_password,
        role: "root_admin",
      });
      return sendJson(res, 201, {
        admin_user_uid: uid,
        recovery_credential_once: "RECOV-MOCK-SECRET-T151",
      });
    }
    if (method === "POST" && pathname === "/api/v1/auth/login") {
      const b = parseJson();
      const u = state.users.get(b.identifier);
      if (!u || u.password !== b.password) {
        return sendJson(res, 401, { ok: false });
      }
      const sid = crypto.randomBytes(8).toString("hex");
      const csrf = crypto.randomBytes(8).toString("hex");
      state.sessions.set(sid, { user_uid: u.user_uid, role: u.role, csrf });
      return sendJson(
        res,
        200,
        { ok: true, user_uid: u.user_uid, csrf_token: csrf },
        { "Set-Cookie": `nk_sess=${sid}; Path=/; HttpOnly` },
      );
    }
    if (!session) return sendJson(res, 401, { ok: false });

    if (method === "POST" && pathname === "/api/v1/auth/admin/users") {
      const b = parseJson();
      const uid = nextUid("usr");
      state.users.set(b.username, {
        user_uid: uid,
        username: b.username,
        password: b.password,
        role: b.team_role || "member",
      });
      return sendJson(res, 201, { user_uid: uid, username: b.username });
    }
    if (method === "POST" && pathname === "/api/v1/projects") {
      const b = parseJson();
      const puid = nextUid("prj");
      state.projects.set(puid, { project_uid: puid, name: b.name });
      state.members.set(puid, new Map([[session.user_uid, "project_admin"]]));
      return sendJson(res, 201, { project: { project_uid: puid, name: b.name } });
    }

    let m;
    if (method === "GET" && (m = pathname.match(/^\/api\/v1\/projects\/([^/]+)$/))) {
      const p = state.projects.get(m[1]);
      return p ? sendJson(res, 200, { project: p }) : sendJson(res, 404, { ok: false });
    }
    if (method === "POST" && (m = pathname.match(/^\/api\/v1\/projects\/([^/]+)\/members$/))) {
      const b = parseJson();
      state.members.get(m[1]).set(b.subject_uid, b.role);
      return sendJson(res, 200, { ok: true });
    }
    if (method === "POST" && (m = pathname.match(/^\/api\/v1\/projects\/([^/]+)\/tasks$/))) {
      if (state.members.get(m[1])?.get(session.user_uid) === "viewer") {
        return sendJson(res, 403, { ok: false, code: "FORBIDDEN" });
      }
      return sendJson(res, 201, { task: { task_uid: nextUid("tsk") } });
    }
    if (method === "POST" && (m = pathname.match(/^\/api\/v1\/projects\/([^/]+)\/docs$/))) {
      const b = parseJson();
      const docUid = nextUid("doc");
      const plainText = (b.blocks || [])
        .map((blk) => (blk.content || []).map((c) => c.text || "").join(""))
        .join("\n");
      const doc = { doc_uid: docUid, project_uid: m[1], title: b.title, plain_text: plainText };
      state.docs.set(docUid, doc);
      return sendJson(res, 201, { ok: true, document: doc });
    }
    if (method === "GET" && (m = pathname.match(/^\/api\/v1\/docs\/([^/]+)$/))) {
      const doc = state.docs.get(m[1]);
      return doc ? sendJson(res, 200, { ok: true, document: doc }) : sendJson(res, 404, { ok: false });
    }
    if (method === "POST" && (m = pathname.match(/^\/api\/v1\/projects\/([^/]+)\/tables$/))) {
      const tableUid = nextUid("tbl");
      const fieldUid = nextUid("fld");
      state.tables.set(tableUid, { table_uid: tableUid, records: [] });
      return sendJson(res, 201, {
        table: { table_uid: tableUid, fields: [{ field_uid: fieldUid, is_primary: true }] },
      });
    }
    if (
      method === "POST" &&
      (m = pathname.match(/^\/api\/v1\/projects\/([^/]+)\/tables\/([^/]+)\/records$/))
    ) {
      const b = parseJson();
      const rec = { record_uid: nextUid("rec"), values: b.values || {} };
      state.tables.get(m[2]).records.push(rec);
      return sendJson(res, 201, { record: rec });
    }
    if (
      method === "GET" &&
      (m = pathname.match(/^\/api\/v1\/projects\/([^/]+)\/tables\/([^/]+)\/records$/))
    ) {
      return sendJson(res, 200, { records: state.tables.get(m[2]).records });
    }
    if (method === "POST" && (m = pathname.match(/^\/api\/v1\/projects\/([^/]+)\/uploads$/))) {
      const b = parseJson();
      const suid = nextUid("ups");
      state.uploads.set(suid, { file_name: b.file_name, bytes: Buffer.alloc(0) });
      return sendJson(res, 201, { session_uid: suid });
    }
    if (
      method === "PUT" &&
      (m = pathname.match(/^\/api\/v1\/projects\/([^/]+)\/uploads\/([^/]+)\/chunks\/\d+$/))
    ) {
      const up = state.uploads.get(m[2]);
      up.bytes = Buffer.concat([up.bytes, bodyBuf]);
      return sendJson(res, 200, { ok: true });
    }
    if (
      method === "POST" &&
      (m = pathname.match(/^\/api\/v1\/projects\/([^/]+)\/uploads\/([^/]+)\/complete$/))
    ) {
      const up = state.uploads.get(m[2]);
      const fileUid = nextUid("fil");
      state.files.set(fileUid, { file_uid: fileUid, name: up.file_name, bytes: up.bytes });
      return sendJson(res, 200, { file_uid: fileUid });
    }
    if (
      method === "GET" &&
      (m = pathname.match(/^\/api\/v1\/projects\/([^/]+)\/files\/([^/]+)\/download$/))
    ) {
      const f = state.files.get(m[2]);
      res.writeHead(200, { "Content-Type": "application/octet-stream" });
      return res.end(f.bytes);
    }
    if (method === "POST" && pathname === "/api/v1/admin/backups/run") {
      const pt = { backup_id: nextUid("bak"), kind: "full", status: "published", auth_generation: 1 };
      state.backups.push(pt);
      return sendJson(res, 201, { point: pt });
    }
    if (method === "GET" && pathname === "/api/v1/admin/backups") {
      return sendJson(res, 200, { points: state.backups });
    }
    if (method === "POST" && pathname === "/api/v1/admin/storage/migration-prepare") {
      return sendJson(res, 200, { ok: true, writes_frozen: true, checkpoint_busy: 0 });
    }
    return sendJson(res, 404, { ok: false, path: pathname });
  });

  const baseUrl = await listenSafe(server);
  return { baseUrl, close: () => new Promise((r) => server.close(r)) };
}

test("T151 ELF parser, schema detection, SHA256SUMS verifier, manifest validator & hygiene contract", () => {
  const cli = parseT151CliArgs([
    "--inner-probe",
    "verify-sample",
    "--archive-dir",
    ".nk-work/T151/fallback-builds",
    "--out",
    "out.json",
  ]);
  assert.equal(cli.innerProbe, "verify-sample");
  assert.equal(cli.archiveDir, ".nk-work/T151/fallback-builds");
  assert.equal(cli.out, "out.json");

  // Schema version detector reads real db.rs (>= V067)
  const schemaVer = detectSchemaMigrationVersion();
  assert.match(schemaVer, /^V\d{3,}$/);
  assert.ok(Number(schemaVer.slice(1)) >= 67);

  // ELF header parsing (amd64, arm64, non-ELF)
  const amd64Elf = parseElfHeader(makeSyntheticElf(0x003e));
  assert.equal(amd64Elf.valid, true);
  assert.equal(amd64Elf.class64, true);
  assert.equal(amd64Elf.arch, "amd64");

  const arm64Elf = parseElfHeader(makeSyntheticElf(0x00b7));
  assert.equal(arm64Elf.valid, true);
  assert.equal(arm64Elf.class64, true);
  assert.equal(arm64Elf.arch, "arm64");

  assert.equal(parseElfHeader(Buffer.from("not-an-elf-binary")).valid, false);
  assert.deepEqual(extractLastJsonObject('log\n{"ok":true}\n'), { ok: true });

  // SHA256SUMS generation & tamper detection
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "nk-t151-sums-"));
  try {
    const f1 = path.join(tmpDir, "a.bin");
    fs.writeFileSync(f1, Buffer.from("nookrel-t151-artifact-a"));
    const sha1 = computeFileSha256(f1);
    const sumsPath = path.join(tmpDir, "SHA256SUMS.txt");
    fs.writeFileSync(sumsPath, buildSha256SumsText([{ filename: "a.bin", sha256: sha1 }]));
    assert.equal(verifySha256SumsDir(tmpDir, sumsPath).ok, true);

    fs.writeFileSync(f1, Buffer.from("tampered!"));
    const tampered = verifySha256SumsDir(tmpDir, sumsPath);
    assert.equal(tampered.ok, false);
    assert.match(tampered.errors[0], /sha256 mismatch/);
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }

  // Manifest validation: valid passes, > 80 MiB or parity mismatch fails
  const h = "a".repeat(64);
  const validManifest = buildFallbackManifest({
    source_digest_sha256: h,
    schema_migration_version: schemaVer,
    combos: [
      { combo: "native-amd64", deployment: "native", sha256: h, boot_verified: true },
      { combo: "native-arm64", deployment: "native", sha256: h, boot_verified: true },
      {
        combo: "docker-amd64",
        deployment: "docker",
        sha256: h,
        size_bytes: 42 * 1024 * 1024,
        binary_parity_ok: true,
        boot_verified: true,
      },
      {
        combo: "docker-arm64",
        deployment: "docker",
        sha256: h,
        size_bytes: 43 * 1024 * 1024,
        binary_parity_ok: true,
        boot_verified: true,
      },
    ],
    sample_volume: { filename: "sample-t151-volume.tar.gz", sha256: h },
  });
  assert.equal(validManifest.combos.length, 4);

  assert.throws(
    () =>
      buildFallbackManifest({
        source_digest_sha256: h,
        combos: [
          { combo: "native-amd64", deployment: "native", sha256: h, boot_verified: true },
          { combo: "native-arm64", deployment: "native", sha256: h, boot_verified: true },
          {
            combo: "docker-amd64",
            deployment: "docker",
            sha256: h,
            size_bytes: MAX_DOCKER_IMAGE_BYTES + 1,
            binary_parity_ok: true,
            boot_verified: true,
          },
          {
            combo: "docker-arm64",
            deployment: "docker",
            sha256: h,
            size_bytes: 40 * 1024 * 1024,
            binary_parity_ok: true,
            boot_verified: true,
          },
        ],
        sample_volume: { sha256: h },
      }),
    /exceeds 80 MiB/,
  );

  // Report hygiene
  const syntheticPem = ["-----BEGIN", "PRIVATE", "KEY-----"].join(" ");
  const syntheticWinPath = ["C:", "Users", "alice", "key.pem"].join("\\");
  assert.deepEqual(assertT151ReportClean({ ok: true, sha: h }, ["TopSecret!123"]), { clean: true });
  assert.throws(
    () => assertT151ReportClean({ leak: "TopSecret!123" }, ["TopSecret!123"]),
    /tracked_secret_leaked/,
  );
  assert.throws(() => assertT151ReportClean({ pem: syntheticPem }), /private_key_pem/);
  assert.throws(() => assertT151ReportClean({ p: syntheticWinPath }), /local_win_path/);
  assert.equal(computeSha256Hex(Buffer.from("abc")).length, 64);
});

test("T151 inner probes (seed-sample -> verify-sample -> smoke-rw) full HTTP roundtrip", async () => {
  const mock = await startMockT151Server();
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "nk-t151-probe-"));
  const metaFile = path.join(tmpDir, "sample-meta.json");
  const initToken = "t151-mock-init-token";
  const adminPw = "T151MockAdmin!999";
  const viewerPw = "T151MockViewer!111";

  try {
    const seeded = await runInnerProbe({
      innerProbe: "seed-sample",
      baseUrl: mock.baseUrl,
      initToken,
      username: "t151_sample_admin",
      password: adminPw,
      memberUsername: "t151_sample_viewer",
      memberPassword: viewerPw,
      metaFile,
    });
    assert.equal(seeded.ok, true);
    assert.ok(seeded.sample_meta.attachment.sha256.length === 64);

    const verified = await runInnerProbe({
      innerProbe: "verify-sample",
      baseUrl: mock.baseUrl,
      username: "t151_sample_admin",
      password: adminPw,
      memberUsername: "t151_sample_viewer",
      memberPassword: viewerPw,
      metaFile,
    });
    assert.equal(verified.ok, true);
    assert.equal(verified.attachment_sha256, seeded.sample_meta.attachment.sha256);

    const smoked = await runInnerProbe({
      innerProbe: "smoke-rw",
      baseUrl: mock.baseUrl,
      initToken,
      username: "t151_sample_admin",
      password: adminPw,
    });
    assert.equal(smoked.ok, true);
    assertT151ReportClean(verified, [initToken, adminPw, viewerPw]);
  } finally {
    await mock.close();
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
});

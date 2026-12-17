import assert from "node:assert/strict";
import crypto from "node:crypto";
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import test from "node:test";

import {
  assertT150ReportClean,
  compareMigrationSnapshot,
  computeSha256Hex,
  extractLastJsonObject,
  parseT150CliArgs,
  runInnerPhase,
} from "./nk-t150-volume-migration-drill.mjs";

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
  const body = JSON.stringify(obj);
  res.writeHead(status, {
    "Content-Type": "application/json",
    "Cache-Control": "private, no-store, max-age=0",
    ...extraHeaders,
  });
  res.end(body);
}

/**
 * Full in-memory mock Nookrel HTTP server implementing all T150 endpoints:
 * auth, users, projects, RBAC members, docs + leases + versions, tables + records,
 * workbooks + jobs, chunked file uploads + downloads, backups + restore status,
 * security audit, storage GC, and migration-prepare write freeze!
 */
async function startMockT150Server(orphanHash) {
  const state = {
    initialized: false,
    writesFrozen: false,
    authGeneration: 1,
    users: new Map(), // username -> { user_uid, username, password, role }
    sessions: new Map(), // cookie -> { user_uid, username, role, csrf }
    projects: new Map(),
    members: new Map(), // project_uid -> Map<user_uid, role>
    docs: new Map(), // doc_uid -> { doc_uid, project_uid, title, versions: [{ version_no, plain_text, blocks }], lease_token }
    tables: new Map(), // table_uid -> { table_uid, project_uid, primary_field_uid, records: [] }
    workbooks: new Map(),
    jobs: new Map(),
    uploads: new Map(),
    files: new Map(), // file_uid -> { file_uid, project_uid, name, bytes, sha256 }
    backups: new Map(),
    orphanPresent: true,
    auditLogs: [{ id: "aud-boot-1", action: "system.boot", outcome: "allowed" }],
    seq: 1,
  };

  const nextUid = (prefix) => `${prefix}_${state.seq++}`;

  const server = http.createServer(async (req, res) => {
    const url = new URL(req.url, "http://127.0.0.1");
    const pathname = url.pathname;
    const method = req.method || "GET";
    const bodyBuf = await readBodyBytes(req);
    const bodyText = bodyBuf.toString("utf8");
    const parseJson = () => {
      if (!bodyText.trim()) return {};
      return JSON.parse(bodyText);
    };

    const cookieHdr = req.headers.cookie || "";
    const sessMatch = cookieHdr.match(/nk_sess=([^;\s]+)/);
    const session = sessMatch ? state.sessions.get(sessMatch[1]) : null;

    // Enforce migration write freeze on business mutations (matching T150 backend gate)
    if (
      state.writesFrozen &&
      ["POST", "PUT", "PATCH", "DELETE"].includes(method) &&
      pathname.startsWith("/api/v1/") &&
      !pathname.startsWith("/api/v1/admin/storage/") &&
      !pathname.startsWith("/api/v1/auth/")
    ) {
      return sendJson(res, 503, {
        ok: false,
        code: "VOLUME_MIGRATION_IN_PROGRESS",
        detail: "writes frozen for volume migration",
      });
    }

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
      state.auditLogs.push({ id: nextUid("aud"), action: "auth.setup", outcome: "allowed" });
      return sendJson(res, 201, {
        admin_user_uid: uid,
        recovery_credential_once: "RECOV-ONE-TIME-SECRET-9999",
      });
    }

    if (method === "POST" && pathname === "/api/v1/auth/login") {
      const b = parseJson();
      const user = state.users.get(b.identifier);
      if (!user || user.password !== b.password) {
        return sendJson(res, 401, { ok: false, code: "UNAUTHORIZED" });
      }
      const sid = crypto.randomBytes(8).toString("hex");
      const csrf = crypto.randomBytes(8).toString("hex");
      state.sessions.set(sid, {
        user_uid: user.user_uid,
        username: user.username,
        role: user.role,
        csrf,
      });
      return sendJson(
        res,
        200,
        { ok: true, user_uid: user.user_uid, csrf_token: csrf },
        { "Set-Cookie": `nk_sess=${sid}; Path=/; HttpOnly` },
      );
    }

    if (!session) {
      return sendJson(res, 401, { ok: false, code: "UNAUTHORIZED" });
    }

    if (method === "POST" && pathname === "/api/v1/auth/admin/users") {
      const b = parseJson();
      const uid = nextUid("usr");
      state.users.set(b.username, {
        user_uid: uid,
        username: b.username,
        password: b.password,
        role: b.team_role || "member",
      });
      state.auditLogs.push({ id: nextUid("aud"), action: "admin.user_create", outcome: "allowed" });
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
      return p
        ? sendJson(res, 200, { project: p })
        : sendJson(res, 404, { ok: false, code: "NOT_FOUND" });
    }

    if (method === "POST" && (m = pathname.match(/^\/api\/v1\/projects\/([^/]+)\/members$/))) {
      const b = parseJson();
      state.members.get(m[1]).set(b.subject_uid, b.role);
      return sendJson(res, 200, { ok: true });
    }

    if (method === "GET" && (m = pathname.match(/^\/api\/v1\/projects\/([^/]+)\/members$/))) {
      const map = state.members.get(m[1]) || new Map();
      const members = Array.from(map.entries()).map(([subject_uid, role]) => ({
        subject_uid,
        role,
      }));
      return sendJson(res, 200, { members });
    }

    if (method === "POST" && (m = pathname.match(/^\/api\/v1\/projects\/([^/]+)\/tasks$/))) {
      const projRole = state.members.get(m[1])?.get(session.user_uid);
      if (projRole === "viewer") {
        return sendJson(res, 403, { ok: false, code: "FORBIDDEN" });
      }
      return sendJson(res, 201, { task: { task_uid: nextUid("tsk") } });
    }

    // Documents
    if (method === "POST" && (m = pathname.match(/^\/api\/v1\/projects\/([^/]+)\/docs$/))) {
      const b = parseJson();
      const docUid = nextUid("doc");
      const blockUid = nextUid("blk");
      const plainText = (b.blocks || [])
        .map((blk) => (blk.content || []).map((c) => c.text || "").join(""))
        .join("\n");
      state.docs.set(docUid, {
        doc_uid: docUid,
        project_uid: m[1],
        title: b.title,
        lease_token: null,
        versions: [{ version_no: 1, plain_text: plainText, blocks: [{ block_uid: blockUid }] }],
      });
      return sendJson(res, 201, {
        ok: true,
        document: { doc_uid: docUid, title: b.title, blocks: [{ block_uid: blockUid }] },
      });
    }

    if (method === "POST" && (m = pathname.match(/^\/api\/v1\/docs\/([^/]+)\/lease\/acquire$/))) {
      const doc = state.docs.get(m[1]);
      doc.lease_token = nextUid("lease");
      return sendJson(res, 200, { ok: true, lease: { lease_token: doc.lease_token } });
    }

    if (method === "POST" && (m = pathname.match(/^\/api\/v1\/docs\/([^/]+)\/lease\/release$/))) {
      const doc = state.docs.get(m[1]);
      doc.lease_token = null;
      return sendJson(res, 200, { ok: true });
    }

    if (method === "POST" && (m = pathname.match(/^\/api\/v1\/docs\/([^/]+)\/save$/))) {
      const doc = state.docs.get(m[1]);
      const b = parseJson();
      const nextVer = doc.versions.length + 1;
      const plainText = (b.blocks || [])
        .map((blk) => (blk.content || []).map((c) => c.text || "").join(""))
        .join("\n");
      doc.versions.push({ version_no: nextVer, plain_text: plainText, blocks: b.blocks });
      return sendJson(res, 200, { ok: true, receipt: { version_no: nextVer } });
    }

    if (method === "GET" && (m = pathname.match(/^\/api\/v1\/docs\/([^/]+)\/versions$/))) {
      const doc = state.docs.get(m[1]);
      return sendJson(res, 200, { ok: true, versions: doc.versions });
    }

    if (method === "GET" && (m = pathname.match(/^\/api\/v1\/docs\/([^/]+)\/versions\/(\d+)$/))) {
      const doc = state.docs.get(m[1]);
      const ver = doc.versions.find((v) => v.version_no === Number(m[2]));
      return sendJson(res, 200, {
        ok: true,
        replayed: { doc_uid: doc.doc_uid, version_no: ver.version_no, plain_text: ver.plain_text },
      });
    }

    // Tables & records
    if (method === "POST" && (m = pathname.match(/^\/api\/v1\/projects\/([^/]+)\/tables$/))) {
      const tableUid = nextUid("tbl");
      const fieldUid = nextUid("fld");
      state.tables.set(tableUid, {
        table_uid: tableUid,
        project_uid: m[1],
        primary_field_uid: fieldUid,
        records: [],
      });
      return sendJson(res, 201, {
        table: { table_uid: tableUid, fields: [{ field_uid: fieldUid, is_primary: true }] },
      });
    }

    if (
      method === "POST" &&
      (m = pathname.match(/^\/api\/v1\/projects\/([^/]+)\/tables\/([^/]+)\/records$/))
    ) {
      const b = parseJson();
      const tbl = state.tables.get(m[2]);
      const recUid = nextUid("rec");
      const rec = { record_uid: recUid, values: b.values || {} };
      tbl.records.push(rec);
      return sendJson(res, 201, { record: rec });
    }

    if (
      method === "GET" &&
      (m = pathname.match(/^\/api\/v1\/projects\/([^/]+)\/tables\/([^/]+)\/records$/))
    ) {
      const tbl = state.tables.get(m[2]);
      return sendJson(res, 200, { table_uid: tbl.table_uid, records: tbl.records });
    }

    // Workbooks & Jobs
    if (method === "POST" && (m = pathname.match(/^\/api\/v1\/projects\/([^/]+)\/workbooks$/))) {
      const wbUid = nextUid("wb");
      state.workbooks.set(wbUid, { workbook_uid: wbUid, project_uid: m[1] });
      return sendJson(res, 201, { workbook: { workbook_uid: wbUid } });
    }

    if (
      method === "POST" &&
      (m = pathname.match(/^\/api\/v1\/projects\/([^/]+)\/workbooks\/([^/]+)\/jobs$/))
    ) {
      const b = parseJson();
      const jobId = nextUid("job");
      const job = {
        job_id: jobId,
        workbook_uid: m[2],
        job_kind: b.job_kind,
        status: "succeeded",
        artifact_sha256: computeSha256Hex(Buffer.from(`pdf-${jobId}`)).toUpperCase(),
      };
      state.jobs.set(jobId, job);
      return sendJson(res, 202, { job });
    }

    if (
      method === "GET" &&
      (m = pathname.match(/^\/api\/v1\/projects\/([^/]+)\/workbooks\/([^/]+)\/jobs\/([^/]+)$/))
    ) {
      const job = state.jobs.get(m[3]);
      return sendJson(res, 200, { job });
    }

    // Files chunked upload + download
    if (method === "POST" && (m = pathname.match(/^\/api\/v1\/projects\/([^/]+)\/uploads$/))) {
      const b = parseJson();
      const suid = nextUid("ups");
      state.uploads.set(suid, { project_uid: m[1], file_name: b.file_name, bytes: Buffer.alloc(0) });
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
      state.files.set(fileUid, {
        file_uid: fileUid,
        project_uid: up.project_uid,
        name: up.file_name,
        bytes: up.bytes,
        sha256: computeSha256Hex(up.bytes),
      });
      return sendJson(res, 200, { file_uid: fileUid });
    }

    if (
      method === "GET" &&
      (m = pathname.match(/^\/api\/v1\/projects\/([^/]+)\/files\/([^/]+)\/download$/))
    ) {
      const f = state.files.get(m[2]);
      if (!f) return sendJson(res, 404, { ok: false });
      res.writeHead(200, { "Content-Type": "application/octet-stream" });
      return res.end(f.bytes);
    }

    // Backups, restore status, security audit
    if (method === "POST" && pathname === "/api/v1/admin/backups/run") {
      const backupId = nextUid("bak");
      const pt = {
        backup_id: backupId,
        kind: "full",
        status: "published",
        auth_generation: state.authGeneration,
      };
      state.backups.set(backupId, pt);
      return sendJson(res, 201, { point: pt });
    }

    if (method === "POST" && (m = pathname.match(/^\/api\/v1\/admin\/backups\/([^/]+)\/verify$/))) {
      return sendJson(res, 200, { report: { ok: true, backup_id: m[1] } });
    }

    if (method === "GET" && pathname === "/api/v1/admin/backups/restore/status") {
      return sendJson(res, 200, {
        quarantine_active: false,
        auth_generation: state.authGeneration,
      });
    }

    if (method === "GET" && pathname === "/api/v1/security/audit") {
      return sendJson(res, 200, { audit_logs: state.auditLogs });
    }

    // T150 Storage GC & Migration Prepare
    if (method === "POST" && pathname === "/api/v1/admin/storage/gc") {
      const b = parseJson();
      const deleted = state.orphanPresent ? [orphanHash] : [];
      if (!b.dry_run) {
        state.orphanPresent = false;
        state.auditLogs.push({ id: nextUid("aud"), action: "storage.object_gc", outcome: "allowed" });
      }
      return sendJson(res, 200, {
        ok: true,
        dry_run: Boolean(b.dry_run),
        scanned_blobs: state.files.size + deleted.length,
        protected_blobs: state.files.size,
        protected_by_category: {
          business_and_history: state.files.size,
          recycle_bin: 0,
          staging_uploads: 0,
          active_jobs: 0,
          backup_manifests: state.backups.size,
        },
        deleted_blobs: deleted,
        deleted_expired_staging: 0,
        reclaimed_bytes: deleted.length * 4096,
        skipped_errors: [],
      });
    }

    if (method === "POST" && pathname === "/api/v1/admin/storage/migration-prepare") {
      state.writesFrozen = true;
      state.auditLogs.push({
        id: nextUid("aud"),
        action: "storage.migration_prepared",
        outcome: "allowed",
      });
      return sendJson(res, 200, {
        ok: true,
        writes_frozen: true,
        paused_dispatches: 0,
        checkpoint_busy: 0,
        checkpoint_log_frames: 4,
        checkpoint_frames_moved: 4,
        auth_generation: state.authGeneration,
        prepared_at_ms: Date.now(),
      });
    }

    return sendJson(res, 404, { ok: false, path: pathname, method });
  });

  const baseUrl = await listenSafe(server);
  return {
    baseUrl,
    unfreeze: () => {
      state.writesFrozen = false;
    },
    close: () => new Promise((resolve) => server.close(resolve)),
  };
}

test("T150 CLI parser, JSON extractor, snapshot comparator, and report hygiene contract", () => {
  const parsed = parseT150CliArgs([
    "--inner-phase",
    "verify",
    "--base-url",
    "http://127.0.0.1:18200",
    "--state-file",
    "/tmp/state.json",
    "--orphan-blob-hash",
    "a".repeat(64),
    "--build-binary",
    "--out",
    "report.json",
  ]);
  assert.equal(parsed.innerPhase, "verify");
  assert.equal(parsed.baseUrl, "http://127.0.0.1:18200");
  assert.equal(parsed.stateFile, "/tmp/state.json");
  assert.equal(parsed.buildBinary, true);
  assert.equal(parsed.out, "report.json");

  const extracted = extractLastJsonObject('prefix log line\n{"ok":true,"n":42}\n');
  assert.deepEqual(extracted, { ok: true, n: 42 });

  // Hygiene check passes clean reports and blocks secrets, PEM, tokens, and Windows paths
  assert.deepEqual(assertT150ReportClean({ ok: true, task: "T150" }, ["SuperSecret!123"]), {
    clean: true,
  });
  assert.throws(
    () => assertT150ReportClean({ leaked: "SuperSecret!123" }, ["SuperSecret!123"]),
    /tracked_secret_leaked/,
  );
  const syntheticPem = ["-----BEGIN", "PRIVATE", "KEY-----"].join(" ");
  const syntheticWinPath = ["C:", "Users", "alice", "key.pem"].join("\\");
  assert.throws(
    () => assertT150ReportClean({ pem: syntheticPem }),
    /private_key_pem/,
  );
  assert.throws(
    () => assertT150ReportClean({ tok: "nka_rest_abcdef1234567890" }),
    /raw_token_leaked/,
  );
  assert.throws(
    () => assertT150ReportClean({ path: syntheticWinPath }),
    /local_win_path/,
  );

  // Snapshot parity comparator catches regressions cleanly
  const expected = {
    project_uid: "prj_1",
    doc_versions: [{ version_no: 1, expected_text: "hello v1" }],
    records: [{ record_uid: "rec_1", label: "Row1" }],
    job: { job_id: "job_1", status: "succeeded", artifact_sha256: "ABC" },
    attachments: [{ file_uid: "fil_1", name: "a.bin", size_bytes: 10, sha256: "a".repeat(64) }],
    auth_generation: 2,
    audit_count: 3,
    audit_anchor_ids: ["aud_1"],
  };
  const goodActual = {
    project_uid: "prj_1",
    viewer_role: "viewer",
    viewer_read_allowed: true,
    viewer_write_denied_403: true,
    doc_versions: [{ version_no: 1, plain_text: "hello v1 ok" }],
    records: [{ record_uid: "rec_1", values: { f1: "Row1" } }],
    job: { job_id: "job_1", status: "succeeded", artifact_sha256: "ABC" },
    attachments: [{ file_uid: "fil_1", name: "a.bin", size_bytes: 10, sha256: "a".repeat(64) }],
    auth_generation: 2,
    audit_count: 4,
    audit_anchor_ids: ["aud_1", "aud_2"],
  };
  assert.equal(compareMigrationSnapshot(expected, goodActual).ok, true);

  const badActual = {
    ...goodActual,
    viewer_write_denied_403: false,
    attachments: [{ file_uid: "fil_1", name: "a.bin", size_bytes: 10, sha256: "b".repeat(64) }],
    auth_generation: 1,
  };
  const badRes = compareMigrationSnapshot(expected, badActual);
  assert.equal(badRes.ok, false);
  assert.equal(badRes.diffs.length, 3);
});

test("T150 inner HTTP phases (seed -> gc -> prepare/503 -> verify -> write-container -> verify) roundtrip", async () => {
  const orphanHash = "e".repeat(64);
  const mock = await startMockT150Server(orphanHash);
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "nk-t150-test-"));
  const stateFile = path.join(tmpDir, "state.json");
  const initToken = "t150-mock-init-token-xyz";
  const adminPassword = "T150MockRoot!987654";
  const memberPassword = "T150MockView!123456";

  try {
    // 1. Phase A seed
    const seedRes = await runInnerPhase({
      innerPhase: "seed",
      baseUrl: mock.baseUrl,
      initToken,
      username: "t150_admin",
      password: adminPassword,
      memberUsername: "t150_viewer",
      memberPassword,
      stateFile,
    });
    assert.equal(seedRes.ok, true);
    assert.equal(seedRes.state.doc_versions.length, 2);
    assert.equal(seedRes.state.attachments.length, 2);

    // 2. Phase A GC (dry-run + execute)
    const gcRes = await runInnerPhase({
      innerPhase: "gc",
      baseUrl: mock.baseUrl,
      username: "t150_admin",
      password: adminPassword,
      stateFile,
      orphanBlobHash: orphanHash,
    });
    assert.equal(gcRes.ok, true);
    assert.deepEqual(gcRes.executed.deleted_blobs, [orphanHash]);

    // 3. Prepare + verify 503 write freeze
    const prepRes = await runInnerPhase({
      innerPhase: "prepare",
      baseUrl: mock.baseUrl,
      username: "t150_admin",
      password: adminPassword,
      stateFile,
    });
    assert.equal(prepRes.ok, true);
    assert.equal(prepRes.prepare.writes_frozen, true);

    // Simulate clean restart after migration (unfrozen on target)
    mock.unfreeze();

    // 4. Phase C verify (before container writes: 2 doc versions, 2 attachments)
    const verC = await runInnerPhase({
      innerPhase: "verify",
      baseUrl: mock.baseUrl,
      username: "t150_admin",
      password: adminPassword,
      memberUsername: "t150_viewer",
      memberPassword,
      stateFile,
    });
    assert.equal(verC.ok, true);
    assert.equal(verC.parity.verified_doc_versions, 2);
    assert.equal(verC.parity.verified_attachments, 2);

    // 5. Phase C live writes inside container (doc v3 + 3rd record + 3rd attachment)
    const writeC = await runInnerPhase({
      innerPhase: "write-container",
      baseUrl: mock.baseUrl,
      username: "t150_admin",
      password: adminPassword,
      stateFile,
    });
    assert.equal(writeC.ok, true);
    assert.equal(writeC.doc_version_added, 3);

    // 6. Phase D verify on migrated Native target (3 doc versions, 3 records, 3 attachments!)
    const verD = await runInnerPhase({
      innerPhase: "verify",
      baseUrl: mock.baseUrl,
      username: "t150_admin",
      password: adminPassword,
      memberUsername: "t150_viewer",
      memberPassword,
      stateFile,
    });
    assert.equal(verD.ok, true);
    assert.equal(verD.parity.verified_doc_versions, 3);
    assert.equal(verD.parity.verified_records, 3);
    assert.equal(verD.parity.verified_attachments, 3);
    assertT150ReportClean(verD, [initToken, adminPassword, memberPassword]);
  } finally {
    await mock.close();
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
});

import assert from "node:assert/strict";
import crypto from "node:crypto";
import http from "node:http";
import test from "node:test";
import {
  assertDrillReportClean,
  compareSha256Maps,
  parseDrillCliArgs,
  parseSha256SumOutput,
  runInnerHttpDrill,
} from "./nk-t148-ec20-backup-drill.mjs";

test("nk-t148-ec20-backup-drill parses CLI args, compares SHA-256 maps, and enforces report hygiene", () => {
  const parsed = parseDrillCliArgs([
    "--build-host",
    "debian@51.161.87.152",
    "--ec20-host",
    "debian@159.195.178.133",
    "--ec20-target-base",
    "/home/debian/nookrel-backup-test",
    "--ec20-known-hosts",
    ".nk-work/T148/known_hosts",
    "--out",
    ".nk-work/T148/evidence/t148-ec20-drill.json",
  ]);
  assert.equal(parsed.buildHost, "debian@51.161.87.152");
  assert.equal(parsed.ec20Host, "debian@159.195.178.133");
  assert.equal(parsed.ec20TargetBase, "/home/debian/nookrel-backup-test");
  assert.equal(parsed.ec20KnownHosts, ".nk-work/T148/known_hosts");
  assert.equal(parsed.out, ".nk-work/T148/evidence/t148-ec20-drill.json");

  const h1 = "a".repeat(64);
  const h2 = "b".repeat(64);
  const hBad = "c".repeat(64);
  const localMap = parseSha256SumOutput(`${h1}  ./points/bkp_1/manifest.json\n${h2}  ./blocks/0001.enc\n`);
  const remoteMatch = parseSha256SumOutput(`${h1}  ./points/bkp_1/manifest.json\n${h2}  ./blocks/0001.enc\n`);
  assert.equal(compareSha256Maps(localMap, remoteMatch).ok, true);

  const remoteCorrupt = parseSha256SumOutput(`${h1}  ./points/bkp_1/manifest.json\n${hBad}  ./blocks/0001.enc\n`);
  const corruptRes = compareSha256Maps(localMap, remoteCorrupt);
  assert.equal(corruptRes.ok, false);
  assert.equal(corruptRes.mismatched.length, 1);

  const remoteMissing = parseSha256SumOutput(`${h1}  ./points/bkp_1/manifest.json\n`);
  const missRes = compareSha256Maps(localMap, remoteMissing);
  assert.equal(missRes.ok, false);
  assert.deepEqual(missRes.missing_on_remote, ["blocks/0001.enc"]);

  assert.equal(assertDrillReportClean({ ok: true, id: "bkp_1" }, ["super-secret-pass-99"]).clean, true);
  assert.throws(
    () => assertDrillReportClean({ ok: true, leak: "super-secret-pass-99" }, ["super-secret-pass-99"]),
    /hygiene violation/,
  );
});

function startMockT148Server() {
  let initialized = false;
  let seq = 1;
  const users = new Map();
  const sessions = new Map();
  const projects = new Map();
  const tables = new Map();
  const uploads = new Map();
  const files = new Map();
  const points = [];
  const exportsMap = new Map();
  let config = {
    backup_dir: "/backups",
    replication_target_dir: "/replica",
    offline_export_dir: "/offline",
    retention_days: 30,
    full_interval_hours: 24,
    incremental_interval_mins: 30,
    require_replication: true,
    active_key_version: 1,
    updated_by_uid: "usr_root",
    updated_at_ms: Date.now(),
  };

  function getSession(req) {
    const cookie = String(req.headers.cookie || "");
    const m = cookie.match(/nookrel_session=([^;]+)/);
    return m ? sessions.get(m[1]) || null : null;
  }

  const server = http.createServer((req, res) => {
    const url = new URL(req.url || "/", "http://127.0.0.1");
    const sendJson = (status, body, extra = {}) => {
      res.writeHead(status, { "Content-Type": "application/json", ...extra });
      res.end(JSON.stringify(body));
    };

    const chunks = [];
    req.on("data", (c) => chunks.push(c));
    req.on("end", () => {
      const rawBuf = Buffer.concat(chunks);
      const raw = rawBuf.toString("utf8");
      const ct = String(req.headers["content-type"] || "");
      const body = ct.includes("application/json") && raw.trim() ? JSON.parse(raw) : {};

      if (url.pathname === "/api/v1/auth/status" && req.method === "GET") {
        const s = getSession(req);
        return sendJson(200, {
          initialized,
          authenticated: Boolean(s),
          csrf_token: s?.csrf || null,
        });
      }

      if (url.pathname === "/api/v1/auth/setup" && req.method === "POST") {
        initialized = true;
        const uid = `usr_root_${seq++}`;
        users.set(uid, { user_uid: uid, username: body.admin_username, password: body.admin_password });
        return sendJson(201, {
          admin_user_uid: uid,
          admin_username: body.admin_username,
          recovery_credential_once: `nkr_rec_${crypto.randomBytes(12).toString("hex")}`,
        });
      }

      if (url.pathname === "/api/v1/auth/login" && req.method === "POST") {
        const u = [...users.values()].find(
          (x) => x.username === body.identifier && x.password === body.password,
        );
        if (!u) return sendJson(401, { code: "INVALID_CREDENTIALS" });
        const sid = `sess_t148_${seq++}`;
        const csrf = `csrf_t148_${seq++}`;
        sessions.set(sid, { user_uid: u.user_uid, csrf });
        return sendJson(
          200,
          { session_uid: sid, csrf_token: csrf, user: { user_uid: u.user_uid } },
          { "Set-Cookie": `nookrel_session=${sid}; Path=/; HttpOnly` },
        );
      }

      if (url.pathname === "/api/v1/admin/backups/config") {
        if (req.method === "GET") return sendJson(200, config);
        if (req.method === "PUT") {
          config = { ...config, ...body, updated_at_ms: Date.now() };
          return sendJson(200, config);
        }
      }

      if (url.pathname === "/api/v1/projects" && req.method === "POST") {
        const puid = `prj_t148_${seq++}`;
        projects.set(puid, { project_uid: puid, name: body.name });
        return sendJson(201, { project: { project_uid: puid, name: body.name } });
      }

      if (url.pathname.match(/^\/api\/v1\/projects\/[^/]+\/tasks$/) && req.method === "POST") {
        return sendJson(201, { task: { task_uid: `tsk_t148_${seq++}`, title: body.title } });
      }

      if (url.pathname.match(/^\/api\/v1\/projects\/[^/]+\/tables$/) && req.method === "POST") {
        const tuid = `tbl_t148_${seq++}`;
        const fid = `fld_t148_${seq++}`;
        tables.set(tuid, { table_uid: tuid, fields: [{ field_uid: fid, name: "Title", is_primary: true }] });
        return sendJson(201, { table: tables.get(tuid) });
      }

      if (url.pathname.match(/^\/api\/v1\/projects\/[^/]+\/tables\/[^/]+\/records$/) && req.method === "POST") {
        return sendJson(201, { record: { record_uid: `rec_t148_${seq++}`, values: body.values || {} } });
      }

      if (url.pathname.match(/^\/api\/v1\/projects\/[^/]+\/uploads$/) && req.method === "POST") {
        const sid = `ups_t148_${seq++}`;
        uploads.set(sid, { session_uid: sid, name: body.file_name, bytes: Buffer.alloc(0) });
        return sendJson(201, { session_uid: sid });
      }

      const chunkMatch = url.pathname.match(/^\/api\/v1\/projects\/[^/]+\/uploads\/([^/]+)\/chunks\/\d+$/);
      if (chunkMatch && req.method === "PUT") {
        const u = uploads.get(decodeURIComponent(chunkMatch[1]));
        if (u) u.bytes = Buffer.concat([u.bytes, rawBuf]);
        return sendJson(200, { ok: true });
      }

      const compMatch = url.pathname.match(/^\/api\/v1\/projects\/[^/]+\/uploads\/([^/]+)\/complete$/);
      if (compMatch && req.method === "POST") {
        const u = uploads.get(decodeURIComponent(compMatch[1]));
        const fuid = `fil_t148_${seq++}`;
        files.set(fuid, { file_uid: fuid, name: u?.name || "f.txt", deleted: false });
        return sendJson(200, { file_uid: fuid, version_no: 1 });
      }

      if (url.pathname.match(/^\/api\/v1\/projects\/[^/]+\/files$/) && req.method === "GET") {
        return sendJson(200, { items: [...files.values()].filter((f) => !f.deleted) });
      }

      const delFileMatch = url.pathname.match(/^\/api\/v1\/projects\/[^/]+\/files\/([^/]+)\/delete$/);
      if (delFileMatch && req.method === "POST") {
        const f = files.get(decodeURIComponent(delFileMatch[1]));
        if (f) f.deleted = true;
        return sendJson(200, { ok: true });
      }

      if (url.pathname === "/api/v1/admin/backups" && req.method === "GET") {
        const published = points.filter((p) => p.status === "published");
        const failed = points.filter((p) => p.status === "failed");
        return sendJson(200, {
          points,
          chain_status: {
            healthy: published.length > 0,
            published_count: published.length,
            failed_count: failed.length,
            latest_published_id: published[published.length - 1]?.backup_id || null,
            latest_full_id: published.find((p) => p.kind === "full")?.backup_id || null,
            latest_published_at_ms: Date.now(),
            active_key_version: 1,
            retention_days: config.retention_days,
            replication_target_dir: config.replication_target_dir,
          },
          config,
        });
      }

      if (url.pathname === "/api/v1/admin/backups/run" && req.method === "POST") {
        const target = body.replication_target_dir || config.replication_target_dir;
        const kind = body.kind || "full";
        const bkpId = `bkp_mock_${seq++}`;
        const latestPub = [...points].reverse().find((p) => p.status === "published");
        const baseId = kind === "full" ? bkpId : latestPub?.baseline_id || bkpId;
        if (String(target).includes("unwritable") || String(target).includes("ro-fail")) {
          const failedPt = {
            backup_id: bkpId,
            kind,
            status: "failed",
            baseline_id: baseId,
            parent_id: kind === "incremental" ? latestPub?.backup_id || null : null,
            format_version: "nookrel-backup-chain/1",
            key_version: 1,
            commit_seq: seq,
            db_data_version: seq,
            sqlite_version: "3.50.0",
            auth_generation: 1,
            object_count: 0,
            changed_block_count: 0,
            tombstone_count: 0,
            compressed_bytes: 0,
            manifest_sha256: "",
            replication_target: target,
            replication_verified: false,
            missing_objects: [],
            error_message: "replication target unwritable",
            local_path: `/backups/${bkpId}`,
            created_by_uid: "usr_root",
            started_at_ms: Date.now(),
            finished_at_ms: Date.now(),
            expires_at_ms: Date.now() + 86400000,
            elapsed_ms: 5,
          };
          points.push(failedPt);
          return sendJson(500, { code: "BACKUP_REPLICATION_FAILED", point: failedPt });
        }
        const pt = {
          backup_id: bkpId,
          kind,
          status: "published",
          baseline_id: baseId,
          parent_id: kind === "incremental" ? latestPub?.backup_id || null : null,
          format_version: "nookrel-backup-chain/1",
          key_version: 1,
          commit_seq: seq,
          db_data_version: seq,
          sqlite_version: "3.50.0",
          auth_generation: 1,
          object_count: 6,
          changed_block_count: kind === "full" ? 4 : 2,
          tombstone_count: kind === "incremental" ? 1 : 0,
          compressed_bytes: 2048,
          manifest_sha256: crypto.createHash("sha256").update(bkpId).digest("hex"),
          replication_target: target,
          replication_verified: true,
          missing_objects: [],
          error_message: "",
          local_path: `/backups/${bkpId}`,
          created_by_uid: "usr_root",
          started_at_ms: Date.now(),
          finished_at_ms: Date.now(),
          expires_at_ms: Date.now() + 30 * 86400000,
          elapsed_ms: 25,
        };
        points.push(pt);
        return sendJson(201, pt);
      }

      const verMatch = url.pathname.match(/^\/api\/v1\/admin\/backups\/([^/]+)\/verify$/);
      if (verMatch && req.method === "POST") {
        const bid = decodeURIComponent(verMatch[1]);
        const pt = points.find((p) => p.backup_id === bid);
        if (!pt) return sendJson(404, { code: "NOT_FOUND" });
        const chainIds = pt.parent_id ? [pt.baseline_id, pt.backup_id] : [pt.backup_id];
        return sendJson(200, {
          ok: true,
          backup_id: bid,
          baseline_id: pt.baseline_id,
          chain_ids: chainIds,
          verified_blocks: 4,
          verified_blobs: 2,
          replication_verified: true,
          manifest_sha256: pt.manifest_sha256,
          reconstructed_db_sha256: "d".repeat(64),
          errors: [],
        });
      }

      const expMatch = url.pathname.match(/^\/api\/v1\/admin\/backups\/([^/]+)\/offline-export$/);
      if (expMatch && req.method === "POST") {
        const bid = decodeURIComponent(expMatch[1]);
        const pt = points.find((p) => p.backup_id === bid);
        const expId = `exp_mock_${seq++}`;
        const archSha = crypto.createHash("sha256").update(expId).digest("hex");
        const exp = {
          export_id: expId,
          backup_id: bid,
          baseline_id: pt?.baseline_id || bid,
          format_version: "nookrel-offline-backup/1",
          key_version: 1,
          archive_path: `/offline/${expId}.nkbak.zst.enc`,
          manifest_path: `/offline/${expId}.manifest.json`,
          archive_sha256: archSha,
          manifest_sha256: "e".repeat(64),
          archive_size_bytes: 4096,
          object_count: 6,
          manifest: {
            export_id: expId,
            backup_id: bid,
            format_version: "nookrel-offline-backup/1",
            key_material_embedded: false,
          },
          created_by_uid: "usr_root",
          created_at_ms: Date.now(),
        };
        exportsMap.set(expId, exp);
        return sendJson(201, exp);
      }

      if (url.pathname === "/api/v1/admin/backups/offline-verify" && req.method === "POST") {
        const exp = exportsMap.get(body.export_id);
        return sendJson(200, {
          ok: Boolean(exp),
          export_id: body.export_id || "",
          backup_id: exp?.backup_id || "",
          format_version: "nookrel-offline-backup/1",
          key_version: 1,
          archive_sha256: exp?.archive_sha256 || "",
          db_replica_sha256: "d".repeat(64),
          verified_blobs: 2,
          object_count: 6,
          key_material_embedded: false,
          errors: [],
        });
      }

      sendJson(404, { code: "NOT_FOUND", path: url.pathname });
    });
  });

  const FETCH_BAD_PORTS = new Set([1719, 1720, 1723, 2049, 3659, 4045, 4190, 5060, 5061, 6000, 6566, 6665, 6666, 6667, 6668, 6669, 6697, 10080]);
  return new Promise((resolve) => {
    const tryListen = () => {
      server.listen(0, "127.0.0.1", () => {
        const addr = server.address();
        if (FETCH_BAD_PORTS.has(addr.port)) {
          server.close(() => tryListen());
          return;
        }
        resolve({ server, baseUrl: `http://127.0.0.1:${addr.port}` });
      });
    };
    tryListen();
  });
}

test("nk-t148-ec20-backup-drill inner HTTP drill runs full+concurrent R/W+delete, incremental, replication failure rejection & offline export/verify", async () => {
  const env = await startMockT148Server();
  const mockInitToken = "t148-mock-init-token-999";
  const mockPass = "T148MockAdminPass!99";
  try {
    const report = await runInnerHttpDrill({
      baseUrl: env.baseUrl,
      initToken: mockInitToken,
      username: "t148_admin",
      password: mockPass,
      replicaDir: "/replica",
      offlineDir: "/offline",
      failReplicaDir: "/ro-fail/unwritable-replica",
    });
    assert.equal(report.ok, true);
    assert.ok(report.total_checks >= 14, `expected >=14 checks, got ${report.total_checks}`);
    assert.equal(report.full_backup.status, "published");
    assert.equal(report.incremental_backup.status, "published");
    assert.equal(report.incremental_backup.baseline_id, report.full_backup.backup_id);
    assert.equal(report.offline_export.key_material_embedded, false);
    const serialized = JSON.stringify(report);
    assert.equal(serialized.includes(mockInitToken), false);
    assert.equal(serialized.includes(mockPass), false);
  } finally {
    await new Promise((r) => env.server.close(r));
  }
});

#!/usr/bin/env node
/**
 * Nookrel T150 Live Native Linux <-> Docker Single-Container Bidirectional
 * Whole-Volume Migration, Object GC & 5-Class Fault-Injection Drill.
 *
 * Modes:
 * 1. Default (Controller / Remote Orchestration on 51.161.87.152):
 *    - Connects via pinned SSH (`BatchMode=yes`, `StrictHostKeyChecking=yes`, `-o IPQoS=none`)
 *      to the remote Linux build/test host (`debian@51.161.87.152`).
 *    - Uses the EXACT SAME compiled Linux AMD64 `nookrel` binary (verified by SHA-256)
 *      as both a Native Linux process and a non-root read-only-root Docker single-container
 *      (`--read-only --user $(id -u):$(id -g) --cap-drop=ALL --security-opt no-new-privileges:true`).
 *    - Phase A (Native Linux `vol-native-a`):
 *      Bootstrap owner, seed member + RBAC (`viewer`), project, document (v1+v2 history),
 *      structured table + records, workbook + background job, 2 file attachments (record
 *      exact download SHA-256), published full backup, inject unreferenced orphan blob,
 *      run `POST /api/v1/admin/storage/gc` (dry-run + execute) and verify orphan reclaimed
 *      while all referenced attachments, history, and published backup remain 100% intact.
 *    - Phase B (5-Class Fault Injections & Safe Source Recovery):
 *      1. Double-start lock rejection (`VOLUME_LOCKED`) while Native is still running
 *         (+ second concurrent Native process rejected, primary Native keeps serving).
 *      2. Clean prepare (`POST /api/v1/admin/storage/migration-prepare`) + SIGTERM stop.
 *      3. `insufficient_space` -> rejected, source NOT retired.
 *      4. `wrong_volume_id` (foreign `.nookrel-volume.json`) -> rejected, source NOT retired.
 *      5. `copy_interrupted` -> rejected, source NOT retired.
 *      6. `cutover_failed` -> rejected, source NOT retired.
 *      7. Restart Native on `vol-native-a` -> verify 100% data, RBAC, versions, jobs,
 *         attachment SHA-256s, auth_generation & audit intact!
 *    - Phase C (Direction 1: Native Linux `vol-native-a` -> Docker Single-Container `vol-container-b`):
 *      Prepare & stop Native cleanly -> run `nookrel migrate-volume` (with pre-migration full
 *      backup & independent `state_dir` verification) -> assert restarting Native on retired
 *      `vol-native-a` is REJECTED (`VOLUME_RETIRED_MIGRATED`, zero dual-write!) -> start
 *      non-root read-only-root Docker container on `vol-container-b` -> assert second concurrent
 *      container on `vol-container-b` is REJECTED (exclusive lock!) -> verify 100% parity via
 *      HTTP -> perform live writes inside Docker container (doc v3 + new attachment SHA-256 +
 *      new structured record).
 *    - Phase D (Direction 2: Docker Single-Container `vol-container-b` -> Native Linux `vol-native-c`):
 *      Prepare & stop Docker cleanly -> run `nookrel migrate-volume` from `vol-container-b` to
 *      `vol-native-c` -> assert restarting Docker on retired `vol-container-b` is REJECTED
 *      (`VOLUME_RETIRED_MIGRATED`, zero dual-write!) -> start Native Linux `nookrel` on
 *      `vol-native-c` -> verify 100% parity of ALL permissions, doc v1+v2+v3, records, jobs,
 *      ALL attachment SHA-256s (old + new!), auth_generation & audit!
 *    - Cleanup in `finally`: stop any test process/container, remove temp docker image &
 *      temp run dir on `51.161.87.152`, verify zero remote leftovers, write structured JSON
 *      evidence to `--out <path>`.
 *
 * 2. Inner HTTP Phase (`--inner-phase <seed|gc|prepare|verify|write-container>`):
 *    - Executes a single HTTP drill phase against `--base-url`, persisting/reading non-secret
 *      verification state in `--state-file`.
 *    - Fully unit-testable locally against a mock HTTP server (`nk-t150-volume-migration-drill.test.mjs`).
 *
 * Zero hardcoded secrets or private keys.
 */

import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import process from "node:process";
import { spawnSync } from "node:child_process";
import { pathToFileURL } from "node:url";

export const VALID_INNER_PHASES = new Set([
  "seed",
  "gc",
  "prepare",
  "verify",
  "write-container",
]);

export function parseT150CliArgs(argv) {
  const args = {
    innerPhase: "",
    baseUrl: process.env.NK_BASE_URL || "http://127.0.0.1:18150",
    initToken: process.env.NK_INIT_TOKEN || process.env.NOOKREL_OWNER_INIT_TOKEN || "",
    username: process.env.NK_USERNAME || "t150_admin",
    password: process.env.NK_PASSWORD || "",
    memberUsername: process.env.NK_MEMBER_USERNAME || "t150_viewer",
    memberPassword: process.env.NK_MEMBER_PASSWORD || "",
    stateFile: process.env.NK_STATE_FILE || "",
    orphanBlobHash: process.env.NK_ORPHAN_BLOB_HASH || "",
    expectedMinDocVersions: 2,
    buildHost: process.env.NOOKREL_BUILD_HOST || "debian@51.161.87.152",
    sshKey: process.env.NK_SSH_KEY_FILE || process.env.NOOKREL_SSH_KEY || "",
    buildKnownHosts: process.env.NOOKREL_KNOWN_HOSTS || ".nk-work/T004/known_hosts",
    binaryPath:
      process.env.NK_REMOTE_BINARY_PATH ||
      "/home/debian/nookrel-build/cache/target/debug/nookrel",
    buildBinary: false,
    out: "",
    help: false,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const a = argv[i];
    if (a === "--help" || a === "-h") args.help = true;
    else if (a === "--build-binary") args.buildBinary = true;
    else if (a === "--inner-phase" && argv[i + 1]) args.innerPhase = argv[++i];
    else if (a === "--base-url" && argv[i + 1]) args.baseUrl = argv[++i];
    else if (a === "--init-token" && argv[i + 1]) args.initToken = argv[++i];
    else if (a === "--username" && argv[i + 1]) args.username = argv[++i];
    else if (a === "--password" && argv[i + 1]) args.password = argv[++i];
    else if (a === "--member-username" && argv[i + 1]) args.memberUsername = argv[++i];
    else if (a === "--member-password" && argv[i + 1]) args.memberPassword = argv[++i];
    else if (a === "--state-file" && argv[i + 1]) args.stateFile = argv[++i];
    else if (a === "--orphan-blob-hash" && argv[i + 1]) args.orphanBlobHash = argv[++i];
    else if (a === "--expected-min-doc-versions" && argv[i + 1]) {
      args.expectedMinDocVersions = Number(argv[++i]) || 2;
    } else if (a === "--build-host" && argv[i + 1]) args.buildHost = argv[++i];
    else if (a === "--ssh-key" && argv[i + 1]) args.sshKey = argv[++i];
    else if (a === "--build-known-hosts" && argv[i + 1]) args.buildKnownHosts = argv[++i];
    else if (a === "--binary-path" && argv[i + 1]) args.binaryPath = argv[++i];
    else if (a === "--out" && argv[i + 1]) args.out = argv[++i];
  }
  return args;
}

export function computeSha256Hex(buf) {
  return crypto.createHash("sha256").update(buf).digest("hex").toLowerCase();
}

/**
 * Verifies that serialized report output contains zero raw secrets, private keys,
 * agent/webhook tokens, or local Windows paths.
 */
export function assertT150ReportClean(report, rawSecrets = []) {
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
    throw new Error(`T150 drill report hygiene violation: ${violations.join(",")}`);
  }
  return { clean: true };
}

/**
 * Compares a post-migration verification snapshot against the expected state manifest.
 */
export function compareMigrationSnapshot(expected, actual) {
  const diffs = [];

  if (actual.project_uid !== expected.project_uid) {
    diffs.push(`project_uid mismatch: expected=${expected.project_uid} actual=${actual.project_uid}`);
  }
  if (actual.viewer_role !== "viewer") {
    diffs.push(`viewer RBAC role mismatch: expected=viewer actual=${actual.viewer_role}`);
  }
  if (!actual.viewer_read_allowed || !actual.viewer_write_denied_403) {
    diffs.push(
      `viewer RBAC enforcement mismatch: read=${actual.viewer_read_allowed} write_denied=${actual.viewer_write_denied_403}`,
    );
  }

  for (const expVer of expected.doc_versions || []) {
    const got = (actual.doc_versions || []).find((v) => v.version_no === expVer.version_no);
    if (!got) {
      diffs.push(`missing doc version v${expVer.version_no}`);
    } else if (!String(got.plain_text || "").includes(expVer.expected_text)) {
      diffs.push(
        `doc v${expVer.version_no} text mismatch: expected substring="${expVer.expected_text}" actual="${got.plain_text}"`,
      );
    }
  }

  for (const expRec of expected.records || []) {
    const got = (actual.records || []).find((r) => r.record_uid === expRec.record_uid);
    if (!got) {
      diffs.push(`missing structured record ${expRec.record_uid}`);
    } else if (expRec.label && !JSON.stringify(got.values || {}).includes(expRec.label)) {
      diffs.push(`record ${expRec.record_uid} value mismatch: expected="${expRec.label}"`);
    }
  }

  if (expected.job?.job_id) {
    if (actual.job?.job_id !== expected.job.job_id) {
      diffs.push(`job_id mismatch: expected=${expected.job.job_id} actual=${actual.job?.job_id}`);
    }
    if (expected.job.status && actual.job?.status !== expected.job.status) {
      diffs.push(`job status mismatch: expected=${expected.job.status} actual=${actual.job?.status}`);
    }
    if (
      expected.job.artifact_sha256 &&
      actual.job?.artifact_sha256 !== expected.job.artifact_sha256
    ) {
      diffs.push(
        `job artifact_sha256 mismatch: expected=${expected.job.artifact_sha256} actual=${actual.job?.artifact_sha256}`,
      );
    }
  }

  for (const expAtt of expected.attachments || []) {
    const got = (actual.attachments || []).find((a) => a.file_uid === expAtt.file_uid);
    if (!got) {
      diffs.push(`missing attachment ${expAtt.file_uid} (${expAtt.name})`);
    } else if (got.sha256 !== expAtt.sha256 || got.size_bytes !== expAtt.size_bytes) {
      diffs.push(
        `attachment ${expAtt.file_uid} SHA-256 mismatch: expected=${expAtt.sha256}(${expAtt.size_bytes}B) actual=${got.sha256}(${got.size_bytes}B)`,
      );
    }
  }

  if (
    typeof expected.auth_generation === "number" &&
    actual.auth_generation !== expected.auth_generation
  ) {
    diffs.push(
      `auth_generation mismatch: expected=${expected.auth_generation} actual=${actual.auth_generation}`,
    );
  }

  if (
    typeof expected.audit_count === "number" &&
    Number(actual.audit_count ?? 0) < expected.audit_count
  ) {
    diffs.push(`audit_count regressed: expected>=${expected.audit_count} actual=${actual.audit_count}`);
  }
  const actualAnchorSet = new Set(actual.audit_anchor_ids || []);
  for (const id of expected.audit_anchor_ids || []) {
    if (!actualAnchorSet.has(id)) {
      diffs.push(`missing baseline audit entry ${id}`);
    }
  }

  return {
    ok: diffs.length === 0,
    diffs,
    verified_doc_versions: (expected.doc_versions || []).length,
    verified_records: (expected.records || []).length,
    verified_attachments: (expected.attachments || []).length,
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
  const arrayBuf = await resp.arrayBuffer();
  const buf = Buffer.from(arrayBuf);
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
    userUid: loginRes.json?.user?.user_uid || loginRes.json?.user_uid || "",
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

async function uploadProjectFile(baseUrl, origin, session, projectUid, fileName, mime, contentBytes) {
  const initUp = await fetchWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/uploads`,
    {
      method: "POST",
      headers: session.writeHeaders,
      body: JSON.stringify({
        file_name: fileName,
        declared_mime: mime,
        total_size_bytes: contentBytes.length,
        chunk_size_bytes: Math.max(contentBytes.length, 1024 * 1024),
      }),
    },
  );
  const sessionUid = initUp.json?.session_uid || initUp.json?.session?.session_uid || "";
  if (!initUp.ok || !sessionUid) {
    throw new Error(`upload init failed: status=${initUp.status} body=${initUp.text}`);
  }
  const putResp = await fetch(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/uploads/${encodeURIComponent(sessionUid)}/chunks/0`,
    {
      method: "PUT",
      headers: {
        "Content-Type": "application/octet-stream",
        Origin: origin,
        Cookie: session.cookie,
        "X-CSRF-Token": session.csrf,
      },
      body: contentBytes,
    },
  );
  if (!putResp.ok) {
    throw new Error(`upload chunk failed: status=${putResp.status} body=${await putResp.text()}`);
  }
  const comp = await fetchWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/uploads/${encodeURIComponent(sessionUid)}/complete`,
    {
      method: "POST",
      headers: session.csrfOnlyHeaders,
    },
  );
  const fileUid = comp.json?.file_uid || comp.json?.file?.file_uid || "";
  if (!comp.ok || !fileUid) {
    throw new Error(`upload complete failed: status=${comp.status} body=${comp.text}`);
  }

  const dl = await fetchWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/files/${encodeURIComponent(fileUid)}/download`,
    { headers: session.readHeaders },
  );
  if (dl.status !== 200) {
    throw new Error(`download readback failed for ${fileUid}: status=${dl.status}`);
  }
  const downloadedSha256 = computeSha256Hex(dl.buf);
  const expectedSha256 = computeSha256Hex(contentBytes);
  if (downloadedSha256 !== expectedSha256) {
    throw new Error(`upload/download SHA-256 mismatch for ${fileName}: ${expectedSha256} vs ${downloadedSha256}`);
  }
  return {
    file_uid: fileUid,
    name: fileName,
    size_bytes: dl.buf.length,
    sha256: downloadedSha256,
  };
}

function readStateJson(stateFile) {
  if (!stateFile) {
    throw new Error("--state-file is required for this phase");
  }
  return JSON.parse(fs.readFileSync(stateFile, "utf8"));
}

function writeStateJson(stateFile, stateObj) {
  if (!stateFile) return;
  fs.mkdirSync(path.dirname(path.resolve(stateFile)), { recursive: true });
  fs.writeFileSync(stateFile, JSON.stringify(stateObj, null, 2) + "\n", "utf8");
}

function extractAuditIds(auditLogs) {
  return (auditLogs || [])
    .map((entry) => String(entry.id ?? entry.audit_id ?? entry.request_id ?? entry.action ?? ""))
    .filter(Boolean);
}

/**
 * Executes one of the T150 HTTP drill phases against a live (or mock) Nookrel server:
 * - `seed`: Bootstrap, seed RBAC member, project, doc v1+v2, table+records, workbook+job,
 *   2 attachments with exact SHA-256, published full backup, capture auth_generation & audit.
 * - `gc`: Run `POST /api/v1/admin/storage/gc` dry-run + execute, verify orphan blob deleted
 *   while all seeded attachments, doc history & backup remain intact.
 * - `prepare`: Call `POST /api/v1/admin/storage/migration-prepare` to freeze writes, pause
 *   agent dispatches, and run WAL TRUNCATE checkpoint before stopping the server.
 * - `verify`: Verify 100% parity (RBAC permissions, doc versions, table records, job state,
 *   all attachment SHA-256s, auth_generation, audit log preservation) against `--state-file`.
 * - `write-container`: Perform live writes inside the Docker container (doc v3, new attachment
 *   SHA-256, new structured record) and update `--state-file`.
 */
export async function runInnerPhase(opts) {
  const phase = String(opts.innerPhase || "").trim();
  if (!VALID_INNER_PHASES.has(phase)) {
    throw new Error(
      `Invalid --inner-phase '${phase}'. Expected one of: ${Array.from(VALID_INNER_PHASES).join(", ")}`,
    );
  }
  const startedAtMs = Date.now();
  const baseUrl = String(opts.baseUrl || "http://127.0.0.1:18150").replace(/\/+$/, "");
  const origin = new URL(baseUrl).origin;
  const checks = [];
  const rawSecrets = new Set();

  const initToken = opts.initToken || "";
  const adminUsername = opts.username || "t150_admin";
  const adminPassword = opts.password || "";
  const memberUsername = opts.memberUsername || "t150_viewer";
  const memberPassword = opts.memberPassword || "";
  if (initToken) rawSecrets.add(initToken);
  if (adminPassword) rawSecrets.add(adminPassword);
  if (memberPassword) rawSecrets.add(memberPassword);
  if (!adminPassword) {
    throw new Error("Missing admin password (--password or $NK_PASSWORD)");
  }

  if (phase === "seed") {
    const tag = crypto.randomUUID().slice(0, 6);
    if (!memberPassword) {
      throw new Error("Missing member password (--member-password or $NK_MEMBER_PASSWORD)");
    }

    const status0 = await fetchWithMeta(`${baseUrl}/api/v1/auth/status`);
    assertCheck(
      checks,
      "t150_seed_auth_status_200",
      status0.status === 200 && typeof status0.json?.initialized === "boolean",
      `status=${status0.status} initialized=${status0.json?.initialized}`,
    );

    if (status0.json?.initialized === false) {
      if (!initToken) {
        throw new Error("Server uninitialized; provide --init-token to bootstrap");
      }
      const setupRes = await fetchWithMeta(`${baseUrl}/api/v1/auth/setup`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Origin: origin },
        body: JSON.stringify({
          init_token: initToken,
          team_name: `Nookrel T150 Migration Drill ${tag}`,
          admin_username: adminUsername,
          admin_password: adminPassword,
          visitor_locale: "en",
        }),
      });
      if (setupRes.json?.recovery_credential_once) {
        rawSecrets.add(String(setupRes.json.recovery_credential_once));
      }
      assertCheck(
        checks,
        "t150_seed_bootstrap_201",
        setupRes.status === 201 && Boolean(setupRes.json?.admin_user_uid),
        `status=${setupRes.status}`,
      );
    }

    const admin = await loginSession(baseUrl, origin, adminUsername, adminPassword);
    assertCheck(checks, "t150_seed_admin_login_200", admin.ok, `status=${admin.status}`);

    // Create ordinary human member + project + RBAC viewer grant
    const memCreate = await fetchWithMeta(`${baseUrl}/api/v1/auth/admin/users`, {
      method: "POST",
      headers: admin.writeHeaders,
      body: JSON.stringify({
        username: memberUsername,
        password: memberPassword,
        team_role: "member",
        locale: "en",
      }),
    });
    const memberUid = memCreate.json?.user_uid || "";
    assertCheck(
      checks,
      "t150_seed_member_created_201",
      memCreate.status === 201 && Boolean(memberUid),
      `status=${memCreate.status} user_uid=${memberUid}`,
    );

    const projRes = await fetchWithMeta(`${baseUrl}/api/v1/projects`, {
      method: "POST",
      headers: admin.writeHeaders,
      body: JSON.stringify({
        name: `T150 Volume Migration Project ${tag}`,
        description: `Bidirectional Native <-> Container drill ${tag}`,
      }),
    });
    const projectUid = projRes.json?.project?.project_uid || projRes.json?.project_uid || "";
    assertCheck(
      checks,
      "t150_seed_project_201",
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
    assertCheck(checks, "t150_seed_rbac_viewer_granted", grantRes.ok, `status=${grantRes.status}`);

    // Verify viewer RBAC enforcement right on Native baseline
    const viewer = await loginSession(baseUrl, origin, memberUsername, memberPassword);
    assertCheck(checks, "t150_seed_viewer_login_200", viewer.ok, `status=${viewer.status}`);
    const viewerRead = await fetchWithMeta(
      `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}`,
      { headers: viewer.readHeaders },
    );
    const viewerWrite = await fetchWithMeta(
      `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/tasks`,
      {
        method: "POST",
        headers: viewer.writeHeaders,
        body: JSON.stringify({ title: "Viewer forbidden task" }),
      },
    );
    assertCheck(
      checks,
      "t150_seed_viewer_rbac_enforced",
      viewerRead.status === 200 && viewerWrite.status === 403,
      `read=${viewerRead.status} write=${viewerWrite.status}`,
    );

    // Seed Document v1 + v2 history
    const v1Text = `T150 Phase A Doc v1 baseline ${tag}`;
    const v2Text = `T150 Phase A Doc v2 audited revision ${tag}`;
    const docCreate = await fetchWithMeta(
      `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/docs`,
      {
        method: "POST",
        headers: admin.writeHeaders,
        body: JSON.stringify({
          title: `T150 Architecture Spec ${tag}`,
          blocks: [
            {
              block_type: "paragraph",
              attrs: {},
              content: [{ type: "text", text: v1Text }],
            },
          ],
        }),
      },
    );
    const docUid = docCreate.json?.document?.doc_uid || docCreate.json?.doc_uid || "";
    const firstBlockUid = docCreate.json?.document?.blocks?.[0]?.block_uid || undefined;
    assertCheck(
      checks,
      "t150_seed_doc_v1_created",
      (docCreate.status === 201 || docCreate.status === 200) && Boolean(docUid),
      `status=${docCreate.status} doc_uid=${docUid}`,
    );

    const leaseRes = await fetchWithMeta(
      `${baseUrl}/api/v1/docs/${encodeURIComponent(docUid)}/lease/acquire`,
      {
        method: "POST",
        headers: admin.writeHeaders,
        body: JSON.stringify({ ttl_ms: 120000 }),
      },
    );
    const leaseToken = leaseRes.json?.lease?.lease_token || "";
    assertCheck(
      checks,
      "t150_seed_doc_lease_acquired",
      leaseRes.ok && Boolean(leaseToken),
      `status=${leaseRes.status}`,
    );

    const saveV2 = await fetchWithMeta(
      `${baseUrl}/api/v1/docs/${encodeURIComponent(docUid)}/save`,
      {
        method: "POST",
        headers: admin.writeHeaders,
        body: JSON.stringify({
          lease_token: leaseToken,
          expected_version: 1,
          title: `T150 Architecture Spec ${tag}`,
          blocks: [
            {
              block_uid: firstBlockUid,
              block_type: "paragraph",
              attrs: {},
              content: [{ type: "text", text: v2Text }],
            },
          ],
          save_kind: "manual",
          snapshot_name: "t150-v2-baseline",
        }),
      },
    );
    assertCheck(
      checks,
      "t150_seed_doc_v2_saved",
      saveV2.ok && Number(saveV2.json?.receipt?.version_no ?? 0) === 2,
      `status=${saveV2.status} version=${saveV2.json?.receipt?.version_no}`,
    );

    await fetchWithMeta(`${baseUrl}/api/v1/docs/${encodeURIComponent(docUid)}/lease/release`, {
      method: "POST",
      headers: admin.writeHeaders,
      body: JSON.stringify({ lease_token: leaseToken }),
    });

    // Seed Structured Table + 2 records
    const tableRes = await fetchWithMeta(
      `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/tables`,
      {
        method: "POST",
        headers: admin.writeHeaders,
        body: JSON.stringify({
          name: `T150Ledger_${tag}`,
          description: "Structured table for bidirectional volume migration verification",
        }),
      },
    );
    const tableObj = tableRes.json?.table ?? tableRes.json;
    const tableUid = tableObj?.table_uid || "";
    const primaryFieldUid =
      (tableObj?.fields || tableRes.json?.fields || []).find((f) => f.is_primary)?.field_uid ||
      (tableObj?.fields || tableRes.json?.fields || [])[0]?.field_uid ||
      "";
    assertCheck(
      checks,
      "t150_seed_table_created",
      (tableRes.status === 201 || tableRes.status === 200) && Boolean(tableUid),
      `status=${tableRes.status} table=${tableUid}`,
    );

    const seededRecords = [];
    for (const label of [`NativeRow-A1-${tag}`, `NativeRow-A2-${tag}`]) {
      const recRes = await fetchWithMeta(
        `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}/records`,
        {
          method: "POST",
          headers: admin.writeHeaders,
          body: JSON.stringify({ values: primaryFieldUid ? { [primaryFieldUid]: label } : {} }),
        },
      );
      const recUid = recRes.json?.record?.record_uid || recRes.json?.record_uid || "";
      assertCheck(
        checks,
        `t150_seed_record_${seededRecords.length + 1}`,
        (recRes.status === 201 || recRes.status === 200) && Boolean(recUid),
        `status=${recRes.status} rec=${recUid}`,
      );
      seededRecords.push({ record_uid: recUid, label });
    }

    // Seed Workbook + Background Job (and wait briefly for completion or record durable state)
    const wbRes = await fetchWithMeta(
      `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/workbooks`,
      {
        method: "POST",
        headers: admin.writeHeaders,
        body: JSON.stringify({ name: `T150Workbook_${tag}` }),
      },
    );
    const wbUid = wbRes.json?.workbook?.workbook_uid || wbRes.json?.workbook_uid || "";
    assertCheck(
      checks,
      "t150_seed_workbook_created",
      (wbRes.status === 201 || wbRes.status === 200) && Boolean(wbUid),
      `status=${wbRes.status} wb=${wbUid}`,
    );

    const jobEnq = await fetchWithMeta(
      `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/workbooks/${encodeURIComponent(wbUid)}/jobs`,
      {
        method: "POST",
        headers: admin.writeHeaders,
        body: JSON.stringify({
          job_kind: "export_pdf",
          source_version: 1,
          locale: "en",
          idempotency_key: `t150-job-${tag}`,
        }),
      },
    );
    const jobId = jobEnq.json?.job?.job_id || jobEnq.json?.job_id || "";
    assertCheck(
      checks,
      "t150_seed_workbook_job_enqueued",
      (jobEnq.status === 202 || jobEnq.status === 201 || jobEnq.status === 200) && Boolean(jobId),
      `status=${jobEnq.status} job_id=${jobId}`,
    );

    let jobSnapshot = jobEnq.json?.job || { job_id: jobId, status: "queued" };
    for (let attempt = 0; attempt < 20; attempt += 1) {
      const poll = await fetchWithMeta(
        `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/workbooks/${encodeURIComponent(wbUid)}/jobs/${encodeURIComponent(jobId)}`,
        { headers: admin.readHeaders },
      );
      if (poll.ok && poll.json?.job) {
        jobSnapshot = poll.json.job;
        if (jobSnapshot.status === "succeeded" || jobSnapshot.status === "failed") {
          break;
        }
      }
      await new Promise((r) => setTimeout(r, 150));
    }
    assertCheck(
      checks,
      "t150_seed_workbook_job_recorded",
      Boolean(jobSnapshot?.job_id) && jobSnapshot?.status !== "failed",
      `job_id=${jobSnapshot?.job_id} status=${jobSnapshot?.status} artifact_sha256=${jobSnapshot?.artifact_sha256 || ""}`,
    );

    // Seed 2 file attachments (text + binary) & verify exact download SHA-256
    const attABytes = Buffer.from(
      `T150 Native Phase A text payload ${tag}\n${"N".repeat(24 * 1024)}\n`,
      "utf8",
    );
    const attBBytes = crypto.randomBytes(32 * 1024);
    const attA = await uploadProjectFile(
      baseUrl,
      origin,
      admin,
      projectUid,
      `t150-native-a-${tag}.txt`,
      "text/plain",
      attABytes,
    );
    const attB = await uploadProjectFile(
      baseUrl,
      origin,
      admin,
      projectUid,
      `t150-native-b-${tag}.bin`,
      "application/octet-stream",
      attBBytes,
    );
    assertCheck(
      checks,
      "t150_seed_attachments_sha256_recorded",
      Boolean(attA.sha256 && attB.sha256),
      `attA=${attA.file_uid}(${attA.sha256.slice(0, 12)}) attB=${attB.file_uid}(${attB.sha256.slice(0, 12)})`,
    );

    // Seed a published full backup
    const bakRes = await fetchWithMeta(`${baseUrl}/api/v1/admin/backups/run`, {
      method: "POST",
      headers: admin.writeHeaders,
      body: JSON.stringify({ kind: "full", require_replication: false }),
    });
    const bakPt = bakRes.json?.point ?? bakRes.json;
    const backupId = bakPt?.backup_id || "";
    assertCheck(
      checks,
      "t150_seed_published_backup_ok",
      (bakRes.status === 201 || bakRes.status === 200) &&
        Boolean(backupId) &&
        bakPt?.status === "published",
      `status=${bakRes.status} backup_id=${backupId} auth_generation=${bakPt?.auth_generation}`,
    );

    // Read restore status & security audit baseline
    const restStatus = await fetchWithMeta(`${baseUrl}/api/v1/admin/backups/restore/status`, {
      headers: admin.readHeaders,
    });
    const authGeneration = Number(
      restStatus.json?.auth_generation ?? bakPt?.auth_generation ?? 1,
    );
    const auditRes = await fetchWithMeta(`${baseUrl}/api/v1/security/audit`, {
      headers: admin.readHeaders,
    });
    const auditLogs = auditRes.json?.audit_logs || [];
    const auditAnchorIds = extractAuditIds(auditLogs).slice(0, 5);
    assertCheck(
      checks,
      "t150_seed_auth_generation_and_audit_captured",
      auditRes.status === 200 && authGeneration >= 1,
      `auth_generation=${authGeneration} audit_count=${auditLogs.length}`,
    );

    const stateObj = {
      tag,
      project_uid: projectUid,
      member_username: memberUsername,
      member_uid: memberUid,
      doc_uid: docUid,
      first_block_uid: firstBlockUid || null,
      doc_versions: [
        { version_no: 1, expected_text: v1Text },
        { version_no: 2, expected_text: v2Text },
      ],
      table_uid: tableUid,
      primary_field_uid: primaryFieldUid,
      records: seededRecords,
      workbook_uid: wbUid,
      job: {
        job_id: jobSnapshot.job_id,
        job_kind: jobSnapshot.job_kind || "export_pdf",
        status: jobSnapshot.status,
        artifact_sha256: jobSnapshot.artifact_sha256 || null,
      },
      attachments: [attA, attB],
      backup_id: backupId,
      auth_generation: authGeneration,
      audit_count: auditLogs.length,
      audit_anchor_ids: auditAnchorIds,
    };
    writeStateJson(opts.stateFile, stateObj);

    const report = {
      ok: true,
      phase: "seed",
      state: stateObj,
      elapsed_ms: Date.now() - startedAtMs,
      total_checks: checks.length,
      checks,
    };
    assertT150ReportClean(report, rawSecrets);
    return report;
  }

  if (phase === "gc") {
    const state = readStateJson(opts.stateFile);
    const admin = await loginSession(baseUrl, origin, adminUsername, adminPassword);
    assertCheck(checks, "t150_gc_admin_login_200", admin.ok, `status=${admin.status}`);

    // Dry-run GC first
    const dryRes = await fetchWithMeta(`${baseUrl}/api/v1/admin/storage/gc`, {
      method: "POST",
      headers: admin.writeHeaders,
      body: JSON.stringify({ dry_run: true, grace_period_ms: 0 }),
    });
    const dryReport = dryRes.json;
    const orphanHash = String(opts.orphanBlobHash || "").toLowerCase();
    assertCheck(
      checks,
      "t150_gc_dry_run_detects_orphan_protects_referenced",
      dryRes.status === 200 &&
        dryReport?.ok === true &&
        dryReport?.dry_run === true &&
        Number(dryReport?.protected_blobs ?? 0) >= state.attachments.length &&
        Array.isArray(dryReport?.deleted_blobs) &&
        dryReport.deleted_blobs.length >= 1 &&
        (!orphanHash || dryReport.deleted_blobs.includes(orphanHash)),
      `status=${dryRes.status} protected=${dryReport?.protected_blobs} candidates=${dryReport?.deleted_blobs?.length}`,
    );

    // Execute real GC
    const execRes = await fetchWithMeta(`${baseUrl}/api/v1/admin/storage/gc`, {
      method: "POST",
      headers: admin.writeHeaders,
      body: JSON.stringify({ dry_run: false, grace_period_ms: 0 }),
    });
    const execReport = execRes.json;
    assertCheck(
      checks,
      "t150_gc_execute_reclaims_orphan_only",
      execRes.status === 200 &&
        execReport?.ok === true &&
        execReport?.dry_run === false &&
        Number(execReport?.protected_blobs ?? 0) >= state.attachments.length &&
        Array.isArray(execReport?.deleted_blobs) &&
        execReport.deleted_blobs.length >= 1 &&
        (!orphanHash || execReport.deleted_blobs.includes(orphanHash)) &&
        Number(execReport?.reclaimed_bytes ?? 0) > 0,
      `status=${execRes.status} deleted=${execReport?.deleted_blobs?.length} reclaimed_bytes=${execReport?.reclaimed_bytes} protected=${execReport?.protected_blobs}`,
    );

    // Re-download ALL seeded attachments after GC -> must match SHA-256 100%!
    for (const att of state.attachments) {
      const dl = await fetchWithMeta(
        `${baseUrl}/api/v1/projects/${encodeURIComponent(state.project_uid)}/files/${encodeURIComponent(att.file_uid)}/download`,
        { headers: admin.readHeaders },
      );
      const gotSha = computeSha256Hex(dl.buf);
      assertCheck(
        checks,
        `t150_gc_post_check_attachment_${att.file_uid}`,
        dl.status === 200 && gotSha === att.sha256,
        `status=${dl.status} sha_match=${gotSha === att.sha256}`,
      );
    }

    // Verify published backup still verifies cleanly after GC!
    const verifyBak = await fetchWithMeta(
      `${baseUrl}/api/v1/admin/backups/${encodeURIComponent(state.backup_id)}/verify`,
      { method: "POST", headers: admin.csrfOnlyHeaders },
    );
    const bakReport = verifyBak.json?.report ?? verifyBak.json;
    assertCheck(
      checks,
      "t150_gc_post_check_backup_verify_ok",
      verifyBak.status === 200 && bakReport?.ok === true,
      `status=${verifyBak.status} ok=${bakReport?.ok}`,
    );

    const report = {
      ok: true,
      phase: "gc",
      dry_run: dryReport,
      executed: execReport,
      elapsed_ms: Date.now() - startedAtMs,
      total_checks: checks.length,
      checks,
    };
    assertT150ReportClean(report, rawSecrets);
    return report;
  }

  if (phase === "prepare") {
    const state = opts.stateFile && fs.existsSync(opts.stateFile) ? readStateJson(opts.stateFile) : null;
    const admin = await loginSession(baseUrl, origin, adminUsername, adminPassword);
    assertCheck(checks, "t150_prepare_admin_login_200", admin.ok, `status=${admin.status}`);

    const prepRes = await fetchWithMeta(`${baseUrl}/api/v1/admin/storage/migration-prepare`, {
      method: "POST",
      headers: admin.writeHeaders,
      body: JSON.stringify({ reason: "t150_volume_migration_drill" }),
    });
    const prep = prepRes.json;
    assertCheck(
      checks,
      "t150_migration_prepare_freeze_and_checkpoint_ok",
      prepRes.status === 200 &&
        prep?.ok === true &&
        prep?.writes_frozen === true &&
        Number(prep?.checkpoint_busy ?? -1) === 0,
      `status=${prepRes.status} frozen=${prep?.writes_frozen} busy=${prep?.checkpoint_busy} auth_gen=${prep?.auth_generation}`,
    );

    if (state?.project_uid) {
      const frozenWrite = await fetchWithMeta(
        `${baseUrl}/api/v1/projects/${encodeURIComponent(state.project_uid)}/tasks`,
        {
          method: "POST",
          headers: admin.writeHeaders,
          body: JSON.stringify({ title: "Must be blocked during migration freeze" }),
        },
      );
      assertCheck(
        checks,
        "t150_migration_prepare_blocks_subsequent_writes_503",
        frozenWrite.status === 503 &&
          frozenWrite.json?.code === "VOLUME_MIGRATION_IN_PROGRESS",
        `status=${frozenWrite.status} code=${frozenWrite.json?.code}`,
      );
    }

    const report = {
      ok: true,
      phase: "prepare",
      prepare: prep,
      elapsed_ms: Date.now() - startedAtMs,
      total_checks: checks.length,
      checks,
    };
    assertT150ReportClean(report, rawSecrets);
    return report;
  }

  if (phase === "write-container") {
    const state = readStateJson(opts.stateFile);
    const admin = await loginSession(baseUrl, origin, adminUsername, adminPassword);
    assertCheck(checks, "t150_write_container_admin_login_200", admin.ok, `status=${admin.status}`);

    const v3Text = `T150 Phase C Doc v3 written inside read-only Docker container ${state.tag}`;
    const leaseRes = await fetchWithMeta(
      `${baseUrl}/api/v1/docs/${encodeURIComponent(state.doc_uid)}/lease/acquire`,
      {
        method: "POST",
        headers: admin.writeHeaders,
        body: JSON.stringify({ ttl_ms: 120000 }),
      },
    );
    const leaseToken = leaseRes.json?.lease?.lease_token || "";
    assertCheck(
      checks,
      "t150_write_container_lease_acquired",
      leaseRes.ok && Boolean(leaseToken),
      `status=${leaseRes.status}`,
    );

    const saveV3 = await fetchWithMeta(
      `${baseUrl}/api/v1/docs/${encodeURIComponent(state.doc_uid)}/save`,
      {
        method: "POST",
        headers: admin.writeHeaders,
        body: JSON.stringify({
          lease_token: leaseToken,
          expected_version: 2,
          title: `T150 Architecture Spec ${state.tag}`,
          blocks: [
            {
              block_uid: state.first_block_uid || undefined,
              block_type: "paragraph",
              attrs: {},
              content: [{ type: "text", text: v3Text }],
            },
          ],
          save_kind: "manual",
          snapshot_name: "t150-v3-container",
        }),
      },
    );
    assertCheck(
      checks,
      "t150_write_container_doc_v3_saved",
      saveV3.ok && Number(saveV3.json?.receipt?.version_no ?? 0) === 3,
      `status=${saveV3.status} version=${saveV3.json?.receipt?.version_no}`,
    );
    await fetchWithMeta(
      `${baseUrl}/api/v1/docs/${encodeURIComponent(state.doc_uid)}/lease/release`,
      {
        method: "POST",
        headers: admin.writeHeaders,
        body: JSON.stringify({ lease_token: leaseToken }),
      },
    );

    const containerRecLabel = `ContainerRow-C1-${state.tag}`;
    const recC = await fetchWithMeta(
      `${baseUrl}/api/v1/projects/${encodeURIComponent(state.project_uid)}/tables/${encodeURIComponent(state.table_uid)}/records`,
      {
        method: "POST",
        headers: admin.writeHeaders,
        body: JSON.stringify({
          values: state.primary_field_uid ? { [state.primary_field_uid]: containerRecLabel } : {},
        }),
      },
    );
    const recCUid = recC.json?.record?.record_uid || recC.json?.record_uid || "";
    assertCheck(
      checks,
      "t150_write_container_record_created",
      (recC.status === 201 || recC.status === 200) && Boolean(recCUid),
      `status=${recC.status} rec=${recCUid}`,
    );

    const attCBytes = Buffer.concat([
      Buffer.from(`T150 Container Phase C attachment ${state.tag}\n`, "utf8"),
      crypto.randomBytes(28 * 1024),
    ]);
    const attC = await uploadProjectFile(
      baseUrl,
      origin,
      admin,
      state.project_uid,
      `t150-container-c-${state.tag}.bin`,
      "application/octet-stream",
      attCBytes,
    );
    assertCheck(
      checks,
      "t150_write_container_attachment_uploaded_and_verified",
      Boolean(attC.file_uid && attC.sha256),
      `attC=${attC.file_uid}(${attC.sha256.slice(0, 12)})`,
    );

    state.doc_versions.push({ version_no: 3, expected_text: v3Text });
    state.records.push({ record_uid: recCUid, label: containerRecLabel });
    state.attachments.push(attC);
    writeStateJson(opts.stateFile, state);

    const report = {
      ok: true,
      phase: "write-container",
      doc_version_added: 3,
      record_added: recCUid,
      attachment_added: attC,
      elapsed_ms: Date.now() - startedAtMs,
      total_checks: checks.length,
      checks,
    };
    assertT150ReportClean(report, rawSecrets);
    return report;
  }

  // phase === "verify"
  const state = readStateJson(opts.stateFile);
  if (!memberPassword) {
    throw new Error("Missing member password (--member-password or $NK_MEMBER_PASSWORD)");
  }
  const admin = await loginSession(baseUrl, origin, adminUsername, adminPassword);
  assertCheck(checks, "t150_verify_admin_login_200", admin.ok, `status=${admin.status}`);

  const viewer = await loginSession(baseUrl, origin, memberUsername, memberPassword);
  assertCheck(checks, "t150_verify_viewer_login_200", viewer.ok, `status=${viewer.status}`);

  // 1. Project & Member RBAC permissions
  const membersRes = await fetchWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(state.project_uid)}/members`,
    { headers: admin.readHeaders },
  );
  const memberRow = (membersRes.json?.members || []).find(
    (m) => m.subject_uid === state.member_uid || m.user_uid === state.member_uid,
  );
  const viewerRead = await fetchWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(state.project_uid)}`,
    { headers: viewer.readHeaders },
  );
  const viewerWrite = await fetchWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(state.project_uid)}/tasks`,
    {
      method: "POST",
      headers: viewer.writeHeaders,
      body: JSON.stringify({ title: "Post-migration viewer forbidden write" }),
    },
  );

  // 2. Document versions replay (v1, v2, [v3])
  const verListRes = await fetchWithMeta(
    `${baseUrl}/api/v1/docs/${encodeURIComponent(state.doc_uid)}/versions`,
    { headers: admin.readHeaders },
  );
  const actualDocVersions = [];
  for (const expVer of state.doc_versions) {
    const rep = await fetchWithMeta(
      `${baseUrl}/api/v1/docs/${encodeURIComponent(state.doc_uid)}/versions/${expVer.version_no}`,
      { headers: admin.readHeaders },
    );
    const replayed = rep.json?.replayed ?? rep.json;
    actualDocVersions.push({
      version_no: Number(replayed?.version_no ?? expVer.version_no),
      plain_text: replayed?.plain_text || "",
      status: rep.status,
    });
  }
  assertCheck(
    checks,
    "t150_verify_doc_versions_list_ok",
    verListRes.status === 200 &&
      (verListRes.json?.versions || []).length >= state.doc_versions.length,
    `status=${verListRes.status} count=${(verListRes.json?.versions || []).length}`,
  );

  // 3. Structured table records
  const recListRes = await fetchWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(state.project_uid)}/tables/${encodeURIComponent(state.table_uid)}/records`,
    { headers: admin.readHeaders },
  );
  const actualRecords = (recListRes.json?.records || []).map((r) => ({
    record_uid: r.record_uid,
    values: r.values,
  }));

  // 4. Workbook job state
  const jobRes = await fetchWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(state.project_uid)}/workbooks/${encodeURIComponent(state.workbook_uid)}/jobs/${encodeURIComponent(state.job.job_id)}`,
    { headers: admin.readHeaders },
  );
  const actualJob = jobRes.json?.job ?? null;

  // 5. All attachment downloads & exact SHA-256
  const actualAttachments = [];
  for (const att of state.attachments) {
    const dl = await fetchWithMeta(
      `${baseUrl}/api/v1/projects/${encodeURIComponent(state.project_uid)}/files/${encodeURIComponent(att.file_uid)}/download`,
      { headers: admin.readHeaders },
    );
    actualAttachments.push({
      file_uid: att.file_uid,
      name: att.name,
      status: dl.status,
      size_bytes: dl.buf.length,
      sha256: dl.status === 200 ? computeSha256Hex(dl.buf) : "",
    });
  }

  // 6. auth_generation & security audit preservation
  const restStatus = await fetchWithMeta(`${baseUrl}/api/v1/admin/backups/restore/status`, {
    headers: admin.readHeaders,
  });
  const auditRes = await fetchWithMeta(`${baseUrl}/api/v1/security/audit`, {
    headers: admin.readHeaders,
  });
  const actualAuditLogs = auditRes.json?.audit_logs || [];

  const actualSnapshot = {
    project_uid: viewerRead.json?.project?.project_uid || state.project_uid,
    viewer_role: memberRow?.role || "",
    viewer_read_allowed: viewerRead.status === 200,
    viewer_write_denied_403: viewerWrite.status === 403,
    doc_versions: actualDocVersions,
    records: actualRecords,
    job: actualJob
      ? {
          job_id: actualJob.job_id,
          job_kind: actualJob.job_kind,
          status: actualJob.status,
          artifact_sha256: actualJob.artifact_sha256 || null,
        }
      : null,
    attachments: actualAttachments,
    auth_generation: Number(restStatus.json?.auth_generation ?? 0),
    audit_count: actualAuditLogs.length,
    audit_anchor_ids: extractAuditIds(actualAuditLogs),
  };

  const parity = compareMigrationSnapshot(state, actualSnapshot);
  assertCheck(
    checks,
    "t150_verify_full_parity_match",
    parity.ok === true,
    parity.ok
      ? `docs=${parity.verified_doc_versions} records=${parity.verified_records} attachments=${parity.verified_attachments} auth_gen=${actualSnapshot.auth_generation} audits=${actualSnapshot.audit_count}`
      : `diffs=${parity.diffs.join("; ")}`,
  );

  const report = {
    ok: true,
    phase: "verify",
    parity,
    snapshot_summary: {
      project_uid: actualSnapshot.project_uid,
      viewer_role: actualSnapshot.viewer_role,
      doc_version_count: actualSnapshot.doc_versions.length,
      record_count: actualSnapshot.records.length,
      job_id: actualSnapshot.job?.job_id || null,
      job_status: actualSnapshot.job?.status || null,
      attachment_sha256s: actualSnapshot.attachments.map((a) => ({
        file_uid: a.file_uid,
        name: a.name,
        size_bytes: a.size_bytes,
        sha256: a.sha256,
      })),
      auth_generation: actualSnapshot.auth_generation,
      audit_count: actualSnapshot.audit_count,
    },
    elapsed_ms: Date.now() - startedAtMs,
    total_checks: checks.length,
    checks,
  };
  assertT150ReportClean(report, rawSecrets);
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
    maxBuffer: 128 * 1024 * 1024,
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
 * Orchestrates the complete T150 Bidirectional Native Linux <-> Docker Single-Container
 * Whole-Volume Migration & 5-Class Fault-Injection Live Drill on `51.161.87.152`.
 */
export async function runT150LiveDrill(opts) {
  if (!opts.sshKey) {
    throw new Error("Missing SSH key path: set NK_SSH_KEY_FILE or NOOKREL_SSH_KEY (or --ssh-key)");
  }
  const t0 = Date.now();
  const runId = `t150-${Date.now()}-${crypto.randomBytes(3).toString("hex")}`;
  const buildSsh = buildSshArgs(opts.sshKey, opts.buildKnownHosts, opts.buildHost);
  const remoteRunDir = `/home/debian/nookrel-build/run-${runId}`;
  const imageTag = `nookrel-t150-drill:${runId}`;
  const ctrPrimary = `ctr1-${runId}`;
  const ctrConcurrent = `ctr2-${runId}`;
  const ctrRetired = `ctr-retired-${runId}`;
  const nativePort = 18150 + (crypto.randomBytes(2).readUInt16BE(0) % 400);
  const initToken = `t150-init-${crypto.randomBytes(12).toString("hex")}`;
  const adminPassword = `T150Root!${crypto.randomBytes(8).toString("hex")}`;
  const memberPassword = `T150View!${crypto.randomBytes(8).toString("hex")}`;
  const orphanHash = crypto.randomBytes(32).toString("hex");
  const binPath = opts.binaryPath;

  const checks = [];
  const rawSecrets = new Set([initToken, adminPassword, memberPassword]);

  let nativeBinarySha256 = "";
  let containerBinarySha256 = "";
  let phaseAReport = null;
  let phaseAGcReport = null;
  let phaseBFaults = null;
  let phaseBRecovery = null;
  let phaseCMigration = null;
  let phaseCVerify = null;
  let phaseCWrite = null;
  let phaseDMigration = null;
  let phaseDVerify = null;
  let cleanupOk = false;

  const runNodeOnHostNet = (phaseArgs) => `docker run --rm --network host \\
  --user "$(id -u):$(id -g)" \\
  -e HOME=/tmp \\
  -e "NK_INIT_TOKEN=${initToken}" \\
  -e "NK_PASSWORD=${adminPassword}" \\
  -e "NK_MEMBER_PASSWORD=${memberPassword}" \\
  -v "${remoteRunDir}/drill":/drill \\
  nookrel-build/web:24.23.0-playwright \\
  node /drill/nk-t150-volume-migration-drill.mjs ${phaseArgs}`;

  const runNodeOnContainerNet = (ctrName, phaseArgs) => `docker run --rm --network "container:${ctrName}" \\
  --user "$(id -u):$(id -g)" \\
  -e HOME=/tmp \\
  -e "NK_INIT_TOKEN=${initToken}" \\
  -e "NK_PASSWORD=${adminPassword}" \\
  -e "NK_MEMBER_PASSWORD=${memberPassword}" \\
  -v "${remoteRunDir}/drill":/drill \\
  nookrel-build/web:24.23.0-playwright \\
  node /drill/nk-t150-volume-migration-drill.mjs ${phaseArgs}`;

  const startNativeBash = (dataDir, backupDir, logName) => `
NOOKREL_LISTEN_ADDR=127.0.0.1:${nativePort} \\
NOOKREL_DATA_DIR="${dataDir}" \\
NOOKREL_BACKUP_DIR="${backupDir}" \\
NOOKREL_MASTER_KEY_FILE="${remoteRunDir}/keys/master.key" \\
NOOKREL_BACKUP_KEY_FILE="${remoteRunDir}/backup_keys/backup.key" \\
NOOKREL_ALLOW_FIRST_INIT=1 \\
NOOKREL_ENV=test \\
NOOKREL_OWNER_INIT_TOKEN="${initToken}" \\
NOOKREL_EXTERNAL_URL="http://127.0.0.1:${nativePort}" \\
nohup "${binPath}" >"${remoteRunDir}/${logName}" 2>&1 </dev/null &
NATIVE_PID=$!
echo "$NATIVE_PID" > "${remoteRunDir}/native.pid"
READY=0
for i in $(seq 1 40); do
  if "${binPath}" --healthcheck "http://127.0.0.1:${nativePort}/health/ready" >/dev/null 2>&1; then
    READY=1
    break
  fi
  if ! kill -0 "$NATIVE_PID" 2>/dev/null; then
    cat "${remoteRunDir}/${logName}" >&2 || true
    exit 1
  fi
  sleep 0.25
done
if [ "$READY" -ne 1 ]; then
  cat "${remoteRunDir}/${logName}" >&2 || true
  exit 1
fi
`;

  const stopNativeBash = () => `
if [ -f "${remoteRunDir}/native.pid" ]; then
  PID=$(cat "${remoteRunDir}/native.pid")
  if kill -0 "$PID" 2>/dev/null; then
    kill -TERM "$PID"
    for i in $(seq 1 40); do
      if ! kill -0 "$PID" 2>/dev/null; then break; fi
      sleep 0.25
    done
    if kill -0 "$PID" 2>/dev/null; then
      kill -KILL "$PID" || true
      exit 1
    fi
  fi
  rm -f "${remoteRunDir}/native.pid"
fi
`;

  try {
    // ------------------------------------------------------------------
    // 0. Optional rebuild of nookrel binary on 51.161.87.152
    // ------------------------------------------------------------------
    if (opts.buildBinary) {
      const tarRust = spawnSync(
        "tar",
        ["-cf", "-", "-C", "app", "Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "crates"],
        { maxBuffer: 64 * 1024 * 1024 },
      );
      if (tarRust.status !== 0) {
        throw new Error(`tar app/ failed: ${tarRust.stderr?.toString()}`);
      }
      const upRust = runSsh(
        buildSsh,
        `rm -rf /home/debian/nookrel-build/src/${runId} && mkdir -p /home/debian/nookrel-build/src/${runId} && tar -xf - -C /home/debian/nookrel-build/src/${runId}`,
        tarRust.stdout,
      );
      if (upRust.status !== 0) throw new Error(`upload rust failed: ${upRust.stderr}`);
      const bld = runSsh(
        buildSsh,
        `docker run --rm --user "$(id -u):$(id -g)" --cpus 16 --memory 32g -v /home/debian/nookrel-build/src/${runId}:/work -v /home/debian/nookrel-build/cache:/cache -w /work -e CARGO_HOME=/cache/cargo -e CARGO_TARGET_DIR=/cache/target -e CARGO_BUILD_JOBS=8 nookrel-build/rust:1.100.1-slim-trixie sh -c 'nice -n 10 cargo build --bin nookrel --offline'`,
      );
      runSsh(buildSsh, `rm -rf /home/debian/nookrel-build/src/${runId}`);
      if (bld.status !== 0) throw new Error(`remote cargo build failed: ${bld.stderr}\n${bld.stdout}`);
    }

    // ------------------------------------------------------------------
    // 1. Setup: dirs, separate keys, verify native binary, build single-container image
    // ------------------------------------------------------------------
    const drillScriptBytes = fs.readFileSync(
      path.resolve("tools/clients/nk-t150-volume-migration-drill.mjs"),
    );
    const setupScript = `set -euo pipefail
rm -rf "${remoteRunDir}"
mkdir -p "${remoteRunDir}/keys" "${remoteRunDir}/backup_keys" \\
  "${remoteRunDir}/vol-native-a" "${remoteRunDir}/vol-container-b" "${remoteRunDir}/vol-native-c" \\
  "${remoteRunDir}/vol-fault-target" "${remoteRunDir}/vol-wrong-id" \\
  "${remoteRunDir}/backups-a" "${remoteRunDir}/backups-b" "${remoteRunDir}/backups-c" \\
  "${remoteRunDir}/drill" "${remoteRunDir}/docker"
head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \\n' > "${remoteRunDir}/keys/master.key"
head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \\n' > "${remoteRunDir}/backup_keys/backup.key"
chmod 600 "${remoteRunDir}/keys/master.key" "${remoteRunDir}/backup_keys/backup.key"
test -x "${binPath}"
NATIVE_VER=$("${binPath}" --version)
NATIVE_SHA=$(sha256sum "${binPath}" | awk '{print $1}')

# Pick cached Trixie slim base image (zero network dependency)
BASE_IMG="debian:trixie-slim"
if ! docker image inspect "$BASE_IMG" >/dev/null 2>&1; then
  BASE_IMG="nookrel-build/rust:1.100.1-slim-trixie"
fi
cp "${binPath}" "${remoteRunDir}/docker/nookrel"
cat > "${remoteRunDir}/docker/Dockerfile" <<EOF
FROM \${BASE_IMG}
COPY --chmod=0755 nookrel /usr/local/bin/nookrel
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/nookrel"]
EOF
docker build -q -t "${imageTag}" "${remoteRunDir}/docker" >/dev/null
CTR_SHA=$(docker run --rm --entrypoint /bin/sh "${imageTag}" -c 'sha256sum /usr/local/bin/nookrel | awk "{print \$1}"')
echo "native_version=$NATIVE_VER"
echo "native_sha=$NATIVE_SHA"
echo "container_sha=$CTR_SHA"
echo "base_image=$BASE_IMG"
`;
    const setupRes = runSsh(buildSsh, "bash -s", setupScript);
    if (setupRes.status !== 0) {
      throw new Error(`T150 remote setup failed:\nSTDOUT: ${setupRes.stdout}\nSTDERR: ${setupRes.stderr}`);
    }
    nativeBinarySha256 = (setupRes.stdout.match(/native_sha=([0-9a-f]{64})/i) || [])[1] || "";
    containerBinarySha256 = (setupRes.stdout.match(/container_sha=([0-9a-f]{64})/i) || [])[1] || "";
    assertCheck(
      checks,
      "t150_setup_same_linux_amd64_binary_native_and_container",
      Boolean(nativeBinarySha256) && nativeBinarySha256 === containerBinarySha256,
      `native_sha=${nativeBinarySha256.slice(0, 16)} container_sha=${containerBinarySha256.slice(0, 16)}`,
    );

    const upScript = runSsh(
      buildSsh,
      `cat > "${remoteRunDir}/drill/nk-t150-volume-migration-drill.mjs"`,
      drillScriptBytes,
    );
    if (upScript.status !== 0) {
      throw new Error(`upload drill script failed: ${upScript.stderr}`);
    }

    // ------------------------------------------------------------------
    // 2. Phase A: Start Native Linux on vol-native-a, seed data, inject orphan blob & run GC
    // ------------------------------------------------------------------
    const phaseASeedScript = `set -euo pipefail
${startNativeBash(`${remoteRunDir}/vol-native-a`, `${remoteRunDir}/backups-a`, "native-a.log")}
${runNodeOnHostNet(`--inner-phase seed --base-url http://127.0.0.1:${nativePort} --username t150_admin --member-username t150_viewer --state-file /drill/state.json`)}
`;
    const seedOut = runSsh(buildSsh, "bash -s", phaseASeedScript);
    if (seedOut.status !== 0) {
      throw new Error(`Phase A seed failed:\nSTDOUT: ${seedOut.stdout}\nSTDERR: ${seedOut.stderr}`);
    }
    phaseAReport = extractLastJsonObject(seedOut.stdout);
    assertCheck(
      checks,
      "t150_phase_a_native_seed_ok",
      phaseAReport?.ok === true && Number(phaseAReport?.total_checks ?? 0) >= 12,
      `checks=${phaseAReport?.total_checks} project=${phaseAReport?.state?.project_uid} attachments=${phaseAReport?.state?.attachments?.length}`,
    );

    const orphanSubA = orphanHash.slice(0, 2);
    const orphanSubB = orphanHash.slice(2, 4);
    const orphanPath = `${remoteRunDir}/vol-native-a/state/files_private/blobs/${orphanSubA}/${orphanSubB}/${orphanHash}`;
    const phaseAGcScript = `set -euo pipefail
mkdir -p "$(dirname "${orphanPath}")"
head -c 4096 /dev/urandom > "${orphanPath}"
touch -d "15 minutes ago" "${orphanPath}"
test -f "${orphanPath}"
${runNodeOnHostNet(`--inner-phase gc --base-url http://127.0.0.1:${nativePort} --username t150_admin --state-file /drill/state.json --orphan-blob-hash ${orphanHash}`)}
echo "===ORPHAN_AFTER==="
if [ -e "${orphanPath}" ]; then echo "orphan_exists=1"; else echo "orphan_exists=0"; fi
`;
    const gcOut = runSsh(buildSsh, "bash -s", phaseAGcScript);
    if (gcOut.status !== 0) {
      throw new Error(`Phase A GC failed:\nSTDOUT: ${gcOut.stdout}\nSTDERR: ${gcOut.stderr}`);
    }
    const [gcJsonPart, orphanAfterPart = ""] = gcOut.stdout.split("===ORPHAN_AFTER===");
    phaseAGcReport = extractLastJsonObject(gcJsonPart);
    const orphanExistsAfter = /orphan_exists=0/.test(orphanAfterPart) ? false : true;
    assertCheck(
      checks,
      "t150_phase_a_gc_reclaimed_orphan_and_preserved_all_referenced",
      phaseAGcReport?.ok === true && orphanExistsAfter === false,
      `orphan_exists_after=${orphanExistsAfter} deleted=${phaseAGcReport?.executed?.deleted_blobs?.length} protected=${phaseAGcReport?.executed?.protected_blobs}`,
    );

    // ------------------------------------------------------------------
    // 3. Phase B: 5-Class Fault Injections + Safe Source Recovery on Native
    // ------------------------------------------------------------------
    const phaseBScript = `set -euo pipefail
# Fault 1a: Live migrate-volume while Native is running -> MUST reject with VOLUME_LOCKED!
set +e
F1_OUT=$("${binPath}" migrate-volume \\
  --source-data-dir "${remoteRunDir}/vol-native-a" \\
  --target-data-dir "${remoteRunDir}/vol-fault-target" \\
  --backup-dir "${remoteRunDir}/backups-a" \\
  --backup-key-file "${remoteRunDir}/backup_keys/backup.key" 2>&1)
F1_RC=$?
# Fault 1b: Second concurrent Native process on vol-native-a -> MUST reject!
F1B_OUT=$(NOOKREL_LISTEN_ADDR=127.0.0.1:$((${nativePort}+1)) \\
  NOOKREL_DATA_DIR="${remoteRunDir}/vol-native-a" \\
  NOOKREL_BACKUP_DIR="${remoteRunDir}/backups-a" \\
  NOOKREL_MASTER_KEY_FILE="${remoteRunDir}/keys/master.key" \\
  NOOKREL_ENV=test "${binPath}" 2>&1)
F1B_RC=$?
set -e
# Verify original Native is STILL serving!
"${binPath}" --healthcheck "http://127.0.0.1:${nativePort}/health/ready" >/dev/null
STILL_SERVING=1

# Prepare & cleanly stop Native
${runNodeOnHostNet(`--inner-phase prepare --base-url http://127.0.0.1:${nativePort} --username t150_admin --state-file /drill/state.json`)} >/dev/null
${stopNativeBash()}

# Fault 2: insufficient_space
rm -rf "${remoteRunDir}/vol-fault-target" && mkdir -p "${remoteRunDir}/vol-fault-target"
set +e
F2_OUT=$("${binPath}" migrate-volume \\
  --source-data-dir "${remoteRunDir}/vol-native-a" \\
  --target-data-dir "${remoteRunDir}/vol-fault-target" \\
  --backup-dir "${remoteRunDir}/backups-a" \\
  --backup-key-file "${remoteRunDir}/backup_keys/backup.key" \\
  --fault-inject insufficient_space 2>&1)
F2_RC=$?
set -e

# Fault 3: wrong_volume_id (target has foreign .nookrel-volume.json)
cat > "${remoteRunDir}/vol-wrong-id/.nookrel-volume.json" <<'EOF'
{"schema_version":1,"instance_id":"foreign-volume-instance-id-999","environment":"test","initialized_at_rfc3339":"2026-01-01T00:00:00Z"}
EOF
set +e
F3_OUT=$("${binPath}" migrate-volume \\
  --source-data-dir "${remoteRunDir}/vol-native-a" \\
  --target-data-dir "${remoteRunDir}/vol-wrong-id" \\
  --backup-dir "${remoteRunDir}/backups-a" \\
  --backup-key-file "${remoteRunDir}/backup_keys/backup.key" 2>&1)
F3_RC=$?
set -e

# Fault 4: copy_interrupted
rm -rf "${remoteRunDir}/vol-fault-target" && mkdir -p "${remoteRunDir}/vol-fault-target"
set +e
F4_OUT=$("${binPath}" migrate-volume \\
  --source-data-dir "${remoteRunDir}/vol-native-a" \\
  --target-data-dir "${remoteRunDir}/vol-fault-target" \\
  --backup-dir "${remoteRunDir}/backups-a" \\
  --backup-key-file "${remoteRunDir}/backup_keys/backup.key" \\
  --fault-inject copy_interrupted 2>&1)
F4_RC=$?
set -e

# Fault 5: cutover_failed
rm -rf "${remoteRunDir}/vol-fault-target" && mkdir -p "${remoteRunDir}/vol-fault-target"
set +e
F5_OUT=$("${binPath}" migrate-volume \\
  --source-data-dir "${remoteRunDir}/vol-native-a" \\
  --target-data-dir "${remoteRunDir}/vol-fault-target" \\
  --backup-dir "${remoteRunDir}/backups-a" \\
  --backup-key-file "${remoteRunDir}/backup_keys/backup.key" \\
  --fault-inject cutover_failed 2>&1)
F5_RC=$?
set -e

RETIRED_EXISTS=0
if [ -e "${remoteRunDir}/vol-native-a/volume.retired" ]; then RETIRED_EXISTS=1; fi

# Restart Native source on vol-native-a -> MUST recover cleanly with 100% intact data!
${startNativeBash(`${remoteRunDir}/vol-native-a`, `${remoteRunDir}/backups-a`, "native-a-recover.log")}
echo "F1_RC=$F1_RC F1_LOCK=$(echo "$F1_OUT" | grep -c VOLUME_LOCKED || true)"
echo "F1B_RC=$F1B_RC STILL_SERVING=$STILL_SERVING"
echo "F2_RC=$F2_RC F2_CODE=$(echo "$F2_OUT" | grep -c INSUFFICIENT_SPACE || true)"
echo "F3_RC=$F3_RC F3_CODE=$(echo "$F3_OUT" | grep -c WRONG_VOLUME_ID || true)"
echo "F4_RC=$F4_RC F4_CODE=$(echo "$F4_OUT" | grep -c COPY_INTERRUPTED || true)"
echo "F5_RC=$F5_RC F5_CODE=$(echo "$F5_OUT" | grep -c CUTOVER_FAILED || true)"
echo "RETIRED_EXISTS=$RETIRED_EXISTS"
echo "===RECOVERY_VERIFY==="
${runNodeOnHostNet(`--inner-phase verify --base-url http://127.0.0.1:${nativePort} --username t150_admin --member-username t150_viewer --state-file /drill/state.json`)}
`;
    const phaseBOut = runSsh(buildSsh, "bash -s", phaseBScript);
    if (phaseBOut.status !== 0) {
      throw new Error(`Phase B fault injections failed:\nSTDOUT: ${phaseBOut.stdout}\nSTDERR: ${phaseBOut.stderr}`);
    }
    const [faultMeta, recoveryPart = ""] = phaseBOut.stdout.split("===RECOVERY_VERIFY===");
    const getNum = (re) => {
      const m = faultMeta.match(re);
      return m ? Number(m[1]) : -1;
    };
    phaseBFaults = {
      double_start_migrate_rc: getNum(/F1_RC=(\d+)/),
      double_start_volume_locked_hit: getNum(/F1_LOCK=(\d+)/) >= 1,
      double_start_second_native_rc: getNum(/F1B_RC=(\d+)/),
      primary_still_serving: getNum(/STILL_SERVING=(\d+)/) === 1,
      insufficient_space_rc: getNum(/F2_RC=(\d+)/),
      insufficient_space_code_hit: getNum(/F2_CODE=(\d+)/) >= 1,
      wrong_volume_id_rc: getNum(/F3_RC=(\d+)/),
      wrong_volume_id_code_hit: getNum(/F3_CODE=(\d+)/) >= 1,
      copy_interrupted_rc: getNum(/F4_RC=(\d+)/),
      copy_interrupted_code_hit: getNum(/F4_CODE=(\d+)/) >= 1,
      cutover_failed_rc: getNum(/F5_RC=(\d+)/),
      cutover_failed_code_hit: getNum(/F5_CODE=(\d+)/) >= 1,
      source_retired_after_faults: getNum(/RETIRED_EXISTS=(\d+)/) === 1,
    };
    phaseBRecovery = extractLastJsonObject(recoveryPart);

    assertCheck(
      checks,
      "t150_phase_b_all_5_faults_rejected_and_source_unretired",
      phaseBFaults.double_start_migrate_rc !== 0 &&
        phaseBFaults.double_start_volume_locked_hit &&
        phaseBFaults.double_start_second_native_rc !== 0 &&
        phaseBFaults.primary_still_serving &&
        phaseBFaults.insufficient_space_rc !== 0 &&
        phaseBFaults.insufficient_space_code_hit &&
        phaseBFaults.wrong_volume_id_rc !== 0 &&
        phaseBFaults.wrong_volume_id_code_hit &&
        phaseBFaults.copy_interrupted_rc !== 0 &&
        phaseBFaults.copy_interrupted_code_hit &&
        phaseBFaults.cutover_failed_rc !== 0 &&
        phaseBFaults.cutover_failed_code_hit &&
        phaseBFaults.source_retired_after_faults === false,
      JSON.stringify(phaseBFaults),
    );
    assertCheck(
      checks,
      "t150_phase_b_source_recovered_100pct_intact",
      phaseBRecovery?.ok === true && phaseBRecovery?.parity?.ok === true,
      `docs=${phaseBRecovery?.parity?.verified_doc_versions} attachments=${phaseBRecovery?.parity?.verified_attachments}`,
    );

    // ------------------------------------------------------------------
    // 4. Phase C (Direction 1): Native Linux (vol-native-a) -> Docker Single-Container (vol-container-b)
    // ------------------------------------------------------------------
    const phaseCMigrateScript = `set -euo pipefail
${runNodeOnHostNet(`--inner-phase prepare --base-url http://127.0.0.1:${nativePort} --username t150_admin --state-file /drill/state.json`)} >/dev/null
${stopNativeBash()}

# Run real migrate-volume: vol-native-a -> vol-container-b (with explicit state_dir migration!)
MIG1_OUT=$("${binPath}" migrate-volume \\
  --source-data-dir "${remoteRunDir}/vol-native-a" \\
  --target-data-dir "${remoteRunDir}/vol-container-b" \\
  --source-state-dir "${remoteRunDir}/vol-native-a/state" \\
  --target-state-dir "${remoteRunDir}/vol-container-b/state" \\
  --backup-dir "${remoteRunDir}/backups-a" \\
  --backup-key-file "${remoteRunDir}/backup_keys/backup.key")

# Verify attempting to restart Native on RETIRED vol-native-a is REJECTED (VOLUME_RETIRED_MIGRATED)!
set +e
RET_NATIVE_OUT=$(NOOKREL_LISTEN_ADDR=127.0.0.1:${nativePort} \\
  NOOKREL_DATA_DIR="${remoteRunDir}/vol-native-a" \\
  NOOKREL_BACKUP_DIR="${remoteRunDir}/backups-a" \\
  NOOKREL_MASTER_KEY_FILE="${remoteRunDir}/keys/master.key" \\
  NOOKREL_ENV=test "${binPath}" 2>&1)
RET_NATIVE_RC=$?
set -e

# Verify protected governance/preservation state SHA-256 parity between source and migrated target
hash_protected_state() {
  local sdir="$1"
  (
    cd "$sdir"
    {
      if [ -f "auth-generation.state" ]; then echo "./auth-generation.state"; fi
      if [ -d ".nookrel_preservation" ]; then find ./.nookrel_preservation -type f; fi
    } | sort | xargs -r sha256sum | sha256sum | awk '{print $1}'
  )
}
SRC_AG_SHA=$(hash_protected_state "${remoteRunDir}/vol-native-a/state")
DST_AG_SHA=$(hash_protected_state "${remoteRunDir}/vol-container-b/state")

# Start non-root read-only-root Docker single-container on vol-container-b!
docker run -d --name "${ctrPrimary}" \\
  --read-only \\
  --tmpfs /tmp:rw,noexec,nosuid,size=64m \\
  --user "$(id -u):$(id -g)" \\
  --cap-drop=ALL \\
  --security-opt no-new-privileges:true \\
  -v "${remoteRunDir}/vol-container-b":/var/lib/nookrel/data \\
  -v "${remoteRunDir}/backups-b":/var/lib/nookrel/backups \\
  -v "${remoteRunDir}/keys":/etc/nookrel:ro \\
  -v "${remoteRunDir}/backup_keys":/etc/nookrel-backup:ro \\
  -e NOOKREL_LISTEN_ADDR=127.0.0.1:8080 \\
  -e NOOKREL_DATA_DIR=/var/lib/nookrel/data \\
  -e NOOKREL_BACKUP_DIR=/var/lib/nookrel/backups \\
  -e NOOKREL_MASTER_KEY_FILE=/etc/nookrel/master.key \\
  -e NOOKREL_BACKUP_KEY_FILE=/etc/nookrel-backup/backup.key \\
  -e NOOKREL_ENV=test \\
  -e NOOKREL_EXTERNAL_URL=http://127.0.0.1:8080 \\
  "${imageTag}" >/dev/null

READY=0
for i in $(seq 1 40); do
  if docker exec "${ctrPrimary}" /usr/local/bin/nookrel --healthcheck http://127.0.0.1:8080/health/ready >/dev/null 2>&1; then
    READY=1
    break
  fi
  sleep 0.25
done
if [ "$READY" -ne 1 ]; then
  docker logs "${ctrPrimary}" >&2 || true
  exit 1
fi

# Verify non-root & read-only rootfs inside running container
CTR_UID=$(docker exec "${ctrPrimary}" id -u)
set +e
docker exec "${ctrPrimary}" sh -c 'touch /etc/ro-probe' >/dev/null 2>&1
CTR_RO_RC=$?
# Verify second concurrent container on SAME vol-container-b is REJECTED (exclusive lock!)
CONC_CTR_OUT=$(docker run --name "${ctrConcurrent}" \\
  --read-only --tmpfs /tmp:rw,noexec,nosuid,size=64m \\
  --user "$(id -u):$(id -g)" --cap-drop=ALL --security-opt no-new-privileges:true \\
  -v "${remoteRunDir}/vol-container-b":/var/lib/nookrel/data \\
  -v "${remoteRunDir}/backups-b":/var/lib/nookrel/backups \\
  -v "${remoteRunDir}/keys":/etc/nookrel:ro \\
  -e NOOKREL_LISTEN_ADDR=127.0.0.1:8081 \\
  -e NOOKREL_DATA_DIR=/var/lib/nookrel/data \\
  -e NOOKREL_BACKUP_DIR=/var/lib/nookrel/backups \\
  -e NOOKREL_MASTER_KEY_FILE=/etc/nookrel/master.key \\
  -e NOOKREL_ENV=test "${imageTag}" 2>&1)
CONC_CTR_RC=$?
docker rm -f "${ctrConcurrent}" >/dev/null 2>&1 || true
set -e

echo "RET_NATIVE_RC=$RET_NATIVE_RC RET_NATIVE_CODE=$(echo "$RET_NATIVE_OUT" | grep -c VOLUME_RETIRED_MIGRATED || true)"
echo "SRC_AG_SHA=$SRC_AG_SHA DST_AG_SHA=$DST_AG_SHA"
echo "CTR_UID=$CTR_UID CTR_RO_RC=$CTR_RO_RC CONC_CTR_RC=$CONC_CTR_RC"
echo "===MIG1_JSON==="
echo "$MIG1_OUT"
`;
    const phaseCMigOut = runSsh(buildSsh, "bash -s", phaseCMigrateScript);
    if (phaseCMigOut.status !== 0) {
      throw new Error(`Phase C migration/container boot failed:\nSTDOUT: ${phaseCMigOut.stdout}\nSTDERR: ${phaseCMigOut.stderr}`);
    }
    const [cMeta, cMigJson = ""] = phaseCMigOut.stdout.split("===MIG1_JSON===");
    phaseCMigration = extractLastJsonObject(cMigJson);
    const getC = (re) => {
      const m = cMeta.match(re);
      return m ? m[1] : "";
    };
    const retNativeRc = Number(getC(/RET_NATIVE_RC=(\d+)/) || 0);
    const retNativeCode = Number(getC(/RET_NATIVE_CODE=(\d+)/) || 0) >= 1;
    const srcAgSha = getC(/SRC_AG_SHA=([0-9a-f]{64})/);
    const dstAgSha = getC(/DST_AG_SHA=([0-9a-f]{64})/);
    const ctrUid = Number(getC(/CTR_UID=(\d+)/) || 0);
    const ctrRoRc = Number(getC(/CTR_RO_RC=(\d+)/) || 0);
    const concCtrRc = Number(getC(/CONC_CTR_RC=(\d+)/) || 0);

    assertCheck(
      checks,
      "t150_phase_c_native_to_container_migration_and_retired_rejection_ok",
      phaseCMigration?.ok === true &&
        phaseCMigration?.source_retired === true &&
        phaseCMigration?.target_integrity_ok === true &&
        Number(phaseCMigration?.protected_files_copied ?? 0) >= 1 &&
        retNativeRc !== 0 &&
        retNativeCode &&
        Boolean(srcAgSha) &&
        srcAgSha === dstAgSha,
      `mig_id=${phaseCMigration?.migration_id} files=${phaseCMigration?.files_copied} prot=${phaseCMigration?.protected_files_copied} ret_rc=${retNativeRc} ret_code=${retNativeCode} prot_sha_match=${srcAgSha === dstAgSha}`,
    );
    assertCheck(
      checks,
      "t150_phase_c_container_hardened_and_concurrent_lock_rejected",
      ctrUid > 0 && ctrRoRc !== 0 && concCtrRc !== 0,
      `ctr_uid=${ctrUid} ro_rc=${ctrRoRc} concurrent_ctr_rc=${concCtrRc}`,
    );

    // Verify 100% parity inside Docker container + perform live writes (doc v3 + new attachment + new record)
    const phaseCHttpScript = `set -euo pipefail
${runNodeOnContainerNet(ctrPrimary, `--inner-phase verify --base-url http://127.0.0.1:8080 --username t150_admin --member-username t150_viewer --state-file /drill/state.json`)}
echo "===WRITE_CONTAINER==="
${runNodeOnContainerNet(ctrPrimary, `--inner-phase write-container --base-url http://127.0.0.1:8080 --username t150_admin --state-file /drill/state.json`)}
`;
    const phaseCHttpOut = runSsh(buildSsh, "bash -s", phaseCHttpScript);
    if (phaseCHttpOut.status !== 0) {
      throw new Error(`Phase C container verify/write failed:\nSTDOUT: ${phaseCHttpOut.stdout}\nSTDERR: ${phaseCHttpOut.stderr}`);
    }
    const [cVerPart, cWritePart = ""] = phaseCHttpOut.stdout.split("===WRITE_CONTAINER===");
    phaseCVerify = extractLastJsonObject(cVerPart);
    phaseCWrite = extractLastJsonObject(cWritePart);
    assertCheck(
      checks,
      "t150_phase_c_container_verify_100pct_and_live_write_v3_ok",
      phaseCVerify?.ok === true &&
        phaseCVerify?.parity?.ok === true &&
        phaseCWrite?.ok === true &&
        phaseCWrite?.doc_version_added === 3,
      `verified_attachments=${phaseCVerify?.parity?.verified_attachments} new_att=${phaseCWrite?.attachment_added?.file_uid}`,
    );

    // ------------------------------------------------------------------
    // 5. Phase D (Direction 2): Docker Single-Container (vol-container-b) -> Native Linux (vol-native-c)
    // ------------------------------------------------------------------
    const phaseDScript = `set -euo pipefail
${runNodeOnContainerNet(ctrPrimary, `--inner-phase prepare --base-url http://127.0.0.1:8080 --username t150_admin --state-file /drill/state.json`)} >/dev/null
docker stop -t 15 "${ctrPrimary}" >/dev/null
CTR_STOP_RC=$(docker inspect -f '{{.State.ExitCode}}' "${ctrPrimary}")
docker rm "${ctrPrimary}" >/dev/null

# Run real migrate-volume: vol-container-b -> vol-native-c
MIG2_OUT=$("${binPath}" migrate-volume \\
  --source-data-dir "${remoteRunDir}/vol-container-b" \\
  --target-data-dir "${remoteRunDir}/vol-native-c" \\
  --source-state-dir "${remoteRunDir}/vol-container-b/state" \\
  --target-state-dir "${remoteRunDir}/vol-native-c/state" \\
  --backup-dir "${remoteRunDir}/backups-b" \\
  --backup-key-file "${remoteRunDir}/backup_keys/backup.key")

# Verify restarting Docker container on RETIRED vol-container-b is REJECTED (VOLUME_RETIRED_MIGRATED)!
set +e
RET_CTR_OUT=$(docker run --name "${ctrRetired}" \\
  --read-only --tmpfs /tmp:rw,noexec,nosuid,size=64m \\
  --user "$(id -u):$(id -g)" --cap-drop=ALL --security-opt no-new-privileges:true \\
  -v "${remoteRunDir}/vol-container-b":/var/lib/nookrel/data \\
  -v "${remoteRunDir}/backups-b":/var/lib/nookrel/backups \\
  -v "${remoteRunDir}/keys":/etc/nookrel:ro \\
  -e NOOKREL_LISTEN_ADDR=127.0.0.1:8080 \\
  -e NOOKREL_DATA_DIR=/var/lib/nookrel/data \\
  -e NOOKREL_BACKUP_DIR=/var/lib/nookrel/backups \\
  -e NOOKREL_MASTER_KEY_FILE=/etc/nookrel/master.key \\
  -e NOOKREL_ENV=test "${imageTag}" 2>&1)
RET_CTR_RC=$?
docker rm -f "${ctrRetired}" >/dev/null 2>&1 || true
set -e

# Start Native Linux nookrel on vol-native-c!
${startNativeBash(`${remoteRunDir}/vol-native-c`, `${remoteRunDir}/backups-c`, "native-c.log")}

echo "CTR_STOP_RC=$CTR_STOP_RC RET_CTR_RC=$RET_CTR_RC RET_CTR_CODE=$(echo "$RET_CTR_OUT" | grep -c VOLUME_RETIRED_MIGRATED || true)"
echo "===MIG2_JSON==="
echo "$MIG2_OUT"
echo "===VERIFY_D_JSON==="
${runNodeOnHostNet(`--inner-phase verify --base-url http://127.0.0.1:${nativePort} --username t150_admin --member-username t150_viewer --state-file /drill/state.json`)}
`;
    const phaseDOut = runSsh(buildSsh, "bash -s", phaseDScript);
    if (phaseDOut.status !== 0) {
      throw new Error(`Phase D Container -> Native migration failed:\nSTDOUT: ${phaseDOut.stdout}\nSTDERR: ${phaseDOut.stderr}`);
    }
    const [dMeta, dRest = ""] = phaseDOut.stdout.split("===MIG2_JSON===");
    const [dMigJson, dVerJson = ""] = dRest.split("===VERIFY_D_JSON===");
    phaseDMigration = extractLastJsonObject(dMigJson);
    phaseDVerify = extractLastJsonObject(dVerJson);
    const getD = (re) => {
      const m = dMeta.match(re);
      return m ? Number(m[1]) : -1;
    };
    const ctrStopRc = getD(/CTR_STOP_RC=(\d+)/);
    const retCtrRc = getD(/RET_CTR_RC=(\d+)/);
    const retCtrCode = getD(/RET_CTR_CODE=(\d+)/) >= 1;

    assertCheck(
      checks,
      "t150_phase_d_container_to_native_migration_and_retired_rejection_ok",
      ctrStopRc === 0 &&
        phaseDMigration?.ok === true &&
        phaseDMigration?.source_retired === true &&
        phaseDMigration?.target_integrity_ok === true &&
        retCtrRc !== 0 &&
        retCtrCode,
      `ctr_stop_rc=${ctrStopRc} mig_id=${phaseDMigration?.migration_id} ret_ctr_rc=${retCtrRc} ret_code=${retCtrCode}`,
    );
    assertCheck(
      checks,
      "t150_phase_d_native_verify_100pct_old_and_new_data_match",
      phaseDVerify?.ok === true &&
        phaseDVerify?.parity?.ok === true &&
        Number(phaseDVerify?.parity?.verified_doc_versions ?? 0) >= 3 &&
        Number(phaseDVerify?.parity?.verified_attachments ?? 0) >= 3,
      `docs=${phaseDVerify?.parity?.verified_doc_versions} records=${phaseDVerify?.parity?.verified_records} attachments=${phaseDVerify?.parity?.verified_attachments} auth_gen=${phaseDVerify?.snapshot_summary?.auth_generation}`,
    );
  } finally {
    const cleanupScript = `set +e
if [ -f "${remoteRunDir}/native.pid" ]; then
  PID=$(cat "${remoteRunDir}/native.pid")
  kill -TERM "$PID" 2>/dev/null || true
  sleep 0.5
  kill -KILL "$PID" 2>/dev/null || true
fi
docker rm -f "${ctrPrimary}" "${ctrConcurrent}" "${ctrRetired}" >/dev/null 2>&1 || true
docker rmi -f "${imageTag}" >/dev/null 2>&1 || true
rm -rf "${remoteRunDir}"
test ! -e "${remoteRunDir}"
`;
    const cleanRes = runSsh(buildSsh, "bash -s", cleanupScript);
    cleanupOk = cleanRes.status === 0;
  }

  assertCheck(
    checks,
    "t150_cleanup_verified_zero_remote_leftovers",
    cleanupOk,
    `cleaned=${cleanupOk}`,
  );

  const report = {
    ok: true,
    task: "T150",
    run_id: runId,
    build_host: opts.buildHost,
    elapsed_secs: Number(((Date.now() - t0) / 1000).toFixed(2)),
    binary_identity: {
      native_linux_amd64_sha256: nativeBinarySha256,
      container_linux_amd64_sha256: containerBinarySha256,
      exact_match: nativeBinarySha256 === containerBinarySha256,
    },
    phase_a_native_seed: phaseAReport,
    phase_a_object_gc: phaseAGcReport,
    phase_b_fault_injections: phaseBFaults,
    phase_b_source_recovery: phaseBRecovery,
    phase_c_native_to_container: {
      migration: phaseCMigration,
      verify: phaseCVerify,
      container_live_writes: phaseCWrite,
    },
    phase_d_container_to_native: {
      migration: phaseDMigration,
      verify: phaseDVerify,
    },
    cleanup: {
      remote_cleaned: cleanupOk,
    },
    total_checks:
      checks.length +
      (phaseAReport?.total_checks ?? 0) +
      (phaseAGcReport?.total_checks ?? 0) +
      (phaseBRecovery?.total_checks ?? 0) +
      (phaseCVerify?.total_checks ?? 0) +
      (phaseCWrite?.total_checks ?? 0) +
      (phaseDVerify?.total_checks ?? 0),
    outer_checks: checks,
  };

  assertT150ReportClean(report, rawSecrets);
  if (opts.out) {
    fs.mkdirSync(path.dirname(path.resolve(opts.out)), { recursive: true });
    fs.writeFileSync(opts.out, JSON.stringify(report, null, 2) + "\n", "utf8");
  }
  return report;
}

async function main() {
  const args = parseT150CliArgs(process.argv.slice(2));
  if (args.help) {
    console.log(`Nookrel T150 Native Linux <-> Docker Single-Container Bidirectional Volume Migration Drill
Options:
  --inner-phase <phase>        Run HTTP phase directly against --base-url (seed|gc|prepare|verify|write-container)
  --base-url <url>             Target server URL for --inner-phase (default: http://127.0.0.1:18150)
  --init-token <tok>           Bootstrap init token ($NK_INIT_TOKEN)
  --username <id>              Root admin username (default: t150_admin)
  --password <pw>              Root admin password ($NK_PASSWORD)
  --member-username <id>       Ordinary member username for RBAC checks (default: t150_viewer)
  --member-password <pw>       Ordinary member password ($NK_MEMBER_PASSWORD)
  --state-file <path>          Non-secret JSON state manifest passed across drill phases
  --orphan-blob-hash <hex>     Expected 64-hex orphan blob hash for --inner-phase gc
  --build-host <user@host>     Remote Linux build/test host ($NOOKREL_BUILD_HOST, default: debian@51.161.87.152)
  --ssh-key <path>             SSH private key path ($NK_SSH_KEY_FILE / $NOOKREL_SSH_KEY)
  --build-known-hosts <path>   Pinned known_hosts for build host (default: .nk-work/T004/known_hosts)
  --binary-path <path>         Remote Linux AMD64 nookrel binary path
  --build-binary               Rebuild nookrel binary on build host before running drill
  --out <path>                 Output path for structured JSON evidence report`);
    return;
  }

  const report = args.innerPhase
    ? await runInnerPhase(args)
    : await runT150LiveDrill(args);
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

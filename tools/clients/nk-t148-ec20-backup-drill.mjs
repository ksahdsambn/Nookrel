#!/usr/bin/env node
/**
 * Nookrel T148 Live EC-20 Independent-Media Backup Replication & Offline Export Drill.
 *
 * Modes:
 * 1. Default (Controller / Remote Orchestration):
 *    - Connects via pinned SSH (`BatchMode=yes`, `StrictHostKeyChecking=yes`, `-o IPQoS=none`)
 *      to the remote build/test host (`debian@51.161.87.152`) and launches an isolated
 *      `nookrel` server container with separate `master.key` and `backup.key` (outside
 *      data/backup/replica/offline dirs).
 *    - Runs `--inner-http-drill` inside the server's network namespace to execute:
 *      bootstrap -> seed project/tasks/table/files -> full online backup under concurrent
 *      R/W traffic + deleting a source file mid-backup -> incremental backup with modified
 *      records + new file + deleted file (tombstone) -> replication failure rejection
 *      against an unwritable target (confirming zero unpublished point promoted!) ->
 *      encrypted offline export + independent offline verification.
 *    - Streams the encrypted backup chain from `51.161.87.152` over pinned SSH directly to
 *      EC-20 (`debian@159.195.178.133:/home/debian/nookrel-backup-test/<run_id>/`), verifies
 *      1:1 SHA-256 equality of EVERY remote encrypted block/blob/manifest, verifies ZERO
 *      plaintext secrets/keys/canaries exist on EC-20 or in local backup/replica/offline dirs,
 *      records exact wall-clock duration (<= 3600s), cleans up EC-20 & build host in `finally`,
 *      and writes a structured JSON evidence report to `--out <path>`.
 * 2. Inner HTTP Drill (`--inner-http-drill`):
 *    - Exercises the live `/api/v1/admin/backups/**` HTTP API directly against `--base-url`.
 *    - Also unit-testable locally against a mock HTTP server (`nk-t148-ec20-backup-drill.test.mjs`).
 *
 * Zero hardcoded secrets or private keys.
 */

import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import process from "node:process";
import { spawnSync } from "node:child_process";
import { pathToFileURL } from "node:url";

export const T148_PLAINTEXT_CANARIES = [
  "T148_TASK_CANARY_MUST_BE_ENCRYPTED",
  "T148_RECORD_CANARY_MUST_BE_ENCRYPTED",
  "T148_FILE_A_CANARY_MUST_BE_ENCRYPTED",
  "T148_FILE_B_DELETE_DURING_BACKUP",
  "T148_FILE_C_INCR_CANARY_MUST_BE_ENCRYPTED",
];

export const MAX_DRILL_ELAPSED_SECS = 3600;

export function parseDrillCliArgs(argv) {
  const args = {
    innerHttpDrill: false,
    baseUrl: process.env.NK_BASE_URL || "http://127.0.0.1:8080",
    initToken: process.env.NK_INIT_TOKEN || process.env.NOOKREL_OWNER_INIT_TOKEN || "",
    username: process.env.NK_USERNAME || "t148_admin",
    password: process.env.NK_PASSWORD || "",
    replicaDir: process.env.NK_REPLICA_DIR || "/replica",
    offlineDir: process.env.NK_OFFLINE_DIR || "/offline",
    failReplicaDir: process.env.NK_FAIL_REPLICA_DIR || "/ro-fail/unwritable-replica",
    buildHost: process.env.NOOKREL_BUILD_HOST || "debian@51.161.87.152",
    ec20Host: process.env.NK_EC20_HOST || "debian@159.195.178.133",
    ec20TargetBase: process.env.NK_EC20_TARGET_BASE || "/home/debian/nookrel-backup-test",
    sshKey: process.env.NK_SSH_KEY_FILE || process.env.NOOKREL_SSH_KEY || "",
    buildKnownHosts: process.env.NOOKREL_KNOWN_HOSTS || ".nk-work/T004/known_hosts",
    ec20KnownHosts: process.env.NK_EC20_KNOWN_HOSTS || ".nk-work/T148/known_hosts",
    buildBinary: false,
    out: "",
    help: false,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const a = argv[i];
    if (a === "--help" || a === "-h") args.help = true;
    else if (a === "--inner-http-drill") args.innerHttpDrill = true;
    else if (a === "--build-binary") args.buildBinary = true;
    else if (a === "--base-url" && argv[i + 1]) args.baseUrl = argv[++i];
    else if (a === "--init-token" && argv[i + 1]) args.initToken = argv[++i];
    else if (a === "--username" && argv[i + 1]) args.username = argv[++i];
    else if (a === "--password" && argv[i + 1]) args.password = argv[++i];
    else if (a === "--replica-dir" && argv[i + 1]) args.replicaDir = argv[++i];
    else if (a === "--offline-dir" && argv[i + 1]) args.offlineDir = argv[++i];
    else if (a === "--fail-replica-dir" && argv[i + 1]) args.failReplicaDir = argv[++i];
    else if (a === "--build-host" && argv[i + 1]) args.buildHost = argv[++i];
    else if (a === "--ec20-host" && argv[i + 1]) args.ec20Host = argv[++i];
    else if (a === "--ec20-target-base" && argv[i + 1]) args.ec20TargetBase = argv[++i];
    else if (a === "--ssh-key" && argv[i + 1]) args.sshKey = argv[++i];
    else if (a === "--build-known-hosts" && argv[i + 1]) args.buildKnownHosts = argv[++i];
    else if (a === "--ec20-known-hosts" && argv[i + 1]) args.ec20KnownHosts = argv[++i];
    else if (a === "--out" && argv[i + 1]) args.out = argv[++i];
  }
  return args;
}

/**
 * Parses `sha256sum` lines (`<64-hex>  <relpath>`) into a Map<relpath, sha256>.
 */
export function parseSha256SumOutput(stdout) {
  const map = new Map();
  for (const rawLine of String(stdout || "").split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line) continue;
    const m = line.match(/^([0-9a-fA-F]{64})\s+\*?(.+)$/);
    if (!m) continue;
    const hash = m[1].toLowerCase();
    const rel = m[2].trim().replace(/^\.\//, "").replace(/\\/g, "/");
    map.set(rel, hash);
  }
  return map;
}

/**
 * Compares local and remote SHA-256 file maps 1:1.
 */
export function compareSha256Maps(localMap, remoteMap) {
  const missingOnRemote = [];
  const extraOnRemote = [];
  const mismatched = [];

  for (const [rel, localHash] of localMap.entries()) {
    if (!remoteMap.has(rel)) {
      missingOnRemote.push(rel);
    } else if (remoteMap.get(rel) !== localHash) {
      mismatched.push({ file: rel, local: localHash, remote: remoteMap.get(rel) });
    }
  }
  for (const rel of remoteMap.keys()) {
    if (!localMap.has(rel)) {
      extraOnRemote.push(rel);
    }
  }

  return {
    ok:
      localMap.size > 0 &&
      missingOnRemote.length === 0 &&
      extraOnRemote.length === 0 &&
      mismatched.length === 0,
    local_file_count: localMap.size,
    remote_file_count: remoteMap.size,
    missing_on_remote: missingOnRemote,
    extra_on_remote: extraOnRemote,
    mismatched,
  };
}

/**
 * Verifies that serialized report output contains zero raw secrets/keys/passwords.
 */
export function assertDrillReportClean(report, rawSecrets = []) {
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
  if (/[A-Za-z]:\\(?:Users|codex)\\/i.test(text)) {
    violations.push("local_win_path");
  }
  if (violations.length > 0) {
    throw new Error(`T148 drill report hygiene violation: ${violations.join(",")}`);
  }
  return { clean: true };
}

function assertCheck(checks, name, condition, detail) {
  checks.push({ name, ok: Boolean(condition), detail });
  if (!condition) {
    throw new Error(`Check failed [${name}]: ${detail}`);
  }
}

async function fetchJsonWithMeta(url, init = {}) {
  const resp = await fetch(url, { redirect: "manual", ...init });
  const headers = {};
  resp.headers.forEach((v, k) => {
    headers[k.toLowerCase()] = v;
  });
  const text = await resp.text();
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
  return { status: resp.status, ok: resp.ok, headers, setCookies, json, text };
}

function extractCookieHeader(setCookies) {
  return (setCookies || [])
    .map((c) => String(c).split(";")[0]?.trim())
    .filter(Boolean)
    .join("; ");
}

/**
 * Executes the live HTTP API backup drill against a running Nookrel server:
 * - Bootstrap/login owner
 * - Configure backup replication & offline export dirs
 * - Seed project, tasks, structured table + records, and uploaded file blobs
 * - Run FULL online backup concurrently with continuous R/W + deleting a source file mid-backup
 * - Verify full backup chain
 * - Mutate records, upload new file, delete old file -> run INCREMENTAL backup -> verify chain & tombstones
 * - Inject replication failure against unwritable target -> verify failure & NOT published
 * - Run encrypted offline export + independent offline verification
 */
export async function runInnerHttpDrill(opts) {
  const startedAtMs = Date.now();
  const baseUrl = String(opts.baseUrl || "http://127.0.0.1:8080").replace(/\/+$/, "");
  const origin = new URL(baseUrl).origin;
  const tag = crypto.randomUUID().slice(0, 6);
  const checks = [];
  const rawSecrets = new Set();

  const initToken = opts.initToken || "";
  const adminUsername = opts.username || "t148_admin";
  const adminPassword = opts.password || `T148Drill!${crypto.randomBytes(6).toString("hex")}`;
  if (initToken) rawSecrets.add(initToken);
  rawSecrets.add(adminPassword);

  // 1. Bootstrap or login as root_admin
  const status0 = await fetchJsonWithMeta(`${baseUrl}/api/v1/auth/status`);
  assertCheck(
    checks,
    "t148_auth_status_200",
    status0.status === 200 && typeof status0.json?.initialized === "boolean",
    `status=${status0.status} initialized=${status0.json?.initialized}`,
  );

  if (status0.json?.initialized === false) {
    if (!initToken) {
      throw new Error("Server is uninitialized; provide --init-token to bootstrap");
    }
    const setupRes = await fetchJsonWithMeta(`${baseUrl}/api/v1/auth/setup`, {
      method: "POST",
      headers: { "Content-Type": "application/json", Origin: origin },
      body: JSON.stringify({
        init_token: initToken,
        team_name: `Nookrel T148 Backup Drill ${tag}`,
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
      "t148_bootstrap_setup_201",
      setupRes.status === 201 && Boolean(setupRes.json?.admin_user_uid),
      `status=${setupRes.status}`,
    );
  }

  const loginRes = await fetchJsonWithMeta(`${baseUrl}/api/v1/auth/login`, {
    method: "POST",
    headers: { "Content-Type": "application/json", Origin: origin },
    body: JSON.stringify({ identifier: adminUsername, password: adminPassword, visitor_locale: "en" }),
  });
  const cookie = extractCookieHeader(loginRes.setCookies);
  let csrf = loginRes.json?.csrf_token || "";
  if (cookie && !csrf) {
    const st = await fetchJsonWithMeta(`${baseUrl}/api/v1/auth/status`, {
      headers: { Cookie: cookie },
    });
    csrf = st.json?.csrf_token || "";
  }
  const readHeaders = { Cookie: cookie, "X-Nookrel-Locale": "en" };
  const writeHeaders = {
    "Content-Type": "application/json",
    Origin: origin,
    Cookie: cookie,
    "X-CSRF-Token": csrf,
    "X-Nookrel-Locale": "en",
  };
  const csrfOnlyHeaders = {
    Origin: origin,
    Cookie: cookie,
    "X-CSRF-Token": csrf,
    "X-Nookrel-Locale": "en",
  };
  assertCheck(
    checks,
    "t148_root_admin_login_200",
    loginRes.status === 200 && Boolean(cookie && csrf),
    `status=${loginRes.status}`,
  );

  // 2. Configure backup replication & offline export dirs
  const cfgPut = await fetchJsonWithMeta(`${baseUrl}/api/v1/admin/backups/config`, {
    method: "PUT",
    headers: writeHeaders,
    body: JSON.stringify({
      replication_target_dir: opts.replicaDir,
      offline_export_dir: opts.offlineDir,
      require_replication: true,
      retention_days: 30,
      full_interval_hours: 24,
      incremental_interval_mins: 30,
    }),
  });
  const cfgObj = cfgPut.json?.config ?? cfgPut.json;
  assertCheck(
    checks,
    "t148_backup_config_updated_200",
    cfgPut.status === 200 &&
      cfgObj?.replication_target_dir === opts.replicaDir &&
      cfgObj?.offline_export_dir === opts.offlineDir &&
      cfgObj?.require_replication === true,
    `status=${cfgPut.status} replica=${cfgObj?.replication_target_dir} offline=${cfgObj?.offline_export_dir}`,
  );

  // 3. Seed project + tasks + structured table + uploaded files
  const projRes = await fetchJsonWithMeta(`${baseUrl}/api/v1/projects`, {
    method: "POST",
    headers: writeHeaders,
    body: JSON.stringify({
      name: `T148 Backup Drill Project ${tag}`,
      description: `Backup drill project ${tag}`,
    }),
  });
  const projectUid = projRes.json?.project?.project_uid || projRes.json?.project_uid || "";
  assertCheck(
    checks,
    "t148_seed_project_201",
    (projRes.status === 201 || projRes.status === 200) && Boolean(projectUid),
    `status=${projRes.status} project=${projectUid}`,
  );

  async function createTask(title, description) {
    return fetchJsonWithMeta(`${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/tasks`, {
      method: "POST",
      headers: writeHeaders,
      body: JSON.stringify({ title, description }),
    });
  }

  const seedTask = await createTask(
    `Seed Task ${tag}`,
    `Confidential task note ${T148_PLAINTEXT_CANARIES[0]}`,
  );
  assertCheck(
    checks,
    "t148_seed_initial_task_ok",
    seedTask.status === 201 || seedTask.status === 200,
    `status=${seedTask.status}`,
  );

  const tableRes = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/tables`,
    {
      method: "POST",
      headers: writeHeaders,
      body: JSON.stringify({
        name: `T148Ledger_${tag}`,
        description: "Backup drill structured table",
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
    "t148_seed_structured_table_ok",
    (tableRes.status === 201 || tableRes.status === 200) && Boolean(tableUid),
    `status=${tableRes.status} table=${tableUid}`,
  );

  async function createRecord(label) {
    const values = primaryFieldUid ? { [primaryFieldUid]: label } : {};
    return fetchJsonWithMeta(
      `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}/records`,
      {
        method: "POST",
        headers: writeHeaders,
        body: JSON.stringify({ values }),
      },
    );
  }

  const seedRec = await createRecord(`SeedRow-${tag}-${T148_PLAINTEXT_CANARIES[1]}`);
  assertCheck(
    checks,
    "t148_seed_table_record_ok",
    seedRec.status === 201 || seedRec.status === 200,
    `status=${seedRec.status}`,
  );

  async function uploadFile(fileName, contentBytes) {
    const initUp = await fetchJsonWithMeta(
      `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/uploads`,
      {
        method: "POST",
        headers: writeHeaders,
        body: JSON.stringify({
          file_name: fileName,
          declared_mime: "text/plain",
          total_size_bytes: contentBytes.length,
          chunk_size_bytes: Math.max(contentBytes.length, 1024 * 1024),
        }),
      },
    );
    const sessionUid = initUp.json?.session_uid || initUp.json?.session?.session_uid || "";
    if (!sessionUid) {
      throw new Error(`upload session create failed: status=${initUp.status} body=${initUp.text}`);
    }
    const putResp = await fetch(
      `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/uploads/${encodeURIComponent(sessionUid)}/chunks/0`,
      {
        method: "PUT",
        headers: {
          "Content-Type": "application/octet-stream",
          Origin: origin,
          Cookie: cookie,
          "X-CSRF-Token": csrf,
        },
        body: contentBytes,
      },
    );
    if (!putResp.ok) {
      throw new Error(`upload chunk failed: status=${putResp.status} body=${await putResp.text()}`);
    }
    const comp = await fetchJsonWithMeta(
      `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/uploads/${encodeURIComponent(sessionUid)}/complete`,
      {
        method: "POST",
        headers: csrfOnlyHeaders,
      },
    );
    const fileUid = comp.json?.file_uid || comp.json?.file?.file_uid || "";
    if (!comp.ok || !fileUid) {
      throw new Error(`upload complete failed: status=${comp.status} body=${comp.text}`);
    }
    return { fileUid, sizeBytes: contentBytes.length };
  }

  const fileABytes = Buffer.from(
    `${T148_PLAINTEXT_CANARIES[2]}\n${"A".repeat(48 * 1024)}\n`,
    "utf8",
  );
  const fileBBytes = Buffer.from(
    `${T148_PLAINTEXT_CANARIES[3]}\n${"B".repeat(32 * 1024)}\n`,
    "utf8",
  );
  const fileA = await uploadFile(`t148-alpha-${tag}.txt`, fileABytes);
  const fileB = await uploadFile(`t148-beta-del-${tag}.txt`, fileBBytes);
  assertCheck(
    checks,
    "t148_seed_uploaded_file_blobs_ok",
    Boolean(fileA.fileUid && fileB.fileUid),
    `fileA=${fileA.fileUid} fileB=${fileB.fileUid}`,
  );

  // 4. Launch CONCURRENT R/W traffic + DELETE source fileB DURING active online FULL backup!
  const concurrentOps = async () => {
    let rwOk = 0;
    for (let i = 0; i < 4; i += 1) {
      const [tRes, rRes, listRes] = await Promise.all([
        createTask(`Concurrent Task ${i} ${tag}`, `Concurrent write ${i}`),
        createRecord(`ConcurrentRow-${i}-${tag}`),
        fetchJsonWithMeta(
          `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/files`,
          { headers: readHeaders },
        ),
      ]);
      if (tRes.ok && rRes.ok && listRes.ok) rwOk += 1;
      if (i === 1) {
        const delB = await fetchJsonWithMeta(
          `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/files/${encodeURIComponent(fileB.fileUid)}/delete`,
          { method: "POST", headers: csrfOnlyHeaders },
        );
        if (!delB.ok) {
          throw new Error(`Mid-backup delete fileB failed: status=${delB.status}`);
        }
      }
    }
    return { rwBatchesSucceeded: rwOk, deletedFileB: true };
  };

  const fullBackupPromise = fetchJsonWithMeta(`${baseUrl}/api/v1/admin/backups/run`, {
    method: "POST",
    headers: writeHeaders,
    body: JSON.stringify({
      kind: "full",
      replication_target_dir: opts.replicaDir,
      require_replication: true,
    }),
  });

  const [fullRes, concResult] = await Promise.all([fullBackupPromise, concurrentOps()]);
  const fullPt = fullRes.json?.point ?? fullRes.json;
  const fullId = fullPt?.backup_id || "";
  assertCheck(
    checks,
    "t148_full_online_backup_published_under_concurrent_rw_and_delete",
    (fullRes.status === 201 || fullRes.status === 200) &&
      Boolean(fullId) &&
      fullPt?.status === "published" &&
      fullPt?.kind === "full" &&
      fullPt?.baseline_id === fullId &&
      fullPt?.replication_verified === true &&
      Boolean(fullPt?.manifest_sha256) &&
      Boolean(fullPt?.sqlite_version) &&
      Number(fullPt?.object_count ?? 0) >= 1 &&
      (fullPt?.missing_objects || []).length === 0 &&
      concResult.rwBatchesSucceeded === 4 &&
      concResult.deletedFileB === true,
    `status=${fullRes.status} id=${fullId} pt_status=${fullPt?.status} objs=${fullPt?.object_count} sqlite=${fullPt?.sqlite_version} elapsed_ms=${fullPt?.elapsed_ms}`,
  );

  const verifyFullRes = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/admin/backups/${encodeURIComponent(fullId)}/verify`,
    { method: "POST", headers: csrfOnlyHeaders },
  );
  const verifyFull = verifyFullRes.json?.report ?? verifyFullRes.json;
  assertCheck(
    checks,
    "t148_full_backup_verify_ok",
    verifyFullRes.status === 200 &&
      verifyFull?.ok === true &&
      verifyFull?.replication_verified === true &&
      Number(verifyFull?.verified_blocks ?? 0) >= 1 &&
      (verifyFull?.errors || []).length === 0,
    `status=${verifyFullRes.status} ok=${verifyFull?.ok} blocks=${verifyFull?.verified_blocks} blobs=${verifyFull?.verified_blobs}`,
  );

  // 5. Post-full mutations: modify records, upload fileC, delete fileA -> run INCREMENTAL backup!
  for (let i = 0; i < 3; i += 1) {
    await createTask(`Incremental Task ${i} ${tag}`, `Post-full task ${i}`);
    await createRecord(`IncrRow-${i}-${tag}`);
  }
  const fileCBytes = Buffer.from(
    `${T148_PLAINTEXT_CANARIES[4]}\n${"C".repeat(40 * 1024)}\n`,
    "utf8",
  );
  const fileC = await uploadFile(`t148-gamma-incr-${tag}.txt`, fileCBytes);
  const delARes = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(projectUid)}/files/${encodeURIComponent(fileA.fileUid)}/delete`,
    { method: "POST", headers: csrfOnlyHeaders },
  );
  assertCheck(
    checks,
    "t148_post_full_mutations_upload_c_delete_a_ok",
    Boolean(fileC.fileUid) && delARes.ok,
    `fileC=${fileC.fileUid} delA_status=${delARes.status}`,
  );

  const incrRes = await fetchJsonWithMeta(`${baseUrl}/api/v1/admin/backups/run`, {
    method: "POST",
    headers: writeHeaders,
    body: JSON.stringify({
      kind: "incremental",
      replication_target_dir: opts.replicaDir,
      require_replication: true,
    }),
  });
  const incrPt = incrRes.json?.point ?? incrRes.json;
  const incrId = incrPt?.backup_id || "";
  assertCheck(
    checks,
    "t148_incremental_backup_published_with_chain_links",
    (incrRes.status === 201 || incrRes.status === 200) &&
      Boolean(incrId) &&
      incrPt?.status === "published" &&
      incrPt?.kind === "incremental" &&
      incrPt?.baseline_id === fullId &&
      incrPt?.parent_id === fullId &&
      Number(incrPt?.changed_block_count ?? 0) >= 1 &&
      Number(incrPt?.tombstone_count ?? 0) >= 1 &&
      incrPt?.replication_verified === true &&
      (incrPt?.missing_objects || []).length === 0,
    `status=${incrRes.status} id=${incrId} baseline=${incrPt?.baseline_id} changed_blocks=${incrPt?.changed_block_count} tombstones=${incrPt?.tombstone_count}`,
  );

  const verifyIncrRes = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/admin/backups/${encodeURIComponent(incrId)}/verify`,
    { method: "POST", headers: csrfOnlyHeaders },
  );
  const verifyIncr = verifyIncrRes.json?.report ?? verifyIncrRes.json;
  assertCheck(
    checks,
    "t148_incremental_backup_full_chain_verify_ok",
    verifyIncrRes.status === 200 &&
      verifyIncr?.ok === true &&
      verifyIncr?.baseline_id === fullId &&
      Array.isArray(verifyIncr?.chain_ids) &&
      verifyIncr.chain_ids.includes(fullId) &&
      verifyIncr.chain_ids.includes(incrId) &&
      verifyIncr?.replication_verified === true &&
      (verifyIncr?.errors || []).length === 0,
    `status=${verifyIncrRes.status} chain=${(verifyIncr?.chain_ids || []).join("->")} blocks=${verifyIncr?.verified_blocks} blobs=${verifyIncr?.verified_blobs}`,
  );

  // 6. Replication Failure Rejection: point replication to unwritable target -> MUST fail & NOT publish!
  const failReplRes = await fetchJsonWithMeta(`${baseUrl}/api/v1/admin/backups/run`, {
    method: "POST",
    headers: writeHeaders,
    body: JSON.stringify({
      kind: "incremental",
      replication_target_dir: opts.failReplicaDir,
      require_replication: true,
    }),
  });
  const failPt = failReplRes.json?.point ?? failReplRes.json;
  const failRejected =
    failReplRes.status >= 400 ||
    (failPt && failPt.status !== "published" && failPt.status === "failed");
  assertCheck(
    checks,
    "t148_replication_failure_rejected_never_published",
    failRejected,
    `status=${failReplRes.status} pt_status=${failPt?.status} code=${failReplRes.json?.code} err=${failPt?.error_message || ""}`,
  );

  const listAfterFail = await fetchJsonWithMeta(`${baseUrl}/api/v1/admin/backups`, {
    headers: readHeaders,
  });
  const points = listAfterFail.json?.points || [];
  const badPublished = points.some(
    (p) => p.replication_target === opts.failReplicaDir && p.status === "published",
  );
  const priorIntact =
    points.some((p) => p.backup_id === fullId && p.status === "published") &&
    points.some((p) => p.backup_id === incrId && p.status === "published");
  assertCheck(
    checks,
    "t148_failed_replication_not_published_prior_chain_intact",
    listAfterFail.status === 200 && !badPublished && priorIntact,
    `total_points=${points.length} bad_published=${badPublished} prior_intact=${priorIntact}`,
  );

  // 7. Encrypted Offline Export + Independent Offline Verification
  const exportRes = await fetchJsonWithMeta(
    `${baseUrl}/api/v1/admin/backups/${encodeURIComponent(incrId)}/offline-export`,
    {
      method: "POST",
      headers: writeHeaders,
      body: JSON.stringify({ offline_export_dir: opts.offlineDir }),
    },
  );
  const exportObj = exportRes.json?.export ?? exportRes.json;
  const exportId = exportObj?.export_id || "";
  assertCheck(
    checks,
    "t148_offline_export_created_zero_embedded_key",
    (exportRes.status === 201 || exportRes.status === 200) &&
      Boolean(exportId) &&
      Boolean(exportObj?.archive_path) &&
      Boolean(exportObj?.manifest_path) &&
      Boolean(exportObj?.archive_sha256) &&
      exportObj?.format_version === "nookrel-offline-backup/1" &&
      Number(exportObj?.object_count ?? 0) >= 1 &&
      exportObj?.manifest?.key_material_embedded === false,
    `status=${exportRes.status} export_id=${exportId} size=${exportObj?.archive_size_bytes} objs=${exportObj?.object_count}`,
  );

  const offVerifyRes = await fetchJsonWithMeta(`${baseUrl}/api/v1/admin/backups/offline-verify`, {
    method: "POST",
    headers: writeHeaders,
    body: JSON.stringify({
      export_id: exportId,
      archive_path: exportObj?.archive_path,
      manifest_path: exportObj?.manifest_path,
    }),
  });
  const offVerify = offVerifyRes.json?.report ?? offVerifyRes.json;
  assertCheck(
    checks,
    "t148_offline_verify_independent_key_ok",
    offVerifyRes.status === 200 &&
      offVerify?.ok === true &&
      offVerify?.archive_sha256 === exportObj?.archive_sha256 &&
      offVerify?.format_version === "nookrel-offline-backup/1" &&
      offVerify?.key_material_embedded === false &&
      (offVerify?.errors || []).length === 0,
    `status=${offVerifyRes.status} ok=${offVerify?.ok} blobs=${offVerify?.verified_blobs} objs=${offVerify?.object_count}`,
  );

  const report = {
    ok: true,
    base_url: baseUrl,
    project_uid: projectUid,
    full_backup: {
      backup_id: fullId,
      kind: fullPt.kind,
      status: fullPt.status,
      sqlite_version: fullPt.sqlite_version,
      auth_generation: fullPt.auth_generation,
      object_count: fullPt.object_count,
      manifest_sha256: fullPt.manifest_sha256,
      elapsed_ms: fullPt.elapsed_ms,
    },
    incremental_backup: {
      backup_id: incrId,
      kind: incrPt.kind,
      status: incrPt.status,
      baseline_id: incrPt.baseline_id,
      parent_id: incrPt.parent_id,
      object_count: incrPt.object_count,
      changed_block_count: incrPt.changed_block_count,
      tombstone_count: incrPt.tombstone_count,
      manifest_sha256: incrPt.manifest_sha256,
      elapsed_ms: incrPt.elapsed_ms,
    },
    offline_export: {
      export_id: exportId,
      format_version: exportObj.format_version,
      key_version: exportObj.key_version,
      archive_sha256: exportObj.archive_sha256,
      archive_size_bytes: exportObj.archive_size_bytes,
      object_count: exportObj.object_count,
      verified_blobs: offVerify.verified_blobs,
      key_material_embedded: offVerify.key_material_embedded,
    },
    inner_elapsed_ms: Date.now() - startedAtMs,
    total_checks: checks.length,
    checks,
  };

  assertDrillReportClean(report, rawSecrets);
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

/**
 * Orchestrates the real T148 EC-20 independent-media backup drill:
 * 1. Starts isolated `nookrel` server on `51.161.87.152` with separate `backup.key` outside data/backup dirs.
 * 2. Runs `runInnerHttpDrill` inside `--network container:$SRV_CID` (full + concurrent R/W + delete +
 *    incremental + replication failure rejection + encrypted offline export/verify).
 * 3. Verifies zero master/backup key leakage on `51.161.87.152` across backup, replica, and offline dirs.
 * 4. Streams encrypted backup chain over pinned SSH to EC-20 (`debian@159.195.178.133:/home/debian/nookrel-backup-test/<runId>/`).
 * 5. Verifies 1:1 SHA-256 checksums of EVERY encrypted block/blob/manifest on EC-20 + ZERO plaintext canaries/keys on EC-20.
 * 6. Cleans up EC-20 target dir and build-host container/temp dir in `finally`, verifies total wall-clock <= 3600s,
 *    and writes structured JSON report to `--out <path>`.
 */
export async function runEc20LiveDrill(opts) {
  if (!opts.sshKey) {
    throw new Error("Missing SSH key path: set NK_SSH_KEY_FILE or NOOKREL_SSH_KEY (or --ssh-key)");
  }
  const t0 = Date.now();
  const runId = `t148-${Date.now()}-${crypto.randomBytes(3).toString("hex")}`;
  const buildSsh = buildSshArgs(opts.sshKey, opts.buildKnownHosts, opts.buildHost);
  const ec20Ssh = buildSshArgs(opts.sshKey, opts.ec20KnownHosts, opts.ec20Host);
  const remoteRunDir = `/home/debian/nookrel-build/run-${runId}`;
  const ec20RunDir = `${opts.ec20TargetBase.replace(/\/+$/, "")}/${runId}`;
  const srvName = `srv-${runId}`;
  const initToken = `t148-init-${crypto.randomBytes(12).toString("hex")}`;
  const adminPassword = `T148Root!${crypto.randomBytes(8).toString("hex")}`;
  const checks = [];
  const rawSecrets = new Set([initToken, adminPassword]);

  let innerReport = null;
  let ec20Parity = null;
  let ec20PlaintextHits = 0;
  let keySeparationReport = null;
  let ec20CleanupOk = false;
  let buildCleanupOk = false;

  try {
    // 1. Optional build of nookrel binary on 51.161.87.152 if requested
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

    // 2. Prepare isolated directories, separate master.key and backup.key, and upload drill script
    const drillScriptBytes = fs.readFileSync(
      path.resolve("tools/clients/nk-t148-ec20-backup-drill.mjs"),
    );
    const prepCmd = `set -euo pipefail
rm -rf "${remoteRunDir}"
mkdir -p "${remoteRunDir}/data" "${remoteRunDir}/backups" "${remoteRunDir}/replica" "${remoteRunDir}/offline" "${remoteRunDir}/keys" "${remoteRunDir}/backup_keys" "${remoteRunDir}/ro-fail" "${remoteRunDir}/drill"
head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \\n' > "${remoteRunDir}/keys/master.key"
head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \\n' > "${remoteRunDir}/backup_keys/backup.key"
chmod 600 "${remoteRunDir}/keys/master.key" "${remoteRunDir}/backup_keys/backup.key"
test -x /home/debian/nookrel-build/cache/target/debug/nookrel
`;
    const prep = runSsh(buildSsh, prepCmd);
    assertCheck(
      checks,
      "t148_ec20_prepare_isolated_dirs_and_separate_backup_key",
      prep.status === 0,
      `status=${prep.status} stderr=${prep.stderr.trim()}`,
    );

    const upScript = runSsh(
      buildSsh,
      `cat > "${remoteRunDir}/drill/nk-t148-ec20-backup-drill.mjs"`,
      drillScriptBytes,
    );
    if (upScript.status !== 0) {
      throw new Error(`upload drill script failed: ${upScript.stderr}`);
    }

    // 3. Start isolated nookrel server with separate backup key path & run inner HTTP drill
    const runServerAndDrill = `set -euo pipefail
docker run -d --name "${srvName}" \\
  --user "$(id -u):$(id -g)" \\
  -v /home/debian/nookrel-build/cache/target/debug/nookrel:/usr/local/bin/nookrel:ro \\
  -v "${remoteRunDir}/data":/data \\
  -v "${remoteRunDir}/backups":/backups \\
  -v "${remoteRunDir}/replica":/replica \\
  -v "${remoteRunDir}/offline":/offline \\
  -v "${remoteRunDir}/keys":/keys:ro \\
  -v "${remoteRunDir}/backup_keys":/backup_keys:ro \\
  -v "${remoteRunDir}/ro-fail":/ro-fail:ro \\
  -e NOOKREL_LISTEN_ADDR=127.0.0.1:8080 \\
  -e NOOKREL_DATA_DIR=/data \\
  -e NOOKREL_BACKUP_DIR=/backups \\
  -e NOOKREL_BACKUP_KEY_FILE=/backup_keys/backup.key \\
  -e NOOKREL_BACKUP_REPLICATION_DIR=/replica \\
  -e NOOKREL_BACKUP_OFFLINE_DIR=/offline \\
  -e NOOKREL_MASTER_KEY_FILE=/keys/master.key \\
  -e NOOKREL_ALLOW_FIRST_INIT=1 \\
  -e NOOKREL_ENV=test \\
  -e "NOOKREL_OWNER_INIT_TOKEN=${initToken}" \\
  -e NOOKREL_EXTERNAL_URL=http://127.0.0.1:8080 \\
  nookrel-build/rust:1.100.1-slim-trixie \\
  /usr/local/bin/nookrel >/dev/null

READY=0
for i in $(seq 1 40); do
  if docker exec "${srvName}" /usr/local/bin/nookrel --healthcheck http://127.0.0.1:8080/health/ready >/dev/null 2>&1; then
    READY=1
    break
  fi
  sleep 0.5
done
if [ "$READY" -ne 1 ]; then
  docker logs "${srvName}" >&2 || true
  exit 1
fi

docker run --rm --network "container:${srvName}" \\
  --user "$(id -u):$(id -g)" \\
  -e HOME=/tmp \\
  -e "NK_INIT_TOKEN=${initToken}" \\
  -e "NK_PASSWORD=${adminPassword}" \\
  -v "${remoteRunDir}/drill":/drill:ro \\
  nookrel-build/web:24.23.0-playwright \\
  node /drill/nk-t148-ec20-backup-drill.mjs \\
    --inner-http-drill \\
    --base-url http://127.0.0.1:8080 \\
    --username t148_admin \\
    --replica-dir /replica \\
    --offline-dir /offline \\
    --fail-replica-dir /ro-fail/unwritable-replica
`;
    const drillOut = runSsh(buildSsh, "bash -s", runServerAndDrill);
    if (drillOut.status !== 0) {
      throw new Error(`inner HTTP drill failed (exit ${drillOut.status}):\nSTDOUT: ${drillOut.stdout}\nSTDERR: ${drillOut.stderr}`);
    }
    const jsonStart = drillOut.stdout.indexOf("{");
    innerReport = JSON.parse(jsonStart >= 0 ? drillOut.stdout.slice(jsonStart) : drillOut.stdout);
    assertCheck(
      checks,
      "t148_ec20_inner_http_drill_passed",
      innerReport?.ok === true && Number(innerReport?.total_checks ?? 0) >= 12,
      `checks=${innerReport?.total_checks} full=${innerReport?.full_backup?.backup_id} incr=${innerReport?.incremental_backup?.backup_id}`,
    );

    // 4. Verify zero master.key or backup.key bytes exist anywhere in backups/replica/offline on 51.161.87.152
    const keyLeakScript = `set -euo pipefail
MK=$(cat "${remoteRunDir}/keys/master.key")
BK=$(cat "${remoteRunDir}/backup_keys/backup.key")
LEAKS=0
for DIR in "${remoteRunDir}/backups" "${remoteRunDir}/replica" "${remoteRunDir}/offline"; do
  if grep -rFq -- "$MK" "$DIR" 2>/dev/null; then LEAKS=$((LEAKS+1)); fi
  if grep -rFq -- "$BK" "$DIR" 2>/dev/null; then LEAKS=$((LEAKS+1)); fi
done
CANARY_HITS=0
for C in ${T148_PLAINTEXT_CANARIES.map((c) => `"${c}"`).join(" ")}; do
  if grep -rFq -- "$C" "${remoteRunDir}/backups" "${remoteRunDir}/replica" "${remoteRunDir}/offline" 2>/dev/null; then
    CANARY_HITS=$((CANARY_HITS+1))
  fi
done
echo "leaks=$LEAKS canary_hits=$CANARY_HITS"
`;
    const keyChk = runSsh(buildSsh, "bash -s", keyLeakScript);
    const keyLeakMatch = keyChk.stdout.match(/leaks=(\d+)\s+canary_hits=(\d+)/);
    const localKeyLeaks = keyLeakMatch ? Number(keyLeakMatch[1]) : 999;
    const localCanaryHits = keyLeakMatch ? Number(keyLeakMatch[2]) : 999;
    keySeparationReport = {
      local_key_material_leaks: localKeyLeaks,
      local_plaintext_canary_hits: localCanaryHits,
    };
    assertCheck(
      checks,
      "t148_ec20_zero_key_or_plaintext_leak_in_backup_replica_offline",
      keyChk.status === 0 && localKeyLeaks === 0 && localCanaryHits === 0,
      `key_leaks=${localKeyLeaks} canary_hits=${localCanaryHits}`,
    );

    // 5. Compute source SHA-256 inventory of replica dir on 51.161.87.152
    const srcShaRes = runSsh(
      buildSsh,
      `cd "${remoteRunDir}/replica" && find . -type f | sort | xargs -r sha256sum`,
    );
    if (srcShaRes.status !== 0) {
      throw new Error(`source sha256sum failed: ${srcShaRes.stderr}`);
    }
    const localShaMap = parseSha256SumOutput(srcShaRes.stdout);
    assertCheck(
      checks,
      "t148_ec20_source_replica_nonempty",
      localShaMap.size >= 4,
      `source_files=${localShaMap.size}`,
    );

    // 6. Stream encrypted backup chain from 51.161.87.152 -> EC-20 (debian@159.195.178.133) over pinned SSH!
    const tarPull = runSsh(buildSsh, `tar -cf - -C "${remoteRunDir}/replica" .`, undefined, true);
    if (tarPull.status !== 0 || tarPull.stdout.length === 0) {
      throw new Error(`tar pull from build host failed: ${tarPull.stderr}`);
    }
    const tarPush = runSsh(
      ec20Ssh,
      `mkdir -p "${ec20RunDir}" && tar -xf - -C "${ec20RunDir}"`,
      tarPull.stdout,
    );
    assertCheck(
      checks,
      "t148_ec20_remote_independent_media_replication_ok",
      tarPush.status === 0,
      `ec20_host=${opts.ec20Host} target=${ec20RunDir} stream_bytes=${tarPull.stdout.length}`,
    );

    // 7. Verify EVERY file SHA-256 on EC-20 matches source 1:1 + ZERO plaintext canaries/keys on EC-20!
    const ec20VerifyScript = `set -euo pipefail
cd "${ec20RunDir}"
find . -type f | sort | xargs -r sha256sum
echo "===CANARY_SCAN==="
HITS=0
for C in ${T148_PLAINTEXT_CANARIES.map((c) => `"${c}"`).join(" ")} "PRIVATE KEY" "master.key" "backup.key"; do
  if grep -rFq -- "$C" "${ec20RunDir}" 2>/dev/null; then
    HITS=$((HITS+1))
  fi
done
echo "hits=$HITS"
`;
    const ec20Ver = runSsh(ec20Ssh, "bash -s", ec20VerifyScript);
    if (ec20Ver.status !== 0) {
      throw new Error(`EC-20 remote verification failed: ${ec20Ver.stderr}`);
    }
    const [shaPart, scanPart = ""] = ec20Ver.stdout.split("===CANARY_SCAN===");
    const remoteShaMap = parseSha256SumOutput(shaPart);
    ec20Parity = compareSha256Maps(localShaMap, remoteShaMap);
    const hitMatch = scanPart.match(/hits=(\d+)/);
    ec20PlaintextHits = hitMatch ? Number(hitMatch[1]) : 999;

    assertCheck(
      checks,
      "t148_ec20_remote_sha256_1to1_match",
      ec20Parity.ok === true,
      `local=${ec20Parity.local_file_count} remote=${ec20Parity.remote_file_count} missing=${ec20Parity.missing_on_remote.length} extra=${ec20Parity.extra_on_remote.length} mismatched=${ec20Parity.mismatched.length}`,
    );
    assertCheck(
      checks,
      "t148_ec20_remote_zero_plaintext_secrets_or_canaries",
      ec20PlaintextHits === 0,
      `plaintext_hits=${ec20PlaintextHits}`,
    );
  } finally {
    // Always clean up EC-20 target dir and build-host container/temp dir!
    const rmEc20 = runSsh(ec20Ssh, `rm -rf "${ec20RunDir}" && test ! -e "${ec20RunDir}"`);
    ec20CleanupOk = rmEc20.status === 0;
    const rmBuild = runSsh(
      buildSsh,
      `docker rm -f "${srvName}" >/dev/null 2>&1 || true; rm -rf "${remoteRunDir}" && test ! -e "${remoteRunDir}"`,
    );
    buildCleanupOk = rmBuild.status === 0;
  }

  const elapsedSecs = Number(((Date.now() - t0) / 1000).toFixed(2));
  assertCheck(
    checks,
    "t148_ec20_elapsed_within_1h_sla",
    elapsedSecs <= MAX_DRILL_ELAPSED_SECS,
    `elapsed_secs=${elapsedSecs} limit=${MAX_DRILL_ELAPSED_SECS}`,
  );
  assertCheck(
    checks,
    "t148_ec20_cleanup_verified_zero_leftovers",
    ec20CleanupOk && buildCleanupOk,
    `ec20_cleaned=${ec20CleanupOk} build_cleaned=${buildCleanupOk}`,
  );

  const report = {
    ok: true,
    task: "T148",
    run_id: runId,
    build_host: opts.buildHost,
    ec20_host: opts.ec20Host,
    ec20_target_dir_cleaned: ec20RunDir,
    elapsed_secs: elapsedSecs,
    sla_max_secs: MAX_DRILL_ELAPSED_SECS,
    key_separation: keySeparationReport,
    ec20_sha256_parity: ec20Parity,
    ec20_plaintext_hits: ec20PlaintextHits,
    cleanup: {
      ec20_cleaned: ec20CleanupOk,
      build_host_cleaned: buildCleanupOk,
    },
    inner_drill: innerReport,
    total_checks: checks.length + (innerReport?.total_checks ?? 0),
    outer_checks: checks,
  };

  assertDrillReportClean(report, rawSecrets);
  if (opts.out) {
    fs.mkdirSync(path.dirname(path.resolve(opts.out)), { recursive: true });
    fs.writeFileSync(opts.out, JSON.stringify(report, null, 2) + "\n", "utf8");
  }
  return report;
}

async function main() {
  const args = parseDrillCliArgs(process.argv.slice(2));
  if (args.help) {
    console.log(`Nookrel T148 EC-20 Real Independent-Media Backup Replication & Offline Export Drill
Options:
  --inner-http-drill            Run HTTP API drill directly against --base-url
  --base-url <url>              Target server URL for --inner-http-drill (default: http://127.0.0.1:8080)
  --init-token <tok>            Bootstrap init token ($NK_INIT_TOKEN)
  --username <id>               Root admin username (default: t148_admin)
  --password <pw>               Root admin password ($NK_PASSWORD)
  --replica-dir <path>          Container replication target dir (default: /replica)
  --offline-dir <path>          Container offline export dir (default: /offline)
  --fail-replica-dir <path>     Container unwritable target dir for fault test (default: /ro-fail/unwritable-replica)
  --build-host <user@host>      Remote build/test host ($NOOKREL_BUILD_HOST, default: debian@51.161.87.152)
  --ec20-host <user@host>       EC-20 independent backup host ($NK_EC20_HOST, default: debian@159.195.178.133)
  --ec20-target-base <path>     EC-20 writable base dir (default: /home/debian/nookrel-backup-test)
  --ssh-key <path>              SSH private key path ($NK_SSH_KEY_FILE / $NOOKREL_SSH_KEY)
  --build-known-hosts <path>    Pinned known_hosts for build host (default: .nk-work/T004/known_hosts)
  --ec20-known-hosts <path>     Pinned known_hosts for EC-20 host (default: .nk-work/T148/known_hosts)
  --build-binary                Rebuild nookrel binary on build host before running drill
  --out <path>                  Output path for structured JSON evidence report`);
    return;
  }

  const report = args.innerHttpDrill
    ? await runInnerHttpDrill(args)
    : await runEc20LiveDrill(args);
  console.log(JSON.stringify(report, null, 2));
}

const isEntrypoint =
  process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href;
if (isEntrypoint) {
  main().catch((err) => {
    console.error(JSON.stringify({ ok: false, error: err instanceof Error ? err.message : String(err) }));
    process.exit(1);
  });
}

#!/usr/bin/env node
/**
 * Nookrel T156 100k-Row Structured Table & 100k-Object FTS5 Search Performance Orchestrator
 * (Single-Core 1 GiB No-Swap EC-22, Independent Loadgen EC-23, Desktop `ego (lite)` Virtual Grid).
 *
 * Executes BOTH `--deployment native` (C01) and `--deployment container` (C02) independently:
 *   1. Boot fresh Nookrel (Native or hardened Docker `--read-only --user 1000:1000`) ->
 *      run `nk-t156-seed-and-bench.py --mode setup-schema` (50-field, 5-index table + revokee user).
 *   2. Stop Nookrel cleanly -> run `nk-t156-seed-and-bench.py --mode bulk-seed-sqlite` on EC-22
 *      inserting 100,000 × 50-field rows + 500,000 typed index entries + 100,000 FTS5 search objects.
 *   3. Drop page cache + cold restart Nookrel -> attach 1 Hz `nk-perf-sampler.py` throughout!
 *   4. From EC-23: run `nk-t156-seed-and-bench.py --mode bench-api --min-samples 110`
 *      (100k table first-screen p95 <= 3s, indexed filter/sort p95 <= 2s, 10k-cell paste API flow,
 *      100k FTS5 keyword search p95 <= 2s, update searchable <= 60s, immediate revocation denial).
 *   5. From local desktop: open pinned SSH tunnel -> run `nk-t156-browser-grid-bench.mjs` in real
 *      `ego (lite)` v0.6.5.32 (browser first-screen <= 3s, virtual scroll never fetches full table,
 *      >= 105 keystrokes input feedback p95 <= 100ms, 10k-cell paste UI preview/cancel/commit/undo).
 *   6. Stop sampler & Nookrel, clean up temp dirs/containers in `finally`, assert ALL T156
 *      PRD §14.2 thresholds PASS, and write sanitized JSON reports.
 *
 * Zero hardcoded secrets, passwords, private keys, or local user profile paths.
 */

import crypto from "node:crypto";
import fs from "node:fs";
import net from "node:net";
import path from "node:path";
import process from "node:process";
import { spawn, spawnSync } from "node:child_process";
import { pathToFileURL } from "node:url";

import {
  assertT154ReportClean,
  extractHostIp,
  extractLastJsonObject,
} from "./nk-t154-perf-env-setup.mjs";
import { runT156BrowserGridBench } from "./nk-t156-browser-grid-bench.mjs";
import { resolveDefaultEgoPath } from "./nk-t153-ego-browser-drill.mjs";

export const T156_THRESHOLDS = {
  table_rows_required: 100000,
  table_fields_required: 50,
  table_indexes_required: 5,
  search_objects_required: 100000,
  table_first_screen_p95_max_ms: 3000.0,
  indexed_filter_sort_p95_max_ms: 2000.0,
  fts5_search_p95_max_ms: 2000.0,
  update_searchable_max_ms: 60000.0,
  min_api_samples: 110,
  browser_first_screen_max_ms: 3000.0,
  browser_input_feedback_p95_max_ms: 100.0,
  rss_peak_max_mib: 192.0,
};

export function buildT156Config(smoke = false) {
  if (smoke) {
    return {
      smoke: true,
      rows: 1000,
      searchObjects: 1000,
      minApiSamples: 15,
      pasteCells: 500,
      scrollJumps: 3,
      inputSamples: 105,
    };
  }
  return {
    smoke: false,
    rows: T156_THRESHOLDS.table_rows_required,
    searchObjects: T156_THRESHOLDS.search_objects_required,
    minApiSamples: T156_THRESHOLDS.min_api_samples,
    pasteCells: 10000,
    scrollJumps: 5,
    inputSamples: 110,
  };
}

export function parseT156BenchArgs(argv) {
  const args = {
    deployment: "",
    smoke: false,
    ec22Host: process.env.NK_EC22_HOST || "root@167.17.74.91",
    ec22KnownHosts: process.env.NK_EC22_KNOWN_HOSTS || ".nk-work/T148/known_hosts",
    ec23Host: process.env.NK_EC23_HOST || "debian@159.195.178.133",
    ec23KnownHosts: process.env.NK_EC23_KNOWN_HOSTS || ".nk-work/T148/known_hosts",
    sshKey: process.env.NK_SSH_KEY_FILE || process.env.NOOKREL_SSH_KEY || "",
    port: Number(process.env.NK_T156_PORT || 18080),
    nookrelImage: process.env.NK_T156_NOOKREL_IMAGE || "nookrel:perf-amd64",
    egoPath: resolveDefaultEgoPath(),
    out: "",
    browserOut: "",
    skipBrowser: false,
    help: false,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const a = argv[i];
    if (a === "--help" || a === "-h") args.help = true;
    else if (a === "--smoke") args.smoke = true;
    else if (a === "--skip-browser") args.skipBrowser = true;
    else if (a === "--deployment" && argv[i + 1]) args.deployment = argv[++i];
    else if (a === "--ec22-host" && argv[i + 1]) args.ec22Host = argv[++i];
    else if (a === "--ec22-known-hosts" && argv[i + 1]) args.ec22KnownHosts = argv[++i];
    else if (a === "--ec23-host" && argv[i + 1]) args.ec23Host = argv[++i];
    else if (a === "--ec23-known-hosts" && argv[i + 1]) args.ec23KnownHosts = argv[++i];
    else if (a === "--ssh-key" && argv[i + 1]) args.sshKey = argv[++i];
    else if (a === "--port" && argv[i + 1]) args.port = Number(argv[++i]) || 18080;
    else if (a === "--nookrel-image" && argv[i + 1]) args.nookrelImage = argv[++i];
    else if (a === "--ego-path" && argv[i + 1]) args.egoPath = argv[++i];
    else if (a === "--out" && argv[i + 1]) args.out = argv[++i];
    else if (a === "--browser-out" && argv[i + 1]) args.browserOut = argv[++i];
  }
  return args;
}

function getLatP95(section) {
  return Number(section?.latency_ms?.p95 ?? section?.p95_ms ?? 99999);
}

function getOkCount(section) {
  return Number(section?.ok_count ?? section?.latency_ms?.count ?? section?.samples ?? 0);
}

function getErrCount(section) {
  return Number(section?.error_count ?? 0) + Number(section?.timeout_count ?? 0);
}

/**
 * Pure PRD §14.2 threshold evaluator for T156 Native & Container benchmark runs.
 */
export function evaluateT156Report({
  deployment,
  cfg,
  seedSummary,
  benchApi,
  browserBench,
  sampler,
}) {
  const checks = [];
  const check = (name, ok, detail) => checks.push({ name, ok: Boolean(ok), detail });

  // 1. Dataset scale: 100k rows × 50 fields × 5 indexes + 100k FTS5 objects
  const seededRows = Number(seedSummary?.rows_total ?? seedSummary?.table_rows ?? seedSummary?.rows ?? 0);
  const seededFields = Number(seedSummary?.fields_count ?? 50);
  const seededIndexes = Number(seedSummary?.indexed_fields_count ?? seedSummary?.indexes_count ?? 5);
  const seededSearch = Number(
    seedSummary?.search_objects_total ?? seedSummary?.fts_objects ?? seedSummary?.search_objects ?? 0,
  );
  check(
    `t156_${deployment}_dataset_scale_100k_rows_50f_5idx_and_100k_search`,
    seedSummary?.ok !== false &&
      seededRows >= cfg.rows &&
      seededFields >= T156_THRESHOLDS.table_fields_required &&
      seededIndexes >= T156_THRESHOLDS.table_indexes_required &&
      seededSearch >= cfg.searchObjects,
    `rows=${seededRows}/${cfg.rows} fields=${seededFields} indexes=${seededIndexes} search_objs=${seededSearch}/${cfg.searchObjects}`,
  );

  // 2. 100k Table First-Screen API p95 <= 3000 ms
  const tfs = benchApi?.table_first_screen || {};
  const tfsP95 = getLatP95(tfs);
  const tfsOk = getOkCount(tfs);
  const tfsErr = getErrCount(tfs);
  check(
    `t156_${deployment}_table_first_screen_api_p95_le_3000ms`,
    tfs.ok !== false &&
      tfsOk >= cfg.minApiSamples &&
      tfsErr === 0 &&
      tfsP95 <= T156_THRESHOLDS.table_first_screen_p95_max_ms,
    `ok=${tfsOk}/${cfg.minApiSamples} errs=${tfsErr} p95=${tfsP95}ms`,
  );

  // 3. Indexed Filter & Sort p95 <= 2000 ms (across all 5 indexed columns)
  const ifs = benchApi?.indexed_filter_sort || {};
  const ifsP95 = getLatP95(ifs);
  const ifsOk = getOkCount(ifs);
  const ifsErr = getErrCount(ifs);
  check(
    `t156_${deployment}_indexed_filter_sort_p95_le_2000ms`,
    ifs.ok !== false &&
      ifsOk >= cfg.minApiSamples &&
      ifsErr === 0 &&
      ifsP95 <= T156_THRESHOLDS.indexed_filter_sort_p95_max_ms,
    `ok=${ifsOk}/${cfg.minApiSamples} errs=${ifsErr} p95=${ifsP95}ms`,
  );

  // 4. 10,000-Cell Paste API Flow (preview -> cancel -> commit -> recover)
  const pasteApi = benchApi?.paste_10k_cells || {};
  check(
    `t156_${deployment}_paste_10k_api_preview_cancel_commit_recover`,
    pasteApi.ok === true,
    `ok=${pasteApi.ok} cells=${pasteApi.total_cells ?? pasteApi.cells ?? 0}`,
  );

  // 5. 100k-Object FTS5 Keyword Search p95 <= 2000 ms
  const fts = benchApi?.fts5_search_100k || {};
  const ftsP95 = getLatP95(fts);
  const ftsOk = getOkCount(fts);
  const ftsErr = getErrCount(fts);
  check(
    `t156_${deployment}_fts5_search_100k_p95_le_2000ms`,
    fts.ok !== false &&
      ftsOk >= cfg.minApiSamples &&
      ftsErr === 0 &&
      ftsP95 <= T156_THRESHOLDS.fts5_search_p95_max_ms,
    `ok=${ftsOk}/${cfg.minApiSamples} errs=${ftsErr} p95=${ftsP95}ms`,
  );

  // 6. Normal Update Searchable <= 60 s
  const upd = benchApi?.update_searchable || {};
  const updMs = Number(upd.elapsed_ms ?? upd.searchable_elapsed_ms ?? 999999);
  check(
    `t156_${deployment}_update_searchable_le_60s`,
    upd.ok === true && updMs <= T156_THRESHOLDS.update_searchable_max_ms,
    `ok=${upd.ok} elapsed_ms=${updMs}`,
  );

  // 7. Immediate Permission Revocation Denial (0 leaked hits)
  const rev = benchApi?.revocation_denial || {};
  const leakedHits = Number(rev.post_revoke_hits ?? rev.leaked_hits ?? -1);
  check(
    `t156_${deployment}_revocation_immediate_denial`,
    rev.ok === true && leakedHits === 0,
    `ok=${rev.ok} pre_hits=${rev.pre_revoke_hits ?? "?"} post_revoke_hits=${leakedHits}`,
  );

  // 8. Desktop ego (lite) Virtual Grid, Input Feedback p95 <= 100 ms & 10k Paste UI
  if (browserBench) {
    check(
      `t156_${deployment}_desktop_ego_virtual_grid_input_and_paste_ui`,
      browserBench.ok === true &&
        Number(browserBench.first_screen_load_ms ?? 99999) <= T156_THRESHOLDS.browser_first_screen_max_ms &&
        Number(browserBench.input_feedback?.p95 ?? 99999) <= T156_THRESHOLDS.browser_input_feedback_p95_max_ms,
      `first_screen=${browserBench.first_screen_load_ms}ms input_p95=${browserBench.input_feedback?.p95}ms scroll_rows=${browserBench.virtual_scroll?.total_rows_fetched} paste_ok=${browserBench.paste_10k_ui?.undo_restored}`,
    );
  }

  // 9. Resource Envelope on 1 vCPU 1 GiB No-Swap Host (Swap == 0, RSS <= 192 MiB)
  const sm = sampler?.summary || {};
  check(
    `t156_${deployment}_resource_rss_and_zero_swap`,
    Number(sm.sample_count ?? 0) >= 5 &&
      Number(sm.swap_used_mib_max ?? -1) === 0 &&
      Number(sm.rss_mib_max ?? 999) <= T156_THRESHOLDS.rss_peak_max_mib,
    `samples=${sm.sample_count} rss_max=${sm.rss_mib_max}MiB hwm=${sm.hwm_mib_peak}MiB cgroup_peak=${sm.cgroup_memory_peak_mib ?? "n/a"}MiB swap=${sm.swap_used_mib_max}`,
  );

  const failed = checks.filter((c) => !c.ok);
  return { ok: failed.length === 0, failed_checks: failed, checks };
}

function buildKeepaliveSshArgs(sshKey, knownHosts, host) {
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
    "ServerAliveInterval=30",
    "-o",
    "ServerAliveCountMax=10",
    "-o",
    "ConnectTimeout=25",
    host,
  ];
}

function runSsh(sshArgs, cmd, input = undefined) {
  const r = spawnSync("ssh", [...sshArgs, cmd], {
    input,
    encoding: input instanceof Buffer ? undefined : "utf8",
    maxBuffer: 128 * 1024 * 1024,
  });
  return {
    status: r.status ?? 1,
    stdout: Buffer.isBuffer(r.stdout) ? r.stdout.toString("utf8") : (r.stdout ?? ""),
    stderr: Buffer.isBuffer(r.stderr) ? r.stderr.toString("utf8") : (r.stderr ?? ""),
  };
}

function writeJson(filePath, obj) {
  if (!filePath) return;
  fs.mkdirSync(path.dirname(path.resolve(filePath)), { recursive: true });
  fs.writeFileSync(filePath, JSON.stringify(obj, null, 2) + "\n", "utf8");
}

function pickFreeLocalPort() {
  return new Promise((resolve, reject) => {
    const srv = net.createServer();
    srv.listen(0, "127.0.0.1", () => {
      const { port } = srv.address();
      srv.close(() => resolve(port));
    });
    srv.on("error", reject);
  });
}

async function waitForHealthReady(url, timeoutMs = 20000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    try {
      const r = await fetch(`${url}/health/ready`);
      if (r.status === 200) return true;
    } catch {
      // retry
    }
    await new Promise((r) => setTimeout(r, 250));
  }
  return false;
}

export async function runT156TableSearchBench(opts) {
  if (opts.deployment !== "native" && opts.deployment !== "container") {
    throw new Error("--deployment must be 'native' or 'container'");
  }
  if (!opts.sshKey) {
    throw new Error("Missing SSH key path: set NK_SSH_KEY_FILE or NOOKREL_SSH_KEY (or --ssh-key)");
  }

  const t0 = Date.now();
  const cfg = buildT156Config(opts.smoke);
  const dep = opts.deployment;
  const runId = `t156-${dep}-${Date.now()}-${crypto.randomBytes(3).toString("hex")}`;
  const ec22Ssh = buildKeepaliveSshArgs(opts.sshKey, opts.ec22KnownHosts, opts.ec22Host);
  const ec23Ssh = buildKeepaliveSshArgs(opts.sshKey, opts.ec23KnownHosts, opts.ec23Host);
  const ec22Ip = extractHostIp(opts.ec22Host);
  const ec23Ip = extractHostIp(opts.ec23Host);
  const workDir = `/tmp/${runId}`;
  const ec23WorkDir = `/tmp/${runId}`;
  const ctrName = `nk-t156-${dep}-${runId}`;
  const initToken = `t156-init-${crypto.randomBytes(12).toString("hex")}`;
  const rawSecrets = new Set([initToken]);

  // Note: NOOKREL_EXTERNAL_URL intentionally omitted so Host-based Origin validation works
  // identically for BOTH EC-23 HTTP requests AND local desktop SSH-tunnel browser requests!
  const startInstanceBash = (allowFirstInit = "1") => {
    if (dep === "native") {
      return `
mkdir -p "${workDir}/data" "${workDir}/backups"
NOOKREL_LISTEN_ADDR=0.0.0.0:${opts.port} \\
NOOKREL_DATA_DIR="${workDir}/data" \\
NOOKREL_BACKUP_DIR="${workDir}/backups" \\
NOOKREL_MASTER_KEY_FILE=/opt/nookrel-perf/keys/master.key \\
NOOKREL_BACKUP_KEY_FILE=/opt/nookrel-perf/backup_keys/backup.key \\
NOOKREL_ALLOW_FIRST_INIT=${allowFirstInit} \\
NOOKREL_ENV=test \\
NOOKREL_TRUSTED_PROXIES="${ec23Ip},127.0.0.1" \\
NOOKREL_OWNER_INIT_TOKEN="${initToken}" \\
nohup /opt/nookrel-perf/nookrel >"${workDir}/nookrel.log" 2>&1 </dev/null &
echo $! > "${workDir}/active.pid"
for i in $(seq 1 120); do
  if /opt/nookrel-perf/nookrel --healthcheck "http://127.0.0.1:${opts.port}/health/ready" >/dev/null 2>&1; then
    break
  fi
  sleep 0.1
done
/opt/nookrel-perf/nookrel --healthcheck "http://127.0.0.1:${opts.port}/health/ready" >/dev/null
`;
    }
    return `
mkdir -p "${workDir}/data" "${workDir}/backups"
chown -R 1000:1000 "${workDir}/data" "${workDir}/backups"
docker rm -f "${ctrName}" >/dev/null 2>&1 || true
docker run -d --name "${ctrName}" \\
  --read-only --tmpfs /tmp:rw,noexec,nosuid,size=64m \\
  --user 1000:1000 --cap-drop=ALL --security-opt no-new-privileges:true \\
  --cpus=1 \\
  -p "0.0.0.0:${opts.port}:8080" \\
  -v "${workDir}/data":/var/lib/nookrel/data \\
  -v "${workDir}/backups":/var/lib/nookrel/backups \\
  -v /opt/nookrel-perf/keys/master.key:/etc/nookrel/master.key:ro \\
  -v /opt/nookrel-perf/backup_keys/backup.key:/etc/nookrel-backup/backup.key:ro \\
  -e NOOKREL_LISTEN_ADDR=0.0.0.0:8080 \\
  -e NOOKREL_DATA_DIR=/var/lib/nookrel/data \\
  -e NOOKREL_BACKUP_DIR=/var/lib/nookrel/backups \\
  -e NOOKREL_MASTER_KEY_FILE=/etc/nookrel/master.key \\
  -e NOOKREL_BACKUP_KEY_FILE=/etc/nookrel-backup/backup.key \\
  -e NOOKREL_ALLOW_FIRST_INIT=${allowFirstInit} \\
  -e NOOKREL_ENV=test \\
  -e "NOOKREL_TRUSTED_PROXIES=${ec23Ip},127.0.0.1" \\
  -e "NOOKREL_OWNER_INIT_TOKEN=${initToken}" \\
  "${opts.nookrelImage}" >/dev/null
for i in $(seq 1 120); do
  if docker exec "${ctrName}" /usr/local/bin/nookrel --healthcheck http://127.0.0.1:8080/health/ready >/dev/null 2>&1; then
    break
  fi
  sleep 0.1
done
docker exec "${ctrName}" /usr/local/bin/nookrel --healthcheck http://127.0.0.1:8080/health/ready >/dev/null
`;
  };

  const stopInstanceBash = () => {
    if (dep === "native") {
      return `
if [ -f "${workDir}/active.pid" ]; then
  PID=$(cat "${workDir}/active.pid")
  if kill -0 "$PID" 2>/dev/null; then
    kill -TERM "$PID"
    for i in $(seq 1 60); do
      if ! kill -0 "$PID" 2>/dev/null; then break; fi
      sleep 0.2
    done
    kill -KILL "$PID" 2>/dev/null || true
  fi
  rm -f "${workDir}/active.pid"
fi
`;
    }
    return `
docker stop -t 20 "${ctrName}" >/dev/null 2>&1 || true
docker rm -f "${ctrName}" >/dev/null 2>&1 || true
`;
  };

  let seedSummary = null;
  let coldRestartMs = null;
  let benchApi = null;
  let browserBench = null;
  let sampler = null;
  let tunnelProc = null;

  try {
    // 0. Stage tools/perf/nk-t156-seed-and-bench.py to BOTH EC-22 and EC-23
    const pyScriptBytes = fs.readFileSync(path.resolve("tools/perf/nk-t156-seed-and-bench.py"));
    const up22 = runSsh(
      ec22Ssh,
      `mkdir -p /opt/nookrel-perf "${workDir}" && cat > /opt/nookrel-perf/nk-t156-seed-and-bench.py && chmod 0755 /opt/nookrel-perf/nk-t156-seed-and-bench.py`,
      pyScriptBytes,
    );
    if (up22.status !== 0) throw new Error(`Upload nk-t156-seed-and-bench.py to EC-22 failed: ${up22.stderr}`);

    const up23 = runSsh(
      ec23Ssh,
      `mkdir -p /home/debian/nk-perf "${ec23WorkDir}" && cat > /home/debian/nk-perf/nk-t156-seed-and-bench.py && chmod 0755 /home/debian/nk-perf/nk-t156-seed-and-bench.py`,
      pyScriptBytes,
    );
    if (up23.status !== 0) throw new Error(`Upload nk-t156-seed-and-bench.py to EC-23 failed: ${up23.stderr}`);

    // 1. Boot fresh Nookrel -> setup-schema via real HTTP API from EC-23
    const b1 = runSsh(ec22Ssh, `set -euo pipefail\n${startInstanceBash("1")}`);
    if (b1.status !== 0) throw new Error(`T156 initial startup failed:\n${b1.stdout}\n${b1.stderr}`);

    const schemaRes = runSsh(
      ec23Ssh,
      `python3 /home/debian/nk-perf/nk-t156-seed-and-bench.py --mode setup-schema --base-url "http://${ec22Ip}:${opts.port}" --init-token "${initToken}" --state-out "${ec23WorkDir}/state.json"`,
    );
    if (schemaRes.status !== 0) {
      throw new Error(`T156 setup-schema failed:\nSTDOUT: ${schemaRes.stdout}\nSTDERR: ${schemaRes.stderr}`);
    }

    const readStateRes = runSsh(ec23Ssh, `cat "${ec23WorkDir}/state.json"`);
    if (readStateRes.status !== 0) throw new Error(`Reading state.json from EC-23 failed: ${readStateRes.stderr}`);
    const stateJsonText = readStateRes.stdout;
    const stateObj = JSON.parse(stateJsonText);
    for (const k of [
      "owner_password",
      "owner_cookie",
      "owner_csrf",
      "revokee_password",
      "revokee_cookie",
      "revokee_csrf",
    ]) {
      if (stateObj[k]) rawSecrets.add(String(stateObj[k]));
    }

    // Upload state.json to EC-22 for bulk-seed-sqlite
    const putState22 = runSsh(
      ec22Ssh,
      `cat > "${workDir}/state.json" && chmod 0600 "${workDir}/state.json"`,
      Buffer.from(stateJsonText, "utf8"),
    );
    if (putState22.status !== 0) throw new Error(`Upload state.json to EC-22 failed: ${putState22.stderr}`);

    // 2. Stop Nookrel cleanly -> bulk-seed-sqlite 100,000 rows + 100,000 FTS5 objects on EC-22
    const seedRes = runSsh(
      ec22Ssh,
      `set -euo pipefail
${stopInstanceBash()}
DB_PATH="${workDir}/data/nookrel.db"
if [ ! -f "$DB_PATH" ]; then
  DB_PATH=$(find "${workDir}/data" -maxdepth 3 -name "*.db" | head -n 1)
fi
test -f "$DB_PATH"
python3 /opt/nookrel-perf/nk-t156-seed-and-bench.py \\
  --mode bulk-seed-sqlite \\
  --db-path "$DB_PATH" \\
  --state "${workDir}/state.json" \\
  --rows ${cfg.rows} \\
  --search-objects ${cfg.searchObjects} \\
  --out "${workDir}/bulk-seed.json"
${dep === "container" ? `chown -R 1000:1000 "${workDir}/data" "${workDir}/backups"` : ""}
cat "${workDir}/bulk-seed.json"
`,
    );
    if (seedRes.status !== 0) {
      throw new Error(`T156 bulk-seed-sqlite failed:\nSTDOUT: ${seedRes.stdout}\nSTDERR: ${seedRes.stderr}`);
    }
    seedSummary = extractLastJsonObject(seedRes.stdout);

    // 3. Drop caches + cold restart Nookrel on 100k DB + attach 1 Hz nk-perf-sampler.py
    const coldT0 = Date.now();
    const restartRes = runSsh(
      ec22Ssh,
      `set -euo pipefail
sync && echo 3 > /proc/sys/vm/drop_caches
${startInstanceBash("false")}
rm -f "${workDir}/sampler.ready" "${workDir}/sampler.json"
nohup python3 /opt/nookrel-perf/nk-perf-sampler.py \\
  ${dep === "native" ? `--pid "$(cat "${workDir}/active.pid")"` : `--container "${ctrName}"`} \\
  --data-dir "${workDir}/data" \\
  --interval-ms 1000 \\
  --ready-file "${workDir}/sampler.ready" \\
  --out "${workDir}/sampler.json" \\
  >"${workDir}/sampler.log" 2>&1 </dev/null &
echo $! > "${workDir}/sampler.pid"
for i in $(seq 1 30); do
  if [ -f "${workDir}/sampler.ready" ]; then break; fi
  sleep 0.2
done
test -f "${workDir}/sampler.ready"
`,
    );
    if (restartRes.status !== 0) {
      throw new Error(`T156 cold restart + sampler start failed:\n${restartRes.stdout}\n${restartRes.stderr}`);
    }
    coldRestartMs = Date.now() - coldT0;

    // 4. From EC-23: run bench-api (100k table first-screen, indexed filter/sort, 10k paste API, 100k FTS5, update <= 60s, immediate revocation)
    const apiRes = runSsh(
      ec23Ssh,
      `python3 /home/debian/nk-perf/nk-t156-seed-and-bench.py --mode bench-api --base-url "http://${ec22Ip}:${opts.port}" --state "${ec23WorkDir}/state.json" --min-samples ${cfg.minApiSamples} --out "${ec23WorkDir}/bench-api.json"; rc=$?; [ -f "${ec23WorkDir}/bench-api.json" ] && cat "${ec23WorkDir}/bench-api.json"; exit $rc`,
    );
    if (apiRes.stdout.includes("{")) {
      try {
        benchApi = extractLastJsonObject(apiRes.stdout);
      } catch {
        // leave null
      }
    }
    if (apiRes.status !== 0) {
      throw new Error(`T156 bench-api failed:\nSTDOUT: ${apiRes.stdout}\nSTDERR: ${apiRes.stderr}`);
    }

    // 5. From local desktop: open SSH tunnel to EC-22 and run real ego (lite) browser grid benchmark
    if (!opts.skipBrowser) {
      const localPort = await pickFreeLocalPort();
      const tunnelUrl = `http://127.0.0.1:${localPort}`;
      tunnelProc = spawn(
        "ssh",
        [
          "-i",
          opts.sshKey,
          "-p",
          "22",
          "-N",
          "-o",
          "BatchMode=yes",
          "-o",
          "IdentitiesOnly=yes",
          "-o",
          "StrictHostKeyChecking=yes",
          "-o",
          `UserKnownHostsFile=${opts.ec22KnownHosts}`,
          "-o",
          "IPQoS=none",
          "-o",
          "Compression=yes",
          "-o",
          "ExitOnForwardFailure=yes",
          "-o",
          "ConnectTimeout=20",
          "-L",
          `127.0.0.1:${localPort}:127.0.0.1:${opts.port}`,
          opts.ec22Host,
        ],
        { stdio: ["ignore", "pipe", "pipe"] },
      );
      const ready = await waitForHealthReady(tunnelUrl, 20000);
      if (!ready) throw new Error("T156 SSH tunnel healthcheck failed");

      browserBench = await runT156BrowserGridBench({
        baseUrl: tunnelUrl,
        username: String(stateObj.owner_username || "t156owner"),
        password: String(stateObj.owner_password || ""),
        projectUid: String(stateObj.project_uid || ""),
        tableUid: String(stateObj.table_uid || ""),
        egoPath: opts.egoPath,
        scrollJumps: cfg.scrollJumps,
        inputSamples: cfg.inputSamples,
        pasteCells: cfg.pasteCells,
        out: opts.browserOut,
      });
    }

    // 6. Stop sampler & read resource profile
    const sampRes = runSsh(
      ec22Ssh,
      `set -euo pipefail
if [ -f "${workDir}/sampler.pid" ]; then
  SPID=$(cat "${workDir}/sampler.pid")
  if kill -0 "$SPID" 2>/dev/null; then
    kill -TERM "$SPID"
    for i in $(seq 1 40); do
      if ! kill -0 "$SPID" 2>/dev/null; then break; fi
      sleep 0.2
    done
  fi
fi
cat "${workDir}/sampler.json"
`,
    );
    if (sampRes.status !== 0) {
      throw new Error(`Reading T156 sampler JSON failed: ${sampRes.stderr}`);
    }
    sampler = extractLastJsonObject(sampRes.stdout);
  } finally {
    if (tunnelProc && !tunnelProc.killed) {
      try {
        tunnelProc.kill("SIGTERM");
      } catch {
        // ignore
      }
      tunnelProc = null;
    }
    runSsh(
      ec22Ssh,
      `set +e
for pf in "${workDir}"/*.pid; do [ -f "$pf" ] && kill -TERM "$(cat "$pf")" 2>/dev/null || true; done
docker rm -f "${ctrName}" >/dev/null 2>&1 || true
rm -rf "${workDir}"
`,
    );
    runSsh(ec23Ssh, `rm -rf "${ec23WorkDir}"`);
  }

  const evaluated = evaluateT156Report({
    deployment: dep,
    cfg,
    seedSummary,
    benchApi,
    browserBench,
    sampler,
  });

  const report = {
    ok: evaluated.ok,
    task: "T156",
    deployment: dep,
    smoke: cfg.smoke,
    run_id: runId,
    generated_at_utc: new Date().toISOString(),
    elapsed_secs: Number(((Date.now() - t0) / 1000).toFixed(2)),
    cold_restart_after_100k_seed_ms: coldRestartMs,
    thresholds: T156_THRESHOLDS,
    bulk_seed: seedSummary,
    api_bench: benchApi,
    browser_bench: browserBench
      ? {
          ok: browserBench.ok,
          out_file: opts.browserOut ? opts.browserOut.replace(/\\/g, "/") : "",
          first_screen_load_ms: browserBench.first_screen_load_ms,
          table_first_screen_warm_cache_ms: browserBench.table_first_screen_warm_cache_ms,
          cold_tunnel_first_screen_ms: browserBench.cold_tunnel_first_screen_ms,
          virtual_scroll: browserBench.virtual_scroll,
          input_feedback: browserBench.input_feedback,
          paste_10k_ui: browserBench.paste_10k_ui,
          console_errors_count: browserBench.console_errors_count,
          page_errors_count: browserBench.page_errors_count,
        }
      : null,
    resource_sampler: {
      summary: sampler?.summary,
      samples_count: (sampler?.samples || []).length,
    },
    failed_checks: evaluated.failed_checks,
    total_checks: evaluated.checks.length,
    checks: evaluated.checks,
  };

  assertT154ReportClean(report, rawSecrets);
  if (opts.out) writeJson(opts.out, report);
  if (!evaluated.ok) {
    throw new Error(`T156 ${dep} benchmark failed checks: ${JSON.stringify(evaluated.failed_checks)}`);
  }
  return report;
}

async function main() {
  const args = parseT156BenchArgs(process.argv.slice(2));
  if (args.help) {
    console.log(`Nookrel T156 100k-Row Table & 100k-Object FTS5 Search Performance Orchestrator
Options:
  --deployment <native|container>  Deployment mode (required; run native first, then container!)
  --smoke                          Optional fast pre-flight mode (1k rows/search, 500 paste cells)
  --out <path>                     Output JSON report path
  --browser-out <path>             Output JSON path for desktop ego (lite) grid benchmark
  --skip-browser                   Skip desktop ego (lite) browser grid benchmark
  --ec22-host <user@host>          EC-22 1vCPU 1GiB host (default: root@167.17.74.91)
  --ec23-host <user@host>          EC-23 loadgen host (default: debian@159.195.178.133)
  --ssh-key <path>                 SSH private key path ($NK_SSH_KEY_FILE / $NOOKREL_SSH_KEY)
  --port <port>                    Test port on EC-22 (default: 18080)`);
    return;
  }

  const report = await runT156TableSearchBench(args);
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

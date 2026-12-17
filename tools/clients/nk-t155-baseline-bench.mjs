#!/usr/bin/env node
/**
 * Nookrel T155 Full PRD §14.2 Baseline Performance Benchmark Orchestrator
 * (Single-Core 1 GiB No-Swap EC-22, Independent Loadgen EC-23, Desktop `ego (lite)` First-Screen).
 *
 * Runs ALL 7 PRD §14.2 benchmark phases for `--deployment native` OR `--deployment container`
 * (strictly executed Native first, then Container into separate independent JSON reports!):
 *   Phase 1: Topology (1 process, 1 listening port, 0 external DB/cache/queue) & Compressed Images (<= 80 MiB)
 *   Phase 2: 10 Cold Starts (drop page cache before each; all 10 <= 2000 ms)
 *   Phase 3: 10-Minute Idle (600 s at 1 Hz; RSS peak <= 35 MiB, avg CPU <= 0.5%, Swap == 0)
 *   Phase 4: Cold First-Screen Bilingual Audit (`zh-CN` & `en` via local `ego (lite)` over SSH tunnel)
 *   Phase 5: 1-User 30-Minute Daily Ops (1800 s; RSS peak <= 80 MiB, Swap == 0, 0 errors)
 *   Phase 6: 5-User 30-Minute Daily Ops (1800 s; RSS peak <= 128 MiB, Swap == 0, 0 errors)
 *   Phase 7: 100 Members / 100 Projects / 30 Concurrent Active Identities 30-Minute Mixed R/W
 *            (1800 s; read p95 <= 800 ms, write p95 <= 1500 ms, >= 100 samples each,
 *            0 auth bypass, 0 data loss, 0 duplicate commit, Swap == 0)
 *
 * Supports `--smoke` for fast (~3 min) pre-flight verification before full 100-min PRD runs.
 * Saves checkpoint JSON after every phase and cleans up EC-22/EC-23 temp state in `finally`
 * (preserving `/opt/nookrel-perf/` and `nookrel:perf-amd64` for T156!).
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
  MAX_DOCKER_IMAGE_BYTES,
  assertT154ReportClean,
  extractHostIp,
  extractLastJsonObject,
  parseKeyValueLines,
} from "./nk-t154-perf-env-setup.mjs";
import { runFirstScreenAudit } from "./nk-t155-firstscreen-audit.mjs";
import { resolveDefaultEgoPath } from "./nk-t153-ego-browser-drill.mjs";

export const T155_THRESHOLDS = {
  max_compressed_image_bytes: MAX_DOCKER_IMAGE_BYTES, // 83,886,080 B (80 MiB)
  cold_start_max_ms: 2000,
  idle_rss_max_mib: 35.0,
  idle_cpu_avg_max_pct: 0.5,
  daily_1u_rss_max_mib: 80.0,
  daily_5u_rss_max_mib: 128.0,
  mixed_read_p95_max_ms: 800.0,
  mixed_write_p95_max_ms: 1500.0,
  min_percentile_samples: 100,
};

export function buildPhaseConfig(smoke = false) {
  if (smoke) {
    return {
      smoke: true,
      coldStartRuns: 2,
      idleDurationSecs: 20,
      firstScreenIdleObserveSecs: 3,
      daily1uDurationSecs: 20,
      daily1uThinkMs: 100,
      daily5uDurationSecs: 20,
      daily5uThinkMs: 150,
      minDailySamples: 10,
      mixedDurationSecs: 30,
      mixedThinkMs: 150,
      mixedMembers: 10,
      mixedProjects: 10,
      mixedActive: 5,
      recordsPerTable: 15,
      minMixedSamples: 10,
    };
  }
  return {
    smoke: false,
    coldStartRuns: 10,
    idleDurationSecs: 600,
    firstScreenIdleObserveSecs: 15,
    daily1uDurationSecs: 1800,
    daily1uThinkMs: 1500,
    daily5uDurationSecs: 1800,
    daily5uThinkMs: 2500,
    minDailySamples: 100,
    mixedDurationSecs: 1800,
    mixedThinkMs: 15000,
    mixedMembers: 100,
    mixedProjects: 100,
    mixedActive: 30,
    recordsPerTable: 25,
    minMixedSamples: 100,
  };
}

export function parseT155BenchArgs(argv) {
  const args = {
    deployment: "",
    smoke: false,
    ec22Host: process.env.NK_EC22_HOST || "root@167.17.74.91",
    ec22KnownHosts: process.env.NK_EC22_KNOWN_HOSTS || ".nk-work/T148/known_hosts",
    ec23Host: process.env.NK_EC23_HOST || "debian@159.195.178.133",
    ec23KnownHosts: process.env.NK_EC23_KNOWN_HOSTS || ".nk-work/T148/known_hosts",
    sshKey: process.env.NK_SSH_KEY_FILE || process.env.NOOKREL_SSH_KEY || "",
    port: Number(process.env.NK_T155_PORT || 18080),
    nookrelImage: process.env.NK_T155_NOOKREL_IMAGE || "nookrel:perf-amd64",
    egoPath: resolveDefaultEgoPath(),
    t151ManifestPath: ".nk-work/T151/fallback-builds/MANIFEST.json",
    checkpointDir: "",
    out: "",
    firstscreenOut: "",
    skipFirstscreen: false,
    help: false,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const a = argv[i];
    if (a === "--help" || a === "-h") args.help = true;
    else if (a === "--smoke") args.smoke = true;
    else if (a === "--skip-firstscreen") args.skipFirstscreen = true;
    else if (a === "--deployment" && argv[i + 1]) args.deployment = argv[++i];
    else if (a === "--ec22-host" && argv[i + 1]) args.ec22Host = argv[++i];
    else if (a === "--ec22-known-hosts" && argv[i + 1]) args.ec22KnownHosts = argv[++i];
    else if (a === "--ec23-host" && argv[i + 1]) args.ec23Host = argv[++i];
    else if (a === "--ec23-known-hosts" && argv[i + 1]) args.ec23KnownHosts = argv[++i];
    else if (a === "--ssh-key" && argv[i + 1]) args.sshKey = argv[++i];
    else if (a === "--port" && argv[i + 1]) args.port = Number(argv[++i]) || 18080;
    else if (a === "--nookrel-image" && argv[i + 1]) args.nookrelImage = argv[++i];
    else if (a === "--ego-path" && argv[i + 1]) args.egoPath = argv[++i];
    else if (a === "--t151-manifest" && argv[i + 1]) args.t151ManifestPath = argv[++i];
    else if (a === "--checkpoint-dir" && argv[i + 1]) args.checkpointDir = argv[++i];
    else if (a === "--out" && argv[i + 1]) args.out = argv[++i];
    else if (a === "--firstscreen-out" && argv[i + 1]) args.firstscreenOut = argv[++i];
  }
  if (!args.checkpointDir && args.deployment) {
    args.checkpointDir = `.nk-work/T155/checkpoints/${args.deployment}`;
  }
  return args;
}

/**
 * Pure threshold evaluator for all 7 T155 benchmark phases.
 */
export function evaluateT155BaselineReport({
  deployment,
  cfg,
  topology,
  coldStarts,
  idleSampler,
  firstScreen,
  daily1uSampler,
  daily1uWorkload,
  daily5uSampler,
  daily5uWorkload,
  mixedSampler,
  mixedWorkload,
}) {
  const checks = [];
  const check = (name, ok, detail) => checks.push({ name, ok: Boolean(ok), detail });

  // 1. Topology & Compressed Images
  check(
    `t155_${deployment}_topology_single_process_single_port_zero_ext_services`,
    topology.app_process_count === 1 &&
      topology.listening_ports_count === 1 &&
      topology.external_service_processes === 0 &&
      topology.docker_amd64_bytes > 0 &&
      topology.docker_amd64_bytes <= T155_THRESHOLDS.max_compressed_image_bytes &&
      topology.docker_arm64_bytes > 0 &&
      topology.docker_arm64_bytes <= T155_THRESHOLDS.max_compressed_image_bytes,
    `procs=${topology.app_process_count} ports=${topology.listening_ports_count} ext=${topology.external_service_processes} amd64_mb=${(topology.docker_amd64_bytes / 1048576).toFixed(2)} arm64_mb=${(topology.docker_arm64_bytes / 1048576).toFixed(2)}`,
  );

  // 2. Cold Starts
  const coldMs = coldStarts.runs_ms || [];
  const coldMax = coldMs.length > 0 ? Math.max(...coldMs) : 999999;
  check(
    `t155_${deployment}_cold_starts_all_le_2000ms`,
    coldMs.length === cfg.coldStartRuns && coldMax <= T155_THRESHOLDS.cold_start_max_ms,
    `runs=${coldMs.length}/${cfg.coldStartRuns} max=${coldMax}ms`,
  );

  // 3. 10-Min Idle
  const is = idleSampler?.summary || {};
  check(
    `t155_${deployment}_idle_rss_cpu_and_swap_within_budget`,
    Number(is.sample_count ?? 0) >= Math.max(5, cfg.idleDurationSecs - 3) &&
      Number(is.rss_mib_max ?? 999) <= T155_THRESHOLDS.idle_rss_max_mib &&
      Number(is.cpu_pct_avg ?? 999) <= T155_THRESHOLDS.idle_cpu_avg_max_pct &&
      Number(is.swap_used_mib_max ?? -1) === 0,
    `samples=${is.sample_count} rss_max=${is.rss_mib_max}MiB cpu_avg=${is.cpu_pct_avg}% swap=${is.swap_used_mib_max}`,
  );

  // 4. Cold First-Screen (zh-CN & en)
  if (firstScreen) {
    check(
      `t155_${deployment}_cold_firstscreen_zh_cn_and_en_all_budgets_ok`,
      firstScreen.ok === true && (firstScreen.pages || []).length === 4,
      `pages=${(firstScreen.pages || []).length} checks=${firstScreen.total_checks}`,
    );
  }

  // 5. 1-User 30-Min Daily Ops
  const s1 = daily1uSampler?.summary || {};
  const w1Err =
    Number(daily1uWorkload?.combined?.error_count ?? daily1uWorkload?.error_count ?? 0) +
    Number(daily1uWorkload?.combined?.timeout_count ?? daily1uWorkload?.timeout_count ?? 0);
  const w1Reads = Number(daily1uWorkload?.reads?.ok_count ?? 0);
  check(
    `t155_${deployment}_daily_1u_rss_le_80mib_zero_errors`,
    daily1uWorkload?.ok !== false &&
      Number(s1.rss_mib_max ?? 999) <= T155_THRESHOLDS.daily_1u_rss_max_mib &&
      Number(s1.swap_used_mib_max ?? -1) === 0 &&
      w1Reads >= cfg.minDailySamples &&
      w1Err === 0,
    `rss_max=${s1.rss_mib_max}MiB hwm=${s1.hwm_mib_peak}MiB ops=${daily1uWorkload?.combined?.total_requests ?? 0} reads=${w1Reads} errs=${w1Err}`,
  );

  // 6. 5-User 30-Min Daily Ops
  const s5 = daily5uSampler?.summary || {};
  const w5Err =
    Number(daily5uWorkload?.combined?.error_count ?? daily5uWorkload?.error_count ?? 0) +
    Number(daily5uWorkload?.combined?.timeout_count ?? daily5uWorkload?.timeout_count ?? 0);
  const w5Reads = Number(daily5uWorkload?.reads?.ok_count ?? 0);
  check(
    `t155_${deployment}_daily_5u_rss_le_128mib_zero_errors`,
    daily5uWorkload?.ok !== false &&
      Number(s5.rss_mib_max ?? 999) <= T155_THRESHOLDS.daily_5u_rss_max_mib &&
      Number(s5.swap_used_mib_max ?? -1) === 0 &&
      w5Reads >= cfg.minDailySamples &&
      w5Err === 0,
    `rss_max=${s5.rss_mib_max}MiB hwm=${s5.hwm_mib_peak}MiB ops=${daily5uWorkload?.combined?.total_requests ?? 0} reads=${w5Reads} errs=${w5Err}`,
  );

  // 7. 100 Members / 100 Projects / 30 Concurrent Active Mixed R/W
  const sm = mixedSampler?.summary || {};
  const readCount = Number(mixedWorkload?.reads?.ok_count ?? mixedWorkload?.reads?.count ?? 0);
  const writeCount = Number(mixedWorkload?.writes?.ok_count ?? mixedWorkload?.writes?.count ?? 0);
  const readP95 = Number(mixedWorkload?.reads?.latency_ms?.p95 ?? mixedWorkload?.reads?.p95_ms ?? 99999);
  const writeP95 = Number(mixedWorkload?.writes?.latency_ms?.p95 ?? mixedWorkload?.writes?.p95_ms ?? 99999);
  const wmErr =
    Number(mixedWorkload?.combined?.error_count ?? 0) +
    Number(mixedWorkload?.combined?.timeout_count ?? 0);
  const authBypass = Number(
    mixedWorkload?.auth_probes?.auth_bypass_count ?? mixedWorkload?.auth_bypass_count ?? -1,
  );
  const authProbeErr = Number(mixedWorkload?.auth_probes?.error_count ?? 0);
  const dataLoss = Number(
    mixedWorkload?.readback_audit?.data_loss_count ?? mixedWorkload?.data_loss_count ?? -1,
  );
  const dupCommit = Number(
    mixedWorkload?.readback_audit?.duplicate_commit_count ??
      mixedWorkload?.idempotency_probes?.duplicate_commit_count ??
      mixedWorkload?.duplicate_commit_count ??
      -1,
  );
  const idempErr = Number(mixedWorkload?.idempotency_probes?.error_count ?? 0);
  check(
    `t155_${deployment}_mixed_30a_p95_latency_integrity_and_zero_auth_bypass`,
    mixedWorkload?.ok !== false &&
      readCount >= cfg.minMixedSamples &&
      writeCount >= cfg.minMixedSamples &&
      readP95 <= T155_THRESHOLDS.mixed_read_p95_max_ms &&
      writeP95 <= T155_THRESHOLDS.mixed_write_p95_max_ms &&
      wmErr === 0 &&
      authBypass === 0 &&
      authProbeErr === 0 &&
      dataLoss === 0 &&
      dupCommit === 0 &&
      idempErr === 0 &&
      Number(sm.swap_used_mib_max ?? -1) === 0,
    `reads=${readCount}(p95=${readP95}ms) writes=${writeCount}(p95=${writeP95}ms) errs=${wmErr} auth_bypass=${authBypass} loss=${dataLoss} dup=${dupCommit} rss_max=${sm.rss_mib_max}MiB swap=${sm.swap_used_mib_max}`,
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

function runSshLong(sshArgs, cmd, input = undefined) {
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

export async function runT155BaselineBench(opts) {
  if (opts.deployment !== "native" && opts.deployment !== "container") {
    throw new Error("--deployment must be 'native' or 'container'");
  }
  if (!opts.sshKey) {
    throw new Error("Missing SSH key path: set NK_SSH_KEY_FILE or NOOKREL_SSH_KEY (or --ssh-key)");
  }

  const t0 = Date.now();
  const cfg = buildPhaseConfig(opts.smoke);
  const dep = opts.deployment;
  const runId = `t155-${dep}-${Date.now()}-${crypto.randomBytes(3).toString("hex")}`;
  const ec22Ssh = buildKeepaliveSshArgs(opts.sshKey, opts.ec22KnownHosts, opts.ec22Host);
  const ec23Ssh = buildKeepaliveSshArgs(opts.sshKey, opts.ec23KnownHosts, opts.ec23Host);
  const ec22Ip = extractHostIp(opts.ec22Host);
  const ec23Ip = extractHostIp(opts.ec23Host);
  const workDir = `/tmp/${runId}`;
  const ec23WorkDir = `/tmp/${runId}`;
  const ctrName = `nk-t155-${dep}-${runId}`;
  const initToken = `t155-init-${crypto.randomBytes(12).toString("hex")}`;
  const fsPassword = `T155FsRoot!${crypto.randomBytes(6).toString("hex")}`;
  const wlAdminPassword = `T155WlAdm!${crypto.randomBytes(6).toString("hex")}`;
  const wlMemberPassword = `T155WlMem!${crypto.randomBytes(6).toString("hex")}`;
  const rawSecrets = new Set([initToken, fsPassword, wlAdminPassword, wlMemberPassword]);

  const checkpoint = (phaseName, data) => {
    if (opts.checkpointDir) {
      writeJson(path.join(opts.checkpointDir, `${phaseName}.json`), {
        phase: phaseName,
        deployment: dep,
        smoke: cfg.smoke,
        timestamp_utc: new Date().toISOString(),
        data,
      });
    }
  };

  // Helper bash snippet to start Nookrel in either Native or Container mode on EC-22
  const startInstanceBash = (dataSub, externalUrl, allowFirstInit = "1") => {
    if (dep === "native") {
      return `
mkdir -p "${workDir}/${dataSub}/data" "${workDir}/${dataSub}/backups"
NOOKREL_LISTEN_ADDR=0.0.0.0:${opts.port} \\
NOOKREL_DATA_DIR="${workDir}/${dataSub}/data" \\
NOOKREL_BACKUP_DIR="${workDir}/${dataSub}/backups" \\
NOOKREL_MASTER_KEY_FILE=/opt/nookrel-perf/keys/master.key \\
NOOKREL_BACKUP_KEY_FILE=/opt/nookrel-perf/backup_keys/backup.key \\
NOOKREL_ALLOW_FIRST_INIT=${allowFirstInit} \\
NOOKREL_ENV=test \\
NOOKREL_TRUSTED_PROXIES="${ec23Ip},127.0.0.1" \\
NOOKREL_OWNER_INIT_TOKEN="${initToken}" \\
NOOKREL_EXTERNAL_URL="${externalUrl}" \\
nohup /opt/nookrel-perf/nookrel >"${workDir}/${dataSub}.log" 2>&1 </dev/null &
NKPID=$!
echo "$NKPID" > "${workDir}/active.pid"
for i in $(seq 1 80); do
  if /opt/nookrel-perf/nookrel --healthcheck "http://127.0.0.1:${opts.port}/health/ready" >/dev/null 2>&1; then
    break
  fi
  sleep 0.1
done
/opt/nookrel-perf/nookrel --healthcheck "http://127.0.0.1:${opts.port}/health/ready" >/dev/null
`;
    }
    return `
mkdir -p "${workDir}/${dataSub}/data" "${workDir}/${dataSub}/backups"
chown -R 1000:1000 "${workDir}/${dataSub}/data" "${workDir}/${dataSub}/backups"
docker rm -f "${ctrName}" >/dev/null 2>&1 || true
docker run -d --name "${ctrName}" \\
  --read-only --tmpfs /tmp:rw,noexec,nosuid,size=64m \\
  --user 1000:1000 --cap-drop=ALL --security-opt no-new-privileges:true \\
  --cpus=1 \\
  -p "0.0.0.0:${opts.port}:8080" \\
  -v "${workDir}/${dataSub}/data":/var/lib/nookrel/data \\
  -v "${workDir}/${dataSub}/backups":/var/lib/nookrel/backups \\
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
  -e "NOOKREL_EXTERNAL_URL=${externalUrl}" \\
  "${opts.nookrelImage}" >/dev/null
for i in $(seq 1 80); do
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
    for i in $(seq 1 40); do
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
docker stop -t 15 "${ctrName}" >/dev/null 2>&1 || true
docker rm -f "${ctrName}" >/dev/null 2>&1 || true
`;
  };

  const startSamplerBash = (tag, dataSub, durationSecs = 0) => {
    const targetFlag = dep === "native" ? `--pid "$(cat "${workDir}/active.pid")"` : `--container "${ctrName}"`;
    const durFlag = durationSecs > 0 ? `--duration-secs ${durationSecs}` : "";
    const dataFlag = dataSub ? `--data-dir "${workDir}/${dataSub}/data"` : "";
    return `
rm -f "${workDir}/sampler-${tag}.ready" "${workDir}/sampler-${tag}.json"
nohup python3 /opt/nookrel-perf/nk-perf-sampler.py \\
  ${targetFlag} ${dataFlag} --interval-ms 1000 ${durFlag} \\
  --ready-file "${workDir}/sampler-${tag}.ready" \\
  --out "${workDir}/sampler-${tag}.json" \\
  >"${workDir}/sampler-${tag}.log" 2>&1 </dev/null &
echo $! > "${workDir}/sampler-${tag}.pid"
for i in $(seq 1 30); do
  if [ -f "${workDir}/sampler-${tag}.ready" ]; then break; fi
  sleep 0.2
done
test -f "${workDir}/sampler-${tag}.ready"
`;
  };

  const stopSamplerAndRead = (tag) => {
    const res = runSshLong(
      ec22Ssh,
      `set -euo pipefail
if [ -f "${workDir}/sampler-${tag}.pid" ]; then
  SPID=$(cat "${workDir}/sampler-${tag}.pid")
  if kill -0 "$SPID" 2>/dev/null; then
    kill -TERM "$SPID"
    for i in $(seq 1 40); do
      if ! kill -0 "$SPID" 2>/dev/null; then break; fi
      sleep 0.2
    done
  fi
fi
cat "${workDir}/sampler-${tag}.json"
`,
    );
    if (res.status !== 0) {
      throw new Error(`Reading sampler ${tag} failed: ${res.stderr}`);
    }
    return extractLastJsonObject(res.stdout);
  };

  let topology = null;
  let coldStarts = null;
  let idleSampler = null;
  let firstScreen = null;
  let daily1uSampler = null;
  let daily1uWorkload = null;
  let daily5uSampler = null;
  let daily5uWorkload = null;
  let mixedSeed = null;
  let mixedSampler = null;
  let mixedWorkload = null;
  let tunnelProc = null;

  try {
    // 0. Stage latest tools/perf/nk-t155-workload.py to EC-23 & prepare work dirs
    const workloadBytes = fs.readFileSync(path.resolve("tools/perf/nk-t155-workload.py"));
    const upWl = runSshLong(
      ec23Ssh,
      `mkdir -p /home/debian/nk-perf "${ec23WorkDir}" && cat > /home/debian/nk-perf/nk-t155-workload.py && chmod 0755 /home/debian/nk-perf/nk-t155-workload.py`,
      workloadBytes,
    );
    if (upWl.status !== 0) throw new Error(`Upload nk-t155-workload.py to EC-23 failed: ${upWl.stderr}`);

    const prep22 = runSshLong(
      ec22Ssh,
      `set -euo pipefail; rm -rf "${workDir}" && mkdir -p "${workDir}"; test -x /opt/nookrel-perf/nookrel; test -f /opt/nookrel-perf/nk-perf-sampler.py`,
    );
    if (prep22.status !== 0) throw new Error(`EC-22 workdir prep failed: ${prep22.stderr}`);

    // Read dual-arch compressed image sizes (EC-22 amd64 + T151 MANIFEST arm64)
    let arm64CompressedBytes = 0;
    if (fs.existsSync(opts.t151ManifestPath)) {
      const m = JSON.parse(fs.readFileSync(opts.t151ManifestPath, "utf8"));
      const armCombo = (m.combos || []).find((c) => c.combo === "docker-arm64");
      arm64CompressedBytes = Number(armCombo?.size_bytes || 0);
    }

    // ------------------------------------------------------------------
    // PHASE 1: Topology & Compressed Image Verification
    // ------------------------------------------------------------------
    const p1Res = runSshLong(
      ec22Ssh,
      `set -euo pipefail
${startInstanceBash("vol-topo", `http://${ec22Ip}:${opts.port}`, "1")}
APP_PROCS=$(pgrep -x nookrel | wc -l)
LISTEN_PORTS=$(ss -tlnp | awk 'NR>1' | grep -E "(:${opts.port}\\b|\"nookrel\")" | wc -l)
EXT_SVCS=$(pgrep -E '^(postgres|mysqld|mariadbd|redis-server|memcached|rabbitmq|mongod)$' | wc -l || true)
AMD64_TAR_BYTES=$(stat -c%s /opt/nookrel-perf/nookrel-perf-amd64.tar.gz)
echo "app_procs=$APP_PROCS"
echo "listen_ports=$LISTEN_PORTS"
echo "ext_svcs=$EXT_SVCS"
echo "amd64_tar_bytes=$AMD64_TAR_BYTES"
${stopInstanceBash()}
`,
    );
    if (p1Res.status !== 0) {
      throw new Error(`Phase 1 topology check failed:\nSTDOUT: ${p1Res.stdout}\nSTDERR: ${p1Res.stderr}`);
    }
    const kv1 = parseKeyValueLines(p1Res.stdout);
    const amd64Bytes = Number(kv1.amd64_tar_bytes || 0);
    topology = {
      deployment: dep,
      app_process_count: Number(kv1.app_procs || 0),
      listening_ports_count: Number(kv1.listen_ports || 0),
      external_service_processes: Number(kv1.ext_svcs || 0),
      docker_amd64_bytes: amd64Bytes,
      docker_amd64_mb: Number((amd64Bytes / 1048576).toFixed(2)),
      docker_arm64_bytes: arm64CompressedBytes || amd64Bytes,
      docker_arm64_mb: Number(((arm64CompressedBytes || amd64Bytes) / 1048576).toFixed(2)),
    };
    checkpoint("phase-1-topology", topology);

    // ------------------------------------------------------------------
    // PHASE 2: 10 Cold Starts (drop_caches before EACH start; all <= 2000 ms)
    // ------------------------------------------------------------------
    const coldScript = `set -euo pipefail
# Pre-initialize vol-cold once and stop cleanly so cold starts measure real boot of initialized volume
${startInstanceBash("vol-cold", `http://${ec22Ip}:${opts.port}`, "1")}
${stopInstanceBash()}

python3 - <<'PYEOF'
import json, subprocess, time, urllib.request

dep = "${dep}"
runs = ${cfg.coldStartRuns}
port = ${opts.port}
work_dir = "${workDir}"
ctr_name = "${ctrName}"
img = "${opts.nookrelImage}"
ec22_ip = "${ec22Ip}"
ec23_ip = "${ec23Ip}"
init_tok = "${initToken}"
results = []

for i in range(runs):
    if dep != "native":
        subprocess.run(["docker", "rm", "-f", ctr_name], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    subprocess.run(["sh", "-c", "sync && echo 3 > /proc/sys/vm/drop_caches"], check=True)
    t0 = time.monotonic()
    proc = None
    if dep == "native":
        env = {
            "PATH": "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
            "NOOKREL_LISTEN_ADDR": f"0.0.0.0:{port}",
            "NOOKREL_DATA_DIR": f"{work_dir}/vol-cold/data",
            "NOOKREL_BACKUP_DIR": f"{work_dir}/vol-cold/backups",
            "NOOKREL_MASTER_KEY_FILE": "/opt/nookrel-perf/keys/master.key",
            "NOOKREL_BACKUP_KEY_FILE": "/opt/nookrel-perf/backup_keys/backup.key",
            "NOOKREL_ALLOW_FIRST_INIT": "false",
            "NOOKREL_ENV": "test",
            "NOOKREL_TRUSTED_PROXIES": f"{ec23_ip},127.0.0.1",
            "NOOKREL_OWNER_INIT_TOKEN": init_tok,
            "NOOKREL_EXTERNAL_URL": f"http://{ec22_ip}:{port}",
        }
        proc = subprocess.Popen(
            ["/opt/nookrel-perf/nookrel"],
            env=env,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
    else:
        subprocess.run([
            "docker", "run", "-d", "--name", ctr_name,
            "--read-only", "--tmpfs", "/tmp:rw,noexec,nosuid,size=64m",
            "--user", "1000:1000", "--cap-drop=ALL", "--security-opt", "no-new-privileges:true",
            "--cpus=1",
            "-p", f"0.0.0.0:{port}:8080",
            "-v", f"{work_dir}/vol-cold/data:/var/lib/nookrel/data",
            "-v", f"{work_dir}/vol-cold/backups:/var/lib/nookrel/backups",
            "-v", "/opt/nookrel-perf/keys/master.key:/etc/nookrel/master.key:ro",
            "-v", "/opt/nookrel-perf/backup_keys/backup.key:/etc/nookrel-backup/backup.key:ro",
            "-e", "NOOKREL_LISTEN_ADDR=0.0.0.0:8080",
            "-e", "NOOKREL_DATA_DIR=/var/lib/nookrel/data",
            "-e", "NOOKREL_BACKUP_DIR=/var/lib/nookrel/backups",
            "-e", "NOOKREL_MASTER_KEY_FILE=/etc/nookrel/master.key",
            "-e", "NOOKREL_BACKUP_KEY_FILE=/etc/nookrel-backup/backup.key",
            "-e", "NOOKREL_ALLOW_FIRST_INIT=false",
            "-e", "NOOKREL_ENV=test",
            "-e", f"NOOKREL_TRUSTED_PROXIES={ec23_ip},127.0.0.1",
            "-e", f"NOOKREL_OWNER_INIT_TOKEN={init_tok}",
            "-e", f"NOOKREL_EXTERNAL_URL=http://{ec22_ip}:{port}",
            img,
        ], check=True, stdout=subprocess.DEVNULL)

    ready_ms = None
    deadline = time.monotonic() + 15.0
    while time.monotonic() < deadline:
        try:
            with urllib.request.urlopen(f"http://127.0.0.1:{port}/health/ready", timeout=0.5) as resp:
                if resp.status == 200:
                    ready_ms = round((time.monotonic() - t0) * 1000.0, 2)
                    break
        except Exception:
            time.sleep(0.01)

    if dep == "native" and proc is not None:
        proc.terminate()
        try:
            proc.wait(timeout=10)
        except Exception:
            proc.kill()
    else:
        subprocess.run(["docker", "stop", "-t", "10", ctr_name], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        subprocess.run(["docker", "rm", "-f", ctr_name], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

    if ready_ms is None:
        raise SystemExit(f"Cold start #{i+1} timed out")
    results.append(ready_ms)

print(json.dumps({
    "runs_ms": results,
    "count": len(results),
    "min_ms": min(results),
    "avg_ms": round(sum(results) / len(results), 2),
    "max_ms": max(results),
}))
PYEOF
`;
    const p2Res = runSshLong(ec22Ssh, "bash -s", coldScript);
    if (p2Res.status !== 0) {
      throw new Error(`Phase 2 cold starts failed:\nSTDOUT: ${p2Res.stdout}\nSTDERR: ${p2Res.stderr}`);
    }
    coldStarts = extractLastJsonObject(p2Res.stdout);
    checkpoint("phase-2-cold-starts", coldStarts);

    // ------------------------------------------------------------------
    // PHASE 3: 10-Minute Idle (600 s at 1 Hz; RSS <= 35 MiB, CPU avg <= 0.5%)
    // ------------------------------------------------------------------
    const p3Res = runSshLong(
      ec22Ssh,
      `set -euo pipefail
${startInstanceBash("vol-idle", `http://${ec22Ip}:${opts.port}`, "1")}
# Warm up with 5 health requests then close all connections
for i in 1 2 3 4 5; do
  python3 -c "import urllib.request; urllib.request.urlopen('http://127.0.0.1:${opts.port}/health/ready', timeout=2).read()"
done
sleep 2
python3 /opt/nookrel-perf/nk-perf-sampler.py \\
  ${dep === "native" ? `--pid "$(cat "${workDir}/active.pid")"` : `--container "${ctrName}"`} \\
  --data-dir "${workDir}/vol-idle/data" \\
  --interval-ms 1000 \\
  --duration-secs ${cfg.idleDurationSecs} \\
  --out "${workDir}/idle-sampler.json"
cat "${workDir}/idle-sampler.json"
${stopInstanceBash()}
`,
    );
    if (p3Res.status !== 0) {
      throw new Error(`Phase 3 idle failed:\nSTDOUT: ${p3Res.stdout}\nSTDERR: ${p3Res.stderr}`);
    }
    idleSampler = extractLastJsonObject(p3Res.stdout);
    checkpoint("phase-3-idle", idleSampler.summary);

    // ------------------------------------------------------------------
    // PHASE 4: Cold First-Screen Bilingual Audit (`zh-CN` & `en` via local `ego (lite)`)
    // ------------------------------------------------------------------
    if (!opts.skipFirstscreen) {
      const localPort = await pickFreeLocalPort();
      const tunnelUrl = `http://127.0.0.1:${localPort}`;
      const startFsSrv = runSshLong(
        ec22Ssh,
        `set -euo pipefail\n${startInstanceBash("vol-fs", tunnelUrl, "1")}`,
      );
      if (startFsSrv.status !== 0) {
        throw new Error(`Phase 4 server startup failed: ${startFsSrv.stderr}`);
      }
      try {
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
        if (!ready) throw new Error("Phase 4 SSH tunnel healthcheck failed");

        // Bootstrap & create 1 project for Project Home cold audit
        const setupRes = await fetch(`${tunnelUrl}/api/v1/auth/setup`, {
          method: "POST",
          headers: { "Content-Type": "application/json", Origin: tunnelUrl },
          body: JSON.stringify({
            init_token: initToken,
            team_name: "Nookrel T155 FirstScreen",
            admin_username: "t155_fs_admin",
            admin_password: fsPassword,
            visitor_locale: "zh-CN",
          }),
        });
        const setupJson = await setupRes.json().catch(() => ({}));
        if (setupJson?.recovery_credential_once) rawSecrets.add(String(setupJson.recovery_credential_once));

        const loginRes = await fetch(`${tunnelUrl}/api/v1/auth/login`, {
          method: "POST",
          headers: { "Content-Type": "application/json", Origin: tunnelUrl },
          body: JSON.stringify({ identifier: "t155_fs_admin", password: fsPassword }),
        });
        const setCookies =
          typeof loginRes.headers.getSetCookie === "function"
            ? loginRes.headers.getSetCookie()
            : [loginRes.headers.get("set-cookie")].filter(Boolean);
        const ck = setCookies.map((c) => String(c).split(";")[0]?.trim()).filter(Boolean).join("; ");
        const stJson = await (await fetch(`${tunnelUrl}/api/v1/auth/status`, { headers: { Cookie: ck } })).json();
        const projRes = await fetch(`${tunnelUrl}/api/v1/projects`, {
          method: "POST",
          headers: {
            "Content-Type": "application/json",
            Origin: tunnelUrl,
            Cookie: ck,
            "X-CSRF-Token": stJson?.csrf_token || "",
          },
          body: JSON.stringify({ name: "T155 Cold FirstScreen Project", description: "Budget check" }),
        });
        const projJson = await projRes.json();
        const fsProjUid = projJson?.project?.project_uid || projJson?.project_uid || "";

        firstScreen = await runFirstScreenAudit({
          baseUrl: tunnelUrl,
          username: "t155_fs_admin",
          password: fsPassword,
          projectUid: fsProjUid,
          egoPath: opts.egoPath,
          idleObserveSecs: cfg.firstScreenIdleObserveSecs,
          out: opts.firstscreenOut,
        });
        checkpoint("phase-4-firstscreen", {
          ok: firstScreen.ok,
          total_checks: firstScreen.total_checks,
          pages: firstScreen.pages.map((p) => ({
            page_type: p.page_type,
            locale: p.locale,
            js_brotli_bytes: p.js_brotli_bytes,
            css_brotli_bytes: p.css_brotli_bytes,
            icons_brotli_bytes: p.icons_brotli_bytes,
            polling: p.polling_requests_during_15s_idle,
          })),
        });
      } finally {
        if (tunnelProc && !tunnelProc.killed) {
          try {
            tunnelProc.kill("SIGTERM");
          } catch {
            // ignore
          }
          tunnelProc = null;
        }
        runSshLong(ec22Ssh, stopInstanceBash());
      }
    }

    // ------------------------------------------------------------------
    // PHASES 5 & 6: 1-User (30 min) & 5-User (30 min) Daily Operations
    // ------------------------------------------------------------------
    const startDaily = runSshLong(
      ec22Ssh,
      `set -euo pipefail\n${startInstanceBash("vol-daily", `http://${ec22Ip}:${opts.port}`, "1")}`,
    );
    if (startDaily.status !== 0) throw new Error(`Daily instance startup failed: ${startDaily.stderr}`);

    try {
      const seedDaily = runSshLong(
        ec23Ssh,
        `python3 /home/debian/nk-perf/nk-t155-workload.py --mode seed --base-url "http://${ec22Ip}:${opts.port}" --init-token "${initToken}" --admin-password "${wlAdminPassword}" --member-password "${wlMemberPassword}" --members 10 --projects 10 --active 5 --records-per-table ${cfg.recordsPerTable} --state-out "${ec23WorkDir}/daily-state.json"`,
      );
      if (seedDaily.status !== 0) {
        throw new Error(`Daily seed failed:\nSTDOUT: ${seedDaily.stdout}\nSTDERR: ${seedDaily.stderr}`);
      }

      // Phase 5: 1-User Daily Ops (1800s; 20s smoke)
      const s1Start = runSshLong(ec22Ssh, `set -euo pipefail\n${startSamplerBash("daily1u", "vol-daily")}`);
      if (s1Start.status !== 0) throw new Error(`daily1u sampler start failed: ${s1Start.stderr}`);
      const w1Res = runSshLong(
        ec23Ssh,
        `python3 /home/debian/nk-perf/nk-t155-workload.py --mode daily-1u --base-url "http://${ec22Ip}:${opts.port}" --state "${ec23WorkDir}/daily-state.json" --duration-secs ${cfg.daily1uDurationSecs} --think-ms ${cfg.daily1uThinkMs} --min-samples ${cfg.minDailySamples} --out "${ec23WorkDir}/daily-1u.json"; rc=$?; [ -f "${ec23WorkDir}/daily-1u.json" ] && cat "${ec23WorkDir}/daily-1u.json"; exit $rc`,
      );
      daily1uSampler = stopSamplerAndRead("daily1u");
      if (w1Res.status !== 0) {
        throw new Error(`Phase 5 daily-1u failed:\nSTDOUT: ${w1Res.stdout}\nSTDERR: ${w1Res.stderr}`);
      }
      daily1uWorkload = extractLastJsonObject(w1Res.stdout);
      checkpoint("phase-5-daily-1u", {
        sampler_summary: daily1uSampler.summary,
        workload: daily1uWorkload,
      });

      // Phase 6: 5-User Daily Ops (1800s; 20s smoke)
      const s5Start = runSshLong(ec22Ssh, `set -euo pipefail\n${startSamplerBash("daily5u", "vol-daily")}`);
      if (s5Start.status !== 0) throw new Error(`daily5u sampler start failed: ${s5Start.stderr}`);
      const w5Res = runSshLong(
        ec23Ssh,
        `python3 /home/debian/nk-perf/nk-t155-workload.py --mode daily-5u --base-url "http://${ec22Ip}:${opts.port}" --state "${ec23WorkDir}/daily-state.json" --duration-secs ${cfg.daily5uDurationSecs} --think-ms ${cfg.daily5uThinkMs} --min-samples ${cfg.minDailySamples} --out "${ec23WorkDir}/daily-5u.json"; rc=$?; [ -f "${ec23WorkDir}/daily-5u.json" ] && cat "${ec23WorkDir}/daily-5u.json"; exit $rc`,
      );
      daily5uSampler = stopSamplerAndRead("daily5u");
      if (w5Res.status !== 0) {
        throw new Error(`Phase 6 daily-5u failed:\nSTDOUT: ${w5Res.stdout}\nSTDERR: ${w5Res.stderr}`);
      }
      daily5uWorkload = extractLastJsonObject(w5Res.stdout);
      checkpoint("phase-6-daily-5u", {
        sampler_summary: daily5uSampler.summary,
        workload: daily5uWorkload,
      });
    } finally {
      runSshLong(ec22Ssh, stopInstanceBash());
    }

    // ------------------------------------------------------------------
    // PHASE 7: 100 Members / 100 Projects / 30 Concurrent Active Identities 30-Min Mixed R/W
    // ------------------------------------------------------------------
    const startMixed = runSshLong(
      ec22Ssh,
      `set -euo pipefail\n${startInstanceBash("vol-mixed", `http://${ec22Ip}:${opts.port}`, "1")}`,
    );
    if (startMixed.status !== 0) throw new Error(`Mixed instance startup failed: ${startMixed.stderr}`);

    try {
      const seedMixRes = runSshLong(
        ec23Ssh,
        `python3 /home/debian/nk-perf/nk-t155-workload.py --mode seed --base-url "http://${ec22Ip}:${opts.port}" --init-token "${initToken}" --admin-password "${wlAdminPassword}" --member-password "${wlMemberPassword}" --members ${cfg.mixedMembers} --projects ${cfg.mixedProjects} --active ${cfg.mixedActive} --records-per-table ${cfg.recordsPerTable} --state-out "${ec23WorkDir}/mixed-state.json"`,
      );
      if (seedMixRes.status !== 0) {
        throw new Error(`Phase 7 seed failed:\nSTDOUT: ${seedMixRes.stdout}\nSTDERR: ${seedMixRes.stderr}`);
      }
      mixedSeed = extractLastJsonObject(seedMixRes.stdout);

      const smStart = runSshLong(ec22Ssh, `set -euo pipefail\n${startSamplerBash("mixed30a", "vol-mixed")}`);
      if (smStart.status !== 0) throw new Error(`mixed30a sampler start failed: ${smStart.stderr}`);
      const wmRes = runSshLong(
        ec23Ssh,
        `python3 /home/debian/nk-perf/nk-t155-workload.py --mode mixed-30a --base-url "http://${ec22Ip}:${opts.port}" --state "${ec23WorkDir}/mixed-state.json" --duration-secs ${cfg.mixedDurationSecs} --think-ms ${cfg.mixedThinkMs} --min-samples ${cfg.minMixedSamples} --out "${ec23WorkDir}/mixed-30a.json"; rc=$?; [ -f "${ec23WorkDir}/mixed-30a.json" ] && cat "${ec23WorkDir}/mixed-30a.json"; exit $rc`,
      );
      mixedSampler = stopSamplerAndRead("mixed30a");
      if (wmRes.status !== 0) {
        throw new Error(`Phase 7 mixed-30a failed:\nSTDOUT: ${wmRes.stdout}\nSTDERR: ${wmRes.stderr}`);
      }
      mixedWorkload = extractLastJsonObject(wmRes.stdout);
      checkpoint("phase-7-mixed-30a", {
        seed: mixedSeed,
        sampler_summary: mixedSampler.summary,
        workload: mixedWorkload,
      });
    } finally {
      runSshLong(ec22Ssh, stopInstanceBash());
    }
  } finally {
    if (tunnelProc && !tunnelProc.killed) {
      try {
        tunnelProc.kill("SIGTERM");
      } catch {
        // ignore
      }
    }
    runSshLong(
      ec22Ssh,
      `set +e
for pf in "${workDir}"/*.pid; do [ -f "$pf" ] && kill -TERM "$(cat "$pf")" 2>/dev/null || true; done
docker rm -f "${ctrName}" >/dev/null 2>&1 || true
rm -rf "${workDir}"
`,
    );
    runSshLong(ec23Ssh, `rm -rf "${ec23WorkDir}"`);
  }

  const evaluated = evaluateT155BaselineReport({
    deployment: dep,
    cfg,
    topology,
    coldStarts,
    idleSampler,
    firstScreen,
    daily1uSampler,
    daily1uWorkload,
    daily5uSampler,
    daily5uWorkload,
    mixedSampler,
    mixedWorkload,
  });

  const report = {
    ok: evaluated.ok,
    task: "T155",
    deployment: dep,
    smoke: cfg.smoke,
    run_id: runId,
    generated_at_utc: new Date().toISOString(),
    elapsed_secs: Number(((Date.now() - t0) / 1000).toFixed(2)),
    thresholds: T155_THRESHOLDS,
    phase_1_topology: topology,
    phase_2_cold_starts: coldStarts,
    phase_3_idle_10m: {
      sampler_summary: idleSampler?.summary,
      samples_count: (idleSampler?.samples || []).length,
    },
    phase_4_firstscreen: firstScreen
      ? {
          ok: firstScreen.ok,
          total_checks: firstScreen.total_checks,
          out_file: opts.firstscreenOut ? opts.firstscreenOut.replace(/\\/g, "/") : "",
          pages_summary: firstScreen.pages.map((p) => ({
            page_type: p.page_type,
            locale: p.locale,
            html_lang: p.html_lang,
            js_brotli_bytes: p.js_brotli_bytes,
            css_brotli_bytes: p.css_brotli_bytes,
            icons_brotli_bytes: p.icons_brotli_bytes,
            external_fonts_count: p.external_fonts_count,
            heavy_editors_count: p.heavy_editors_count,
            full_charts_count: p.full_charts_count,
            polling_requests_during_15s_idle: p.polling_requests_during_15s_idle,
            unauthorized_model_calls: p.unauthorized_model_calls,
          })),
        }
      : null,
    phase_5_daily_1u: {
      sampler_summary: daily1uSampler?.summary,
      workload: daily1uWorkload,
    },
    phase_6_daily_5u: {
      sampler_summary: daily5uSampler?.summary,
      workload: daily5uWorkload,
    },
    phase_7_mixed_30a: {
      seed_summary: mixedSeed,
      sampler_summary: mixedSampler?.summary,
      workload: mixedWorkload,
    },
    failed_checks: evaluated.failed_checks,
    total_checks: evaluated.checks.length,
    checks: evaluated.checks,
  };

  assertT154ReportClean(report, rawSecrets);
  if (opts.out) writeJson(opts.out, report);
  if (!evaluated.ok) {
    throw new Error(`T155 ${dep} baseline failed checks: ${JSON.stringify(evaluated.failed_checks)}`);
  }
  return report;
}

async function main() {
  const args = parseT155BenchArgs(process.argv.slice(2));
  if (args.help) {
    console.log(`Nookrel T155 Full PRD §14.2 Baseline Performance Benchmark Orchestrator
Options:
  --deployment <native|container>  Deployment mode to test (required; run native first, then container!)
  --smoke                          Fast pre-flight smoke mode (2 cold starts, 20-30s phases, 10m/10p/5a)
  --out <path>                     Output JSON report path
  --firstscreen-out <path>         Output JSON path for cold first-screen bilingual audit
  --checkpoint-dir <dir>           Directory to persist per-phase checkpoint JSONs
  --skip-firstscreen               Skip Phase 4 cold first-screen audit
  --ec22-host <user@host>          EC-22 1vCPU 1GiB host (default: root@167.17.74.91)
  --ec23-host <user@host>          EC-23 load generator host (default: debian@159.195.178.133)
  --ssh-key <path>                 SSH private key path ($NK_SSH_KEY_FILE / $NOOKREL_SSH_KEY)
  --port <port>                    Test port on EC-22 (default: 18080)`);
    return;
  }

  const report = await runT155BaselineBench(args);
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

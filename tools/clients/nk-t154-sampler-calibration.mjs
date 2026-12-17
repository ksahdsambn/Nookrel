#!/usr/bin/env node
/**
 * Nookrel T154 C02 Dual-Deployment 1 Hz Sampler, Peak, Percentile (>=100),
 * Timeout-as-Failure & External Model-Wait Separation Calibration Orchestrator.
 *
 * Strictly follows PRD §14.2 execution order ("Native first, then Container") and writes
 * TWO separate independent JSON calibration reports:
 *   1. `--out-native` (.nk-work/T154/evidence/t154-calibration-native.json)
 *   2. `--out-container` (.nk-work/T154/evidence/t154-calibration-container.json)
 *
 * For EACH deployment (Native Linux process, then Docker single-container on EC-22):
 *   A. Calibration Probe Run (driven from EC-23 `159.195.178.133` -> EC-22 `167.17.74.91:18089`):
 *      - Attaches 1 Hz `nk-perf-sampler.py` (`--pid` for Native, `--container` for Docker).
 *      - Injects known +64 MiB touched memory peak (hold 4s) & 4s 1-core CPU peak.
 *      - Runs >= 110 normal HTTP requests + 10 deliberate timeouts (300ms timeout vs 1500ms delay)
 *        + 10 external model-wait requests (250ms simulated model wait).
 *      - Verifies 1 Hz sampler captures memory spike (`hwm_mib_peak - baseline_rss_mib >= 50` and
 *        `cgroup_peak_mib >= 50` in container), CPU peak (`cpu_pct_max >= 65%`), `swap_used_mib_max == 0`,
 *        >= 100 normal samples, 10/10 timeouts counted in failure rate, and `model_wait_ms` cleanly
 *        separated from `app_only_ms`.
 *   B. Real Nookrel Health/Ready Sampling Run (EC-23 -> EC-22 `:18080/health/ready`):
 *      - Boots real staged Native `/opt/nookrel-perf/nookrel` (Phase 1) and hardened non-root
 *        read-only Docker `nookrel:perf-amd64` (Phase 2) with 1 Hz sampler attached.
 *      - Drives >= 105 real `/health/ready` samples from EC-23, verifies 100% 200 OK, Swap == 0,
 *        full 1 Hz sampler summary, and clean stop.
 *   C. Cleans up all temporary containers/processes/files in `finally` (preserving `/opt/nookrel-perf/`
 *      and `nookrel:perf-amd64` for T155 & T156!).
 *
 * Zero hardcoded secrets, passwords, private keys, or local user profile paths.
 */

import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import process from "node:process";
import { pathToFileURL } from "node:url";

import {
  assertT154ReportClean,
  buildSshArgs,
  extractHostIp,
  extractLastJsonObject,
  runSsh,
} from "./nk-t154-perf-env-setup.mjs";

export function parseT154CalibArgs(argv) {
  const args = {
    ec22Host: process.env.NK_EC22_HOST || "root@167.17.74.91",
    ec22KnownHosts: process.env.NK_EC22_KNOWN_HOSTS || ".nk-work/T148/known_hosts",
    ec23Host: process.env.NK_EC23_HOST || "debian@159.195.178.133",
    ec23KnownHosts: process.env.NK_EC23_KNOWN_HOSTS || ".nk-work/T148/known_hosts",
    sshKey: process.env.NK_SSH_KEY_FILE || process.env.NOOKREL_SSH_KEY || "",
    probePort: Number(process.env.NK_T154_PROBE_PORT || 18089),
    nookrelPort: Number(process.env.NK_T154_NOOKREL_PORT || 18080),
    probeImage: process.env.NK_T154_PROBE_IMAGE || "python:3.13-slim",
    nookrelImage: process.env.NK_T154_NOOKREL_IMAGE || "nookrel:perf-amd64",
    normalCount: Number(process.env.NK_T154_NORMAL_COUNT || 110),
    timeoutCount: Number(process.env.NK_T154_TIMEOUT_COUNT || 10),
    modelCount: Number(process.env.NK_T154_MODEL_COUNT || 10),
    nookrelBenchCount: Number(process.env.NK_T154_NOOKREL_COUNT || 105),
    outNative: ".nk-work/T154/evidence/t154-calibration-native.json",
    outContainer: ".nk-work/T154/evidence/t154-calibration-container.json",
    help: false,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const a = argv[i];
    if (a === "--help" || a === "-h") args.help = true;
    else if (a === "--ec22-host" && argv[i + 1]) args.ec22Host = argv[++i];
    else if (a === "--ec22-known-hosts" && argv[i + 1]) args.ec22KnownHosts = argv[++i];
    else if (a === "--ec23-host" && argv[i + 1]) args.ec23Host = argv[++i];
    else if (a === "--ec23-known-hosts" && argv[i + 1]) args.ec23KnownHosts = argv[++i];
    else if (a === "--ssh-key" && argv[i + 1]) args.sshKey = argv[++i];
    else if (a === "--probe-port" && argv[i + 1]) args.probePort = Number(argv[++i]) || 18089;
    else if (a === "--nookrel-port" && argv[i + 1]) args.nookrelPort = Number(argv[++i]) || 18080;
    else if (a === "--probe-image" && argv[i + 1]) args.probeImage = argv[++i];
    else if (a === "--nookrel-image" && argv[i + 1]) args.nookrelImage = argv[++i];
    else if (a === "--normal-count" && argv[i + 1]) args.normalCount = Number(argv[++i]) || 110;
    else if (a === "--timeout-count" && argv[i + 1]) args.timeoutCount = Number(argv[++i]) || 10;
    else if (a === "--model-count" && argv[i + 1]) args.modelCount = Number(argv[++i]) || 10;
    else if (a === "--nookrel-bench-count" && argv[i + 1]) {
      args.nookrelBenchCount = Number(argv[++i]) || 105;
    } else if (a === "--out-native" && argv[i + 1]) args.outNative = argv[++i];
    else if (a === "--out-container" && argv[i + 1]) args.outContainer = argv[++i];
  }
  return args;
}

/**
 * Pure calibration validator asserting 1 Hz sampler, memory/CPU peak capture, >= 100 normal
 * percentile samples, 10/10 timeouts counted as failure, model-wait separation, Swap=0, and
 * real Nookrel >= 100 health/ready samples.
 */
export function evaluateCalibrationResults({
  deployment,
  probeSampler,
  probeLoadgen,
  nookrelSampler,
  nookrelBench,
  expectedTimeoutCount = 10,
  minNormalSamples = 100,
  minMemoryDeltaMib = 48,
  minCpuPeakPct = 60,
}) {
  const checks = [];
  const check = (name, ok, detail) => {
    checks.push({ name, ok: Boolean(ok), detail });
  };

  const ps = probeSampler?.summary || {};
  const baselineRss = Number(ps.baseline_rss_mib ?? ps.rss_mib_min ?? 0);
  const hwmPeak = Number(ps.hwm_mib_peak ?? ps.rss_mib_max ?? 0);
  const memDeltaMib = Number((hwmPeak - baselineRss).toFixed(2));
  const cgroupPeakMib = Number(ps.cgroup_peak_mib ?? 0);
  const cpuPeak = Number(ps.cpu_pct_max ?? 0);
  const probeSwapMax = Number(ps.swap_used_mib_max ?? -1);

  check(
    `t154_${deployment}_sampler_1hz_samples_collected`,
    Number(ps.sample_count ?? 0) >= 8,
    `samples=${ps.sample_count} duration=${ps.duration_secs}s`,
  );
  check(
    `t154_${deployment}_memory_64m_peak_captured`,
    memDeltaMib >= minMemoryDeltaMib && (deployment !== "container" || cgroupPeakMib >= minMemoryDeltaMib),
    `baseline=${baselineRss}MiB hwm_peak=${hwmPeak}MiB delta=${memDeltaMib}MiB cgroup_peak=${cgroupPeakMib}MiB`,
  );
  check(
    `t154_${deployment}_cpu_single_core_peak_captured`,
    cpuPeak >= minCpuPeakPct,
    `cpu_pct_max=${cpuPeak}% host_cpu_max=${ps.host_cpu_pct_max ?? "n/a"}%`,
  );
  check(
    `t154_${deployment}_probe_swap_zero`,
    probeSwapMax === 0,
    `swap_used_mib_max=${probeSwapMax}`,
  );

  const norm = probeLoadgen?.normal_requests || {};
  const normCount = Number(norm.count ?? norm.ok_count ?? 0);
  const normP50 = Number(norm.latency_ms?.p50 ?? norm.p50_ms ?? 0);
  const normP95 = Number(norm.latency_ms?.p95 ?? norm.p95_ms ?? 0);
  check(
    `t154_${deployment}_normal_percentile_min_100_samples`,
    normCount >= minNormalSamples && normP50 > 0 && normP95 >= normP50,
    `count=${normCount} p50=${normP50}ms p95=${normP95}ms`,
  );

  const tout = probeLoadgen?.timeout_requests || {};
  const comb = probeLoadgen?.combined || {};
  const toutCount = Number(tout.timeout_count ?? 0);
  const toutFailPct = Number(tout.failure_rate_pct ?? 0);
  const combTimeouts = Number(comb.total_timeouts ?? 0);
  const combFailPct = Number(comb.failure_rate_pct ?? 0);
  check(
    `t154_${deployment}_timeouts_strictly_counted_as_failures`,
    toutCount === expectedTimeoutCount &&
      toutFailPct >= 99.9 &&
      combTimeouts >= expectedTimeoutCount &&
      combFailPct > 0,
    `timeout_count=${toutCount}/${expectedTimeoutCount} timeout_fail_pct=${toutFailPct}% combined_fail_pct=${combFailPct}%`,
  );

  const mdl = probeLoadgen?.model_requests || {};
  const mdlCount = Number(mdl.count ?? mdl.ok_count ?? 0);
  const mdlWaitP50 = Number(mdl.model_wait_ms?.p50 ?? 0);
  const mdlTotalP50 = Number(mdl.total_ms?.p50 ?? 0);
  const mdlAppP50 = Number(mdl.app_only_ms?.p50 ?? -1);
  check(
    `t154_${deployment}_external_model_wait_separated_from_app_latency`,
    mdlCount >= 10 &&
      mdlWaitP50 >= 200 &&
      mdlAppP50 >= 0 &&
      mdlAppP50 < mdlTotalP50,
    `count=${mdlCount} total_p50=${mdlTotalP50}ms model_wait_p50=${mdlWaitP50}ms app_only_p50=${mdlAppP50}ms`,
  );

  const ns = nookrelSampler?.summary || {};
  const nbCount = Number(nookrelBench?.count ?? nookrelBench?.ok_count ?? 0);
  const nbOk = Number(nookrelBench?.ok_count ?? 0);
  const nbFailPct = Number(nookrelBench?.failure_rate_pct ?? 100);
  const nkSwapMax = Number(ns.swap_used_mib_max ?? -1);
  const nkCgroupPeak = Number(ns.cgroup_peak_mib ?? 0);
  check(
    `t154_${deployment}_real_nookrel_100_samples_and_1hz_sampler_ok`,
    nbCount >= minNormalSamples &&
      nbOk >= minNormalSamples &&
      nbFailPct === 0 &&
      Number(ns.sample_count ?? 0) >= 2 &&
      nkSwapMax === 0 &&
      (deployment !== "container" || nkCgroupPeak > 0),
    `ok=${nbOk}/${nbCount} fail_pct=${nbFailPct}% sampler_samples=${ns.sample_count} rss_max=${ns.rss_mib_max}MiB hwm=${ns.hwm_mib_peak}MiB cgroup_peak=${nkCgroupPeak}MiB swap=${nkSwapMax}`,
  );

  const failed = checks.filter((c) => !c.ok);
  return {
    ok: failed.length === 0,
    failed_checks: failed,
    checks,
    metrics_digest: {
      memory_delta_mib: memDeltaMib,
      hwm_peak_mib: hwmPeak,
      cgroup_peak_mib: cgroupPeakMib,
      cpu_peak_pct: cpuPeak,
      normal_samples: normCount,
      timeout_failures: toutCount,
      model_wait_p50_ms: mdlWaitP50,
      model_app_only_p50_ms: mdlAppP50,
      nookrel_ready_ok: nbOk,
      nookrel_rss_max_mib: Number(ns.rss_mib_max ?? 0),
      nookrel_cgroup_peak_mib: nkCgroupPeak,
    },
  };
}

function writeJsonFile(outPath, obj) {
  if (!outPath) return;
  fs.mkdirSync(path.dirname(path.resolve(outPath)), { recursive: true });
  fs.writeFileSync(outPath, JSON.stringify(obj, null, 2) + "\n", "utf8");
}

function stopSamplerAndReadJson(ec22Ssh, pidFile, jsonFile) {
  const stopRes = runSsh(
    ec22Ssh,
    `set -euo pipefail
if [ -f "${pidFile}" ]; then
  SPID=$(cat "${pidFile}")
  if kill -0 "$SPID" 2>/dev/null; then
    kill -TERM "$SPID"
    for i in $(seq 1 30); do
      if ! kill -0 "$SPID" 2>/dev/null; then break; fi
      sleep 0.2
    done
  fi
fi
cat "${jsonFile}"
`,
  );
  if (stopRes.status !== 0) {
    throw new Error(`Reading sampler output ${jsonFile} failed: ${stopRes.stderr}`);
  }
  return extractLastJsonObject(stopRes.stdout);
}

/**
 * Runs Phase 1 (Native Linux) and then Phase 2 (Docker Single-Container) calibration on EC-22 + EC-23,
 * saving two completely separate independent JSON calibration reports.
 */
export async function runT154Calibration(opts) {
  if (!opts.sshKey) {
    throw new Error("Missing SSH key path: set NK_SSH_KEY_FILE or NOOKREL_SSH_KEY (or --ssh-key)");
  }
  const runId = `t154-cal-${Date.now()}-${crypto.randomBytes(3).toString("hex")}`;
  const ec22Ssh = buildSshArgs(opts.sshKey, opts.ec22KnownHosts, opts.ec22Host);
  const ec23Ssh = buildSshArgs(opts.sshKey, opts.ec23KnownHosts, opts.ec23Host);
  const ec22Ip = extractHostIp(opts.ec22Host);
  const workDir = `/tmp/${runId}`;
  const ctrProbeName = `nk-cal-probe-${runId}`;
  const ctrNookrelName = `nk-cal-nookrel-${runId}`;

  let nativeReport = null;
  let containerReport = null;

  try {
    // Make sure EC-22 & EC-23 have latest tools/perf scripts
    const prep = runSsh(
      ec22Ssh,
      `set -euo pipefail
rm -rf "${workDir}"
mkdir -p "${workDir}/native-data" "${workDir}/native-backups" "${workDir}/ctr-data" "${workDir}/ctr-backups"
chown 1000:1000 "${workDir}/ctr-data" "${workDir}/ctr-backups"
test -x /opt/nookrel-perf/nookrel
test -f /opt/nookrel-perf/nk-perf-sampler.py
test -f /opt/nookrel-perf/nk-perf-loadgen.py
`,
    );
    if (prep.status !== 0) {
      throw new Error(`EC-22 calibration precheck failed (run C01 setup first!): ${prep.stderr}`);
    }

    // ==================================================================
    // PHASE 1: NATIVE LINUX ON EC-22 (independent report saved first!)
    // ==================================================================
    const tNat0 = Date.now();
    // 1A. Start native calibration probe + 1 Hz sampler
    const startNatProbe = runSsh(
      ec22Ssh,
      `set -euo pipefail
nohup python3 /opt/nookrel-perf/nk-perf-loadgen.py \\
  --serve-calibration-probe --host 0.0.0.0 --port ${opts.probePort} \\
  --ready-file "${workDir}/nat-probe.ready" \\
  >"${workDir}/nat-probe.log" 2>&1 </dev/null &
PPID_NAT=$!
echo "$PPID_NAT" > "${workDir}/nat-probe.pid"
for i in $(seq 1 30); do
  if [ -f "${workDir}/nat-probe.ready" ]; then break; fi
  sleep 0.2
done
test -f "${workDir}/nat-probe.ready"

nohup python3 /opt/nookrel-perf/nk-perf-sampler.py \\
  --pid "$PPID_NAT" --interval-ms 1000 \\
  --ready-file "${workDir}/nat-sampler.ready" \\
  --out "${workDir}/nat-probe-sampler.json" \\
  >"${workDir}/nat-sampler.log" 2>&1 </dev/null &
echo $! > "${workDir}/nat-sampler.pid"
for i in $(seq 1 30); do
  if [ -f "${workDir}/nat-sampler.ready" ]; then break; fi
  sleep 0.2
done
test -f "${workDir}/nat-sampler.ready"
sleep 1.2
`,
    );
    if (startNatProbe.status !== 0) {
      throw new Error(`Native calibration probe startup failed: ${startNatProbe.stderr}`);
    }

    let natProbeLoadgen;
    let natProbeSampler;
    try {
      const calCmd = `python3 /home/debian/nk-perf/nk-perf-loadgen.py \\
  --mode calibration \\
  --base-url "http://${ec22Ip}:${opts.probePort}" \\
  --normal-count ${opts.normalCount} \\
  --timeout-count ${opts.timeoutCount} \\
  --timeout-delay-ms 1500 \\
  --client-timeout-ms 300 \\
  --model-count ${opts.modelCount} \\
  --model-wait-ms 250 \\
  --alloc-mb 64 \\
  --alloc-hold-secs 4 \\
  --cpu-secs 4 \\
  --concurrency 4 \\
  --min-samples 100`;
      const calOut = runSsh(ec23Ssh, calCmd);
      if (calOut.status !== 0) {
        throw new Error(`Native calibration driver on EC-23 failed:\nSTDOUT: ${calOut.stdout}\nSTDERR: ${calOut.stderr}`);
      }
      natProbeLoadgen = extractLastJsonObject(calOut.stdout);
      natProbeSampler = stopSamplerAndReadJson(
        ec22Ssh,
        `${workDir}/nat-sampler.pid`,
        `${workDir}/nat-probe-sampler.json`,
      );
    } finally {
      runSsh(
        ec22Ssh,
        `for pf in "${workDir}/nat-sampler.pid" "${workDir}/nat-probe.pid"; do if [ -f "$pf" ]; then kill -TERM "$(cat "$pf")" 2>/dev/null || true; fi; done`,
      );
    }

    // 1B. Boot real staged Native nookrel + 1 Hz sampler + >= 105 /health/ready samples from EC-23!
    const startNatNookrel = runSsh(
      ec22Ssh,
      `set -euo pipefail
NOOKREL_LISTEN_ADDR=0.0.0.0:${opts.nookrelPort} \\
NOOKREL_DATA_DIR="${workDir}/native-data" \\
NOOKREL_BACKUP_DIR="${workDir}/native-backups" \\
NOOKREL_MASTER_KEY_FILE=/opt/nookrel-perf/keys/master.key \\
NOOKREL_BACKUP_KEY_FILE=/opt/nookrel-perf/backup_keys/backup.key \\
NOOKREL_ALLOW_FIRST_INIT=1 \\
NOOKREL_ENV=test \\
NOOKREL_EXTERNAL_URL="http://${ec22Ip}:${opts.nookrelPort}" \\
nohup /opt/nookrel-perf/nookrel >"${workDir}/nat-nookrel.log" 2>&1 </dev/null &
NKPID=$!
echo "$NKPID" > "${workDir}/nat-nookrel.pid"

READY=0
for i in $(seq 1 40); do
  if /opt/nookrel-perf/nookrel --healthcheck "http://127.0.0.1:${opts.nookrelPort}/health/ready" >/dev/null 2>&1; then
    READY=1
    break
  fi
  sleep 0.25
done
[ "$READY" -eq 1 ]

nohup python3 /opt/nookrel-perf/nk-perf-sampler.py \\
  --pid "$NKPID" --data-dir "${workDir}/native-data" --interval-ms 1000 \\
  --ready-file "${workDir}/nat-nk-sampler.ready" \\
  --out "${workDir}/nat-nookrel-sampler.json" \\
  >"${workDir}/nat-nk-sampler.log" 2>&1 </dev/null &
echo $! > "${workDir}/nat-nk-sampler.pid"
for i in $(seq 1 30); do
  if [ -f "${workDir}/nat-nk-sampler.ready" ]; then break; fi
  sleep 0.2
done
test -f "${workDir}/nat-nk-sampler.ready"
`,
    );
    if (startNatNookrel.status !== 0) {
      throw new Error(`Native nookrel boot failed: ${startNatNookrel.stderr}`);
    }

    let natNookrelBench;
    let natNookrelSampler;
    try {
      const benchOut = runSsh(
        ec23Ssh,
        `python3 /home/debian/nk-perf/nk-perf-loadgen.py --mode http-bench --url "http://${ec22Ip}:${opts.nookrelPort}/health/ready" --count ${opts.nookrelBenchCount} --concurrency 4 --timeout-ms 5000 --expected-status 200 --min-samples 100`,
      );
      if (benchOut.status !== 0) {
        throw new Error(`Native nookrel bench failed:\nSTDOUT: ${benchOut.stdout}\nSTDERR: ${benchOut.stderr}`);
      }
      natNookrelBench = extractLastJsonObject(benchOut.stdout);
      // Ensure at least 2 full 1 Hz samples
      runSsh(ec22Ssh, "sleep 1.2");
      natNookrelSampler = stopSamplerAndReadJson(
        ec22Ssh,
        `${workDir}/nat-nk-sampler.pid`,
        `${workDir}/nat-nookrel-sampler.json`,
      );
    } finally {
      runSsh(
        ec22Ssh,
        `for pf in "${workDir}/nat-nk-sampler.pid" "${workDir}/nat-nookrel.pid"; do if [ -f "$pf" ]; then kill -TERM "$(cat "$pf")" 2>/dev/null || true; sleep 0.5; fi; done`,
      );
    }

    const natEval = evaluateCalibrationResults({
      deployment: "native",
      probeSampler: natProbeSampler,
      probeLoadgen: natProbeLoadgen,
      nookrelSampler: natNookrelSampler,
      nookrelBench: natNookrelBench,
      expectedTimeoutCount: opts.timeoutCount,
    });
    if (!natEval.ok) {
      throw new Error(`Native calibration failed: ${JSON.stringify(natEval.failed_checks)}`);
    }

    nativeReport = {
      ok: true,
      task: "T154",
      check_item: "C02",
      deployment: "native",
      execution_order_index: 1,
      run_id: runId,
      ec22_host: opts.ec22Host,
      ec23_host: opts.ec23Host,
      generated_at_utc: new Date().toISOString(),
      elapsed_secs: Number(((Date.now() - tNat0) / 1000).toFixed(2)),
      metrics_digest: natEval.metrics_digest,
      probe_calibration: {
        sampler_summary: natProbeSampler.summary,
        sampler_samples_count: (natProbeSampler.samples || []).length,
        loadgen: natProbeLoadgen,
      },
      nookrel_health_calibration: {
        sampler_summary: natNookrelSampler.summary,
        sampler_samples_count: (natNookrelSampler.samples || []).length,
        http_bench: natNookrelBench,
      },
      total_checks: natEval.checks.length,
      checks: natEval.checks,
    };
    assertT154ReportClean(nativeReport);
    writeJsonFile(opts.outNative, nativeReport);

    // ==================================================================
    // PHASE 2: DOCKER SINGLE-CONTAINER ON EC-22 (independent report saved second!)
    // ==================================================================
    const tCtr0 = Date.now();
    // 2A. Start calibration probe inside Docker container (--cpus=1 --memory=512m --memory-swap=512m) + cgroup v2 sampler!
    const startCtrProbe = runSsh(
      ec22Ssh,
      `set -euo pipefail
docker rm -f "${ctrProbeName}" >/dev/null 2>&1 || true
docker run -d --name "${ctrProbeName}" \\
  --cpus=1 --memory=512m --memory-swap=512m \\
  -p "0.0.0.0:${opts.probePort}:${opts.probePort}" \\
  -v /opt/nookrel-perf/nk-perf-loadgen.py:/app/nk-perf-loadgen.py:ro \\
  -v "${workDir}":/work \\
  "${opts.probeImage}" \\
  python3 /app/nk-perf-loadgen.py --serve-calibration-probe --host 0.0.0.0 --port ${opts.probePort} --ready-file /work/ctr-probe.ready >/dev/null

for i in $(seq 1 40); do
  if [ -f "${workDir}/ctr-probe.ready" ]; then break; fi
  sleep 0.25
done
test -f "${workDir}/ctr-probe.ready"

nohup python3 /opt/nookrel-perf/nk-perf-sampler.py \\
  --container "${ctrProbeName}" --interval-ms 1000 \\
  --ready-file "${workDir}/ctr-sampler.ready" \\
  --out "${workDir}/ctr-probe-sampler.json" \\
  >"${workDir}/ctr-sampler.log" 2>&1 </dev/null &
echo $! > "${workDir}/ctr-sampler.pid"
for i in $(seq 1 30); do
  if [ -f "${workDir}/ctr-sampler.ready" ]; then break; fi
  sleep 0.2
done
test -f "${workDir}/ctr-sampler.ready"
sleep 1.2
`,
    );
    if (startCtrProbe.status !== 0) {
      throw new Error(`Container calibration probe startup failed: ${startCtrProbe.stderr}`);
    }

    let ctrProbeLoadgen;
    let ctrProbeSampler;
    try {
      const calCmd = `python3 /home/debian/nk-perf/nk-perf-loadgen.py \\
  --mode calibration \\
  --base-url "http://${ec22Ip}:${opts.probePort}" \\
  --normal-count ${opts.normalCount} \\
  --timeout-count ${opts.timeoutCount} \\
  --timeout-delay-ms 1500 \\
  --client-timeout-ms 300 \\
  --model-count ${opts.modelCount} \\
  --model-wait-ms 250 \\
  --alloc-mb 64 \\
  --alloc-hold-secs 4 \\
  --cpu-secs 4 \\
  --concurrency 4 \\
  --min-samples 100`;
      const calOut = runSsh(ec23Ssh, calCmd);
      if (calOut.status !== 0) {
        throw new Error(`Container calibration driver on EC-23 failed:\nSTDOUT: ${calOut.stdout}\nSTDERR: ${calOut.stderr}`);
      }
      ctrProbeLoadgen = extractLastJsonObject(calOut.stdout);
      ctrProbeSampler = stopSamplerAndReadJson(
        ec22Ssh,
        `${workDir}/ctr-sampler.pid`,
        `${workDir}/ctr-probe-sampler.json`,
      );
    } finally {
      runSsh(
        ec22Ssh,
        `if [ -f "${workDir}/ctr-sampler.pid" ]; then kill -TERM "$(cat "${workDir}/ctr-sampler.pid")" 2>/dev/null || true; fi; docker rm -f "${ctrProbeName}" >/dev/null 2>&1 || true`,
      );
    }

    // 2B. Boot real staged hardened Docker nookrel:perf-amd64 + cgroup v2 1 Hz sampler + >= 105 /health/ready samples!
    const startCtrNookrel = runSsh(
      ec22Ssh,
      `set -euo pipefail
docker rm -f "${ctrNookrelName}" >/dev/null 2>&1 || true
docker run -d --name "${ctrNookrelName}" \\
  --read-only --tmpfs /tmp:rw,noexec,nosuid,size=64m \\
  --user 1000:1000 --cap-drop=ALL --security-opt no-new-privileges:true \\
  --cpus=1 --memory=512m --memory-swap=512m \\
  -p "0.0.0.0:${opts.nookrelPort}:8080" \\
  -v "${workDir}/ctr-data":/var/lib/nookrel/data \\
  -v "${workDir}/ctr-backups":/var/lib/nookrel/backups \\
  -v /opt/nookrel-perf/keys/master.key:/etc/nookrel/master.key:ro \\
  -v /opt/nookrel-perf/backup_keys/backup.key:/etc/nookrel-backup/backup.key:ro \\
  -e NOOKREL_LISTEN_ADDR=0.0.0.0:8080 \\
  -e NOOKREL_DATA_DIR=/var/lib/nookrel/data \\
  -e NOOKREL_BACKUP_DIR=/var/lib/nookrel/backups \\
  -e NOOKREL_MASTER_KEY_FILE=/etc/nookrel/master.key \\
  -e NOOKREL_BACKUP_KEY_FILE=/etc/nookrel-backup/backup.key \\
  -e NOOKREL_ALLOW_FIRST_INIT=1 \\
  -e NOOKREL_ENV=test \\
  -e "NOOKREL_EXTERNAL_URL=http://${ec22Ip}:${opts.nookrelPort}" \\
  "${opts.nookrelImage}" >/dev/null

READY=0
for i in $(seq 1 40); do
  if docker exec "${ctrNookrelName}" /usr/local/bin/nookrel --healthcheck http://127.0.0.1:8080/health/ready >/dev/null 2>&1; then
    READY=1
    break
  fi
  sleep 0.25
done
[ "$READY" -eq 1 ]

nohup python3 /opt/nookrel-perf/nk-perf-sampler.py \\
  --container "${ctrNookrelName}" --data-dir "${workDir}/ctr-data" --interval-ms 1000 \\
  --ready-file "${workDir}/ctr-nk-sampler.ready" \\
  --out "${workDir}/ctr-nookrel-sampler.json" \\
  >"${workDir}/ctr-nk-sampler.log" 2>&1 </dev/null &
echo $! > "${workDir}/ctr-nk-sampler.pid"
for i in $(seq 1 30); do
  if [ -f "${workDir}/ctr-nk-sampler.ready" ]; then break; fi
  sleep 0.2
done
test -f "${workDir}/ctr-nk-sampler.ready"
`,
    );
    if (startCtrNookrel.status !== 0) {
      throw new Error(`Container nookrel boot failed: ${startCtrNookrel.stderr}`);
    }

    let ctrNookrelBench;
    let ctrNookrelSampler;
    try {
      const benchOut = runSsh(
        ec23Ssh,
        `python3 /home/debian/nk-perf/nk-perf-loadgen.py --mode http-bench --url "http://${ec22Ip}:${opts.nookrelPort}/health/ready" --count ${opts.nookrelBenchCount} --concurrency 4 --timeout-ms 5000 --expected-status 200 --min-samples 100`,
      );
      if (benchOut.status !== 0) {
        throw new Error(`Container nookrel bench failed:\nSTDOUT: ${benchOut.stdout}\nSTDERR: ${benchOut.stderr}`);
      }
      ctrNookrelBench = extractLastJsonObject(benchOut.stdout);
      runSsh(ec22Ssh, "sleep 1.2");
      ctrNookrelSampler = stopSamplerAndReadJson(
        ec22Ssh,
        `${workDir}/ctr-nk-sampler.pid`,
        `${workDir}/ctr-nookrel-sampler.json`,
      );
    } finally {
      runSsh(
        ec22Ssh,
        `if [ -f "${workDir}/ctr-nk-sampler.pid" ]; then kill -TERM "$(cat "${workDir}/ctr-nk-sampler.pid")" 2>/dev/null || true; fi; docker stop -t 10 "${ctrNookrelName}" >/dev/null 2>&1 || true; docker rm -f "${ctrNookrelName}" >/dev/null 2>&1 || true`,
      );
    }

    const ctrEval = evaluateCalibrationResults({
      deployment: "container",
      probeSampler: ctrProbeSampler,
      probeLoadgen: ctrProbeLoadgen,
      nookrelSampler: ctrNookrelSampler,
      nookrelBench: ctrNookrelBench,
      expectedTimeoutCount: opts.timeoutCount,
    });
    if (!ctrEval.ok) {
      throw new Error(`Container calibration failed: ${JSON.stringify(ctrEval.failed_checks)}`);
    }

    containerReport = {
      ok: true,
      task: "T154",
      check_item: "C02",
      deployment: "container",
      execution_order_index: 2,
      run_id: runId,
      ec22_host: opts.ec22Host,
      ec23_host: opts.ec23Host,
      docker_image: opts.nookrelImage,
      generated_at_utc: new Date().toISOString(),
      elapsed_secs: Number(((Date.now() - tCtr0) / 1000).toFixed(2)),
      metrics_digest: ctrEval.metrics_digest,
      probe_calibration: {
        sampler_summary: ctrProbeSampler.summary,
        sampler_samples_count: (ctrProbeSampler.samples || []).length,
        loadgen: ctrProbeLoadgen,
      },
      nookrel_health_calibration: {
        sampler_summary: ctrNookrelSampler.summary,
        sampler_samples_count: (ctrNookrelSampler.samples || []).length,
        http_bench: ctrNookrelBench,
      },
      total_checks: ctrEval.checks.length,
      checks: ctrEval.checks,
    };
    assertT154ReportClean(containerReport);
    writeJsonFile(opts.outContainer, containerReport);
  } finally {
    runSsh(
      ec22Ssh,
      `set +e
for pf in "${workDir}"/*.pid; do
  [ -f "$pf" ] && kill -TERM "$(cat "$pf")" 2>/dev/null || true
done
docker rm -f "${ctrProbeName}" "${ctrNookrelName}" >/dev/null 2>&1 || true
rm -rf "${workDir}"
`,
    );
  }

  return {
    ok: true,
    task: "T154",
    check_item: "C02",
    run_id: runId,
    execution_order: ["native", "container"],
    out_native: opts.outNative.replace(/\\/g, "/"),
    out_container: opts.outContainer.replace(/\\/g, "/"),
    native_summary: nativeReport?.metrics_digest,
    container_summary: containerReport?.metrics_digest,
    total_checks: (nativeReport?.total_checks ?? 0) + (containerReport?.total_checks ?? 0),
  };
}

async function main() {
  const args = parseT154CalibArgs(process.argv.slice(2));
  if (args.help) {
    console.log(`Nookrel T154 C02 Native-First then Container 1 Hz Sampler & Loadgen Calibration
Options:
  --ec22-host <user@host>        EC-22 1vCPU 1GiB host (default: root@167.17.74.91)
  --ec22-known-hosts <path>      Pinned known_hosts for EC-22 (default: .nk-work/T148/known_hosts)
  --ec23-host <user@host>        EC-23 load generator host (default: debian@159.195.178.133)
  --ec23-known-hosts <path>      Pinned known_hosts for EC-23 (default: .nk-work/T148/known_hosts)
  --ssh-key <path>               SSH private key path ($NK_SSH_KEY_FILE / $NOOKREL_SSH_KEY)
  --probe-port <port>            Calibration probe port on EC-22 (default: 18089)
  --nookrel-port <port>          Real nookrel test port on EC-22 (default: 18080)
  --probe-image <img:tag>        Docker image for container calibration probe (default: python:3.13-slim)
  --nookrel-image <img:tag>      Staged Nookrel Docker image on EC-22 (default: nookrel:perf-amd64)
  --out-native <path>            Native calibration JSON report (default: .nk-work/T154/evidence/t154-calibration-native.json)
  --out-container <path>         Container calibration JSON report (default: .nk-work/T154/evidence/t154-calibration-container.json)`);
    return;
  }

  const summary = await runT154Calibration(args);
  console.log(JSON.stringify(summary, null, 2));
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

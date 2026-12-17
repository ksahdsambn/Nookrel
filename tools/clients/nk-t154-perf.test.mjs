import assert from "node:assert/strict";
import test from "node:test";

import {
  MAX_DOCKER_IMAGE_BYTES,
  assertT154ReportClean,
  buildBaselineMethodologyMetadata,
  buildDesktopReferenceProfile,
  extractHostIp,
  extractLastJsonObject,
  parseKeyValueLines,
  parseT154SetupArgs,
} from "./nk-t154-perf-env-setup.mjs";

import {
  evaluateCalibrationResults,
  parseT154CalibArgs,
} from "./nk-t154-sampler-calibration.mjs";

function makeValidCalibrationInputs(deployment) {
  return {
    deployment,
    probeSampler: {
      summary: {
        sample_count: 18,
        duration_secs: 18.1,
        baseline_rss_mib: 18.2,
        rss_mib_min: 18.2,
        rss_mib_avg: 36.4,
        rss_mib_p95: 82.5,
        rss_mib_max: 83.1,
        hwm_mib_peak: 83.4,
        cgroup_current_mib_max: deployment === "container" ? 84.0 : 0,
        cgroup_peak_mib: deployment === "container" ? 84.5 : 0,
        cpu_pct_avg: 28.0,
        cpu_pct_p95: 94.0,
        cpu_pct_max: 98.5,
        host_cpu_pct_avg: 31.0,
        host_cpu_pct_max: 99.0,
        swap_used_mib_max: 0,
      },
      samples: [],
    },
    probeLoadgen: {
      normal_requests: {
        count: 110,
        ok_count: 110,
        latency_ms: { p50: 142.1, p95: 158.4, p99: 171.0, max: 182.0 },
      },
      timeout_requests: {
        count: 10,
        timeout_count: 10,
        failure_rate_pct: 100.0,
      },
      model_requests: {
        count: 10,
        ok_count: 10,
        total_ms: { p50: 396.5, p95: 412.0 },
        model_wait_ms: { p50: 250.2, p95: 252.0 },
        app_only_ms: { p50: 146.3, p95: 160.0 },
      },
      combined: {
        total_requests: 130,
        total_ok: 120,
        total_timeouts: 10,
        total_errors: 0,
        failure_rate_pct: 7.69,
      },
    },
    nookrelSampler: {
      summary: {
        sample_count: 4,
        duration_secs: 4.0,
        rss_mib_max: 41.2,
        hwm_mib_peak: 42.0,
        cgroup_peak_mib: deployment === "container" ? 44.5 : 0,
        swap_used_mib_max: 0,
      },
      samples: [],
    },
    nookrelBench: {
      count: 105,
      ok_count: 105,
      failure_rate_pct: 0,
      latency_ms: { p50: 141.0, p95: 155.0, p99: 168.0 },
    },
  };
}

test("T154 CLI parsers, metadata builders, KV parser & hygiene validator", () => {
  const sArgs = parseT154SetupArgs([
    "--ec22-host",
    "root@167.17.74.91",
    "--ec23-host",
    "debian@159.195.178.133",
    "--skip-build",
    "--rtt-count",
    "120",
    "--out",
    "env.json",
  ]);
  assert.equal(sArgs.ec22Host, "root@167.17.74.91");
  assert.equal(sArgs.skipBuild, true);
  assert.equal(sArgs.rttCount, 120);
  assert.equal(sArgs.out, "env.json");
  assert.equal(extractHostIp("root@167.17.74.91"), "167.17.74.91");
  assert.equal(MAX_DOCKER_IMAGE_BYTES, 83886080);

  const cArgs = parseT154CalibArgs([
    "--normal-count",
    "120",
    "--timeout-count",
    "10",
    "--out-native",
    "nat.json",
    "--out-container",
    "ctr.json",
  ]);
  assert.equal(cArgs.normalCount, 120);
  assert.equal(cArgs.outNative, "nat.json");
  assert.equal(cArgs.outContainer, "ctr.json");

  const kv = parseKeyValueLines("nproc=1\nswap_total_bytes=0\nos_pretty=Debian 13\n");
  assert.deepEqual(kv, { nproc: "1", swap_total_bytes: "0", os_pretty: "Debian 13" });
  assert.deepEqual(extractLastJsonObject('info\n{"ok":true}\n'), { ok: true });

  const desk = buildDesktopReferenceProfile();
  assert.equal(desk.primary_browser.name, "ego (lite)");
  assert.equal(desk.primary_browser.version, "0.6.5.32");

  const meth = buildBaselineMethodologyMetadata();
  assert.equal(meth.execution_order_policy, "native_first_then_container_independent_files");
  assert.equal(meth.challenge_definitions.host_512m_challenge.external_condition, "EC-24");
  assert.equal(meth.challenge_definitions.host_512m_challenge.due_task, "T157");

  const syntheticPem = ["-----BEGIN", "PRIVATE", "KEY-----"].join(" ");
  const syntheticWinPath = ["C:", "Users", "alice", "key.pem"].join("\\");
  assert.deepEqual(assertT154ReportClean({ ok: true, task: "T154" }, ["SecretVal!99"]), {
    clean: true,
  });
  assert.throws(
    () => assertT154ReportClean({ leak: "SecretVal!99" }, ["SecretVal!99"]),
    /tracked_secret/,
  );
  assert.throws(() => assertT154ReportClean({ pem: syntheticPem }), /private_key_pem/);
  assert.throws(() => assertT154ReportClean({ p: syntheticWinPath }), /local_win_path/);
});

test("T154 calibration evaluator passes valid Native & Container runs and catches every anomaly", () => {
  const natRes = evaluateCalibrationResults(makeValidCalibrationInputs("native"));
  assert.equal(natRes.ok, true);
  assert.equal(natRes.failed_checks.length, 0);
  assert.ok(natRes.metrics_digest.memory_delta_mib >= 60);

  const ctrRes = evaluateCalibrationResults(makeValidCalibrationInputs("container"));
  assert.equal(ctrRes.ok, true);
  assert.equal(ctrRes.failed_checks.length, 0);
  assert.ok(ctrRes.metrics_digest.cgroup_peak_mib >= 80);

  // 1. Missed +64 MiB memory spike fails
  const badMem = makeValidCalibrationInputs("native");
  badMem.probeSampler.summary.hwm_mib_peak = 25.0;
  assert.equal(evaluateCalibrationResults(badMem).ok, false);

  // 2. Missing container cgroup memory.peak fails
  const badCgroup = makeValidCalibrationInputs("container");
  badCgroup.probeSampler.summary.cgroup_peak_mib = 0;
  assert.equal(evaluateCalibrationResults(badCgroup).ok, false);

  // 3. Non-zero Swap fails
  const badSwap = makeValidCalibrationInputs("native");
  badSwap.probeSampler.summary.swap_used_mib_max = 12;
  assert.equal(evaluateCalibrationResults(badSwap).ok, false);

  // 4. < 100 normal samples fails
  const badCount = makeValidCalibrationInputs("native");
  badCount.probeLoadgen.normal_requests.count = 80;
  assert.equal(evaluateCalibrationResults(badCount).ok, false);

  // 5. Uncounted timeouts fail
  const badTout = makeValidCalibrationInputs("native");
  badTout.probeLoadgen.timeout_requests.timeout_count = 7;
  assert.equal(evaluateCalibrationResults(badTout).ok, false);

  // 6. Unseparated model wait fails
  const badModel = makeValidCalibrationInputs("native");
  badModel.probeLoadgen.model_requests.model_wait_ms.p50 = 0;
  assert.equal(evaluateCalibrationResults(badModel).ok, false);
});

#!/usr/bin/env node
// Build shared Rust calculation core (nookrel-domain) for wasm32-unknown-unknown on remote build machine,
// pull app/web/public/nookrel_domain.wasm, and verify WASM parity against native expectations.
import fs from "node:fs";
import path from "node:path";
import crypto from "node:crypto";
import { spawnSync } from "node:child_process";

const args = process.argv.slice(2);
const arg = (name, def = null) => {
  const i = args.indexOf(`--${name}`);
  return i >= 0 && args[i + 1] ? args[i + 1] : def;
};
const outDir = arg("out-dir", ".nk-work/T082/evidence");
const tag = arg("tag", "wasm");

const SSH_KEY = process.env.NOOKREL_SSH_KEY;
const KNOWN_HOSTS = process.env.NOOKREL_KNOWN_HOSTS || ".nk-work/T004/known_hosts";
const HOST = process.env.NOOKREL_BUILD_HOST;
if (!SSH_KEY || !HOST) {
  console.error("Set NOOKREL_BUILD_HOST and NOOKREL_SSH_KEY before running nk-build-wasm.mjs");
  process.exit(2);
}

const SSH_ARGS = [
  "-i", SSH_KEY, "-p", "22", "-o", "BatchMode=yes", "-o", "IdentitiesOnly=yes",
  "-o", "StrictHostKeyChecking=yes", "-o", `UserKnownHostsFile=${KNOWN_HOSTS}`,
  "-o", "ConnectTimeout=20", HOST,
];

function ssh(cmd, input = undefined, binaryOut = false) {
  const r = spawnSync("ssh", [...SSH_ARGS, cmd], {
    input,
    encoding: binaryOut ? undefined : "utf8",
    maxBuffer: 64 * 1024 * 1024,
  });
  return {
    status: r.status ?? 1,
    stdout: r.stdout ?? (binaryOut ? Buffer.alloc(0) : ""),
    stderr: Buffer.isBuffer(r.stderr) ? r.stderr.toString("utf8") : (r.stderr ?? ""),
  };
}

fs.mkdirSync(outDir, { recursive: true });
const tarProc = spawnSync("tar", ["-cf", "-", "-C", "app", "Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "crates"], {
  maxBuffer: 32 * 1024 * 1024,
});
if (tarProc.status !== 0) {
  console.error("tar failed:", tarProc.stderr.toString());
  process.exit(1);
}

const up = ssh(`rm -rf /home/debian/nookrel-build/src/${tag} && mkdir -p /home/debian/nookrel-build/src/${tag} && tar -xf - -C /home/debian/nookrel-build/src/${tag}`, tarProc.stdout);
if (up.status !== 0) {
  console.error("upload failed:", up.stderr);
  process.exit(1);
}

const buildScript = `set -euo pipefail
docker run --rm \\
  --user "$(id -u):$(id -g)" \\
  --cpus 8 --cpu-shares 256 --memory 16g --memory-swap 16g \\
  -v /home/debian/nookrel-build/src/${tag}:/work \\
  -v /home/debian/nookrel-build/cache:/cache \\
  -w /work \\
  -e CARGO_HOME=/cache/cargo \\
  -e CARGO_TARGET_DIR=/cache/target-wasm \\
  -e CARGO_BUILD_JOBS=8 \\
  nookrel-build/rust:1.100.1-wasm \\
  sh -c '
    set -eu
    cargo build -p nookrel-domain --target wasm32-unknown-unknown --release --offline
    ls -la /cache/target-wasm/wasm32-unknown-unknown/release/nookrel_domain.wasm
  '
rm -rf /home/debian/nookrel-build/src/${tag}
`;

const buildRes = ssh("bash -s", buildScript);
fs.writeFileSync(path.join(outDir, `${tag}-build.stdout.txt`), buildRes.stdout);
fs.writeFileSync(path.join(outDir, `${tag}-build.stderr.txt`), buildRes.stderr);
if (buildRes.status !== 0) {
  console.error("WASM build failed:\n", buildRes.stdout, buildRes.stderr);
  process.exit(buildRes.status);
}

const pullRes = ssh("cat /home/debian/nookrel-build/cache/target-wasm/wasm32-unknown-unknown/release/nookrel_domain.wasm", undefined, true);
if (pullRes.status !== 0 || pullRes.stdout.length === 0) {
  console.error("Failed to pull nookrel_domain.wasm:", pullRes.stderr);
  process.exit(1);
}

const wasmDest = path.resolve("app/web/public/nookrel_domain.wasm");
fs.mkdirSync(path.dirname(wasmDest), { recursive: true });
fs.writeFileSync(wasmDest, pullRes.stdout);
const wasmSha = crypto.createHash("sha256").update(pullRes.stdout).digest("hex").toUpperCase();

// Parity test: instantiate the freshly compiled WASM binary directly in Node and verify arithmetic, 1900/1904 dates, and errors
const mod = await WebAssembly.compile(pullRes.stdout);
const inst = await WebAssembly.instantiate(mod, {});
const { memory, nk_alloc, nk_free, nk_wb_engine_version, nk_wb_eval_json } = inst.exports;

function evalWasm(reqObj) {
  const bytes = new TextEncoder().encode(JSON.stringify(reqObj));
  const ptr = nk_alloc(bytes.length);
  new Uint8Array(memory.buffer, ptr, bytes.length).set(bytes);
  const packed = nk_wb_eval_json(ptr, bytes.length);
  nk_free(ptr, bytes.length);
  const outPtr = Number(packed >> 32n);
  const outLen = Number(packed & 0xffffffffn);
  const outBytes = new Uint8Array(memory.buffer, outPtr, outLen).slice();
  nk_free(outPtr, outLen);
  return JSON.parse(new TextDecoder().decode(outBytes));
}

const sample1900 = evalWasm({
  date_system: "1900",
  fixed_clock_serial: 46371,
  sheets: [{
    name: "Sheet1",
    cells: [
      { row: 0, col: 0, raw: "10" },
      { row: 0, col: 1, raw: "20.5" },
      { row: 0, col: 2, formula: "=A1+B1*2" },
      { row: 0, col: 3, formula: "=10/0" },
      { row: 0, col: 4, formula: "=IFERROR(D1,99)" },
      { row: 0, col: 5, formula: '="abc"+1' },
      { row: 0, col: 6, formula: "=DATE(2026,12,15)" },
      { row: 0, col: 7, formula: "=ROUND(0.1+0.2,2)" },
    ],
  }],
});

const sample1904 = evalWasm({
  date_system: "1904",
  fixed_clock_serial: 44909,
  sheets: [{
    name: "Date1904",
    cells: [{ row: 0, col: 0, formula: "=DATE(2026,12,15)" }],
  }],
});

const checks = [
  ["engine_version", nk_wb_engine_version() === 1],
  ["arith_51", sample1900.cells[2].value.value === 51],
  ["err_div0", sample1900.cells[3].value.value === "#DIV/0!"],
  ["iferror_99", sample1900.cells[4].value.value === 99],
  ["err_value", sample1900.cells[5].value.value === "#VALUE!"],
  ["date_1900_46371", sample1900.cells[6].value.value === 46371],
  ["round_0_3", Math.abs(sample1900.cells[7].value.value - 0.3) < 1e-12],
  ["date_1904_44909", sample1904.cells[0].value.value === 44909],
];

const failed = checks.filter(([, ok]) => !ok);
const report = {
  ok: failed.length === 0,
  wasm_path: "app/web/public/nookrel_domain.wasm",
  wasm_bytes: pullRes.stdout.length,
  wasm_sha256: wasmSha,
  engine_version: nk_wb_engine_version(),
  checks: Object.fromEntries(checks),
  failed: failed.map(([k]) => k),
};
fs.writeFileSync(path.join(outDir, `${tag}-parity.json`), JSON.stringify(report, null, 2) + "\n");
console.log(JSON.stringify(report, null, 2));
process.exit(report.ok ? 0 : 1);

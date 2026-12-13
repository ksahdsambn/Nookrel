#!/usr/bin/env node
// Reusable remote Rust fmt + clippy -D warnings + workspace test runner on build machine.
// Usage: node tools/nk-remote-rust-test.mjs --out-dir .nk-work/T009/evidence --tag t009
import fs from "node:fs";
import path from "node:path";
import { spawnSync } from "node:child_process";

const args = process.argv.slice(2);
const arg = (name, def) => {
  const i = args.indexOf(`--${name}`);
  return i >= 0 && args[i + 1] ? args[i + 1] : def;
};
const outDir = arg("out-dir", ".nk-work/rust-test");
const tag = arg("tag", "run");
const autoFmt = args.includes("--fmt");

const SSH_KEY = process.env.NOOKREL_SSH_KEY;
const KNOWN_HOSTS = process.env.NOOKREL_KNOWN_HOSTS || ".nk-work/T004/known_hosts";
const HOST = process.env.NOOKREL_BUILD_HOST;
if (!SSH_KEY || !HOST) {
  console.error("Set NOOKREL_BUILD_HOST (e.g. user@host) and NOOKREL_SSH_KEY before running nk-remote-rust-test.mjs");
  process.exit(2);
}
const SSH_ARGS = [
  "-i", SSH_KEY, "-p", "22", "-o", "BatchMode=yes", "-o", "IdentitiesOnly=yes",
  "-o", "StrictHostKeyChecking=yes", "-o", `UserKnownHostsFile=${KNOWN_HOSTS}`,
  "-o", "ConnectTimeout=20", HOST,
];

function ssh(cmd, input = undefined) {
  const r = spawnSync("ssh", [...SSH_ARGS, cmd], {
    input,
    encoding: input instanceof Buffer ? undefined : "utf8",
    maxBuffer: 64 * 1024 * 1024,
  });
  return {
    status: r.status ?? 1,
    stdout: Buffer.isBuffer(r.stdout) ? r.stdout.toString("utf8") : (r.stdout ?? ""),
    stderr: Buffer.isBuffer(r.stderr) ? r.stderr.toString("utf8") : (r.stderr ?? ""),
  };
}

fs.mkdirSync(outDir, { recursive: true });
const tarProc = spawnSync("tar", ["-cf", "-", "-C", "app", "Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "crates"], { maxBuffer: 32 * 1024 * 1024 });
if (tarProc.status !== 0) { console.error("tar failed:", tarProc.stderr.toString()); process.exit(1); }

const up = ssh(`rm -rf /home/debian/nookrel-build/src/${tag} && mkdir -p /home/debian/nookrel-build/src/${tag} && tar -xf - -C /home/debian/nookrel-build/src/${tag}`, tarProc.stdout);
if (up.status !== 0) { console.error("upload failed:", up.stderr); process.exit(1); }

const script = `set -euo pipefail
echo "## start $(date -u +%Y-%m-%dT%H:%M:%SZ)"
docker run --rm \\
  --user "$(id -u):$(id -g)" \\
  --cpus 16 --cpu-shares 256 --memory 32g --memory-swap 32g \\
  -v /home/debian/nookrel-build/src/${tag}:/work \\
  -v /home/debian/nookrel-build/cache:/cache \\
  -w /work \\
  -e CARGO_HOME=/cache/cargo \\
  -e CARGO_TARGET_DIR=/cache/target \\
  -e CARGO_BUILD_JOBS=8 \\
  nookrel-build/rust:1.100.1-slim-trixie \\
  sh -c '
    set -eu
    ${autoFmt ? "cargo fmt --all" : "cargo fmt --all -- --check"}
    echo "## fmt=OK"
    nice -n 10 cargo clippy --workspace --all-targets --offline -- -D warnings
    echo "## clippy=OK"
    nice -n 10 cargo test --workspace --offline
    echo "## test=OK"
  '
rm -rf /home/debian/nookrel-build/src/${tag}
echo "## end $(date -u +%Y-%m-%dT%H:%M:%SZ)"
`;

const run = ssh("bash -s", script);
fs.writeFileSync(path.join(outDir, `${tag}-rust.stdout.txt`), run.stdout);
fs.writeFileSync(path.join(outDir, `${tag}-rust.stderr.txt`), run.stderr);
console.log(run.stdout);
if (run.stderr) console.error("STDERR:\n" + run.stderr);
console.log("EXIT:", run.status);
process.exit(run.status);

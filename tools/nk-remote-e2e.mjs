#!/usr/bin/env node
// Reusable remote web check + Vitest + production build + Brotli budget + Playwright full-stack E2E runner.
// Usage:
//   node tools/nk-remote-e2e.mjs --out-dir .nk-work/T030/evidence --tag t030 [--spec e2e/t030-auth.spec.ts] [--with-backend] [--with-mailpit] [--pull-dist]
import fs from "node:fs";
import path from "node:path";
import { spawnSync } from "node:child_process";

const args = process.argv.slice(2);
const arg = (name, def = null) => {
  const i = args.indexOf(`--${name}`);
  return i >= 0 && args[i + 1] ? args[i + 1] : def;
};
const outDir = arg("out-dir", ".nk-work/web-e2e");
const tag = arg("tag", "web");
const spec = arg("spec", "");
const withBackend = args.includes("--with-backend");
const withMailpit = args.includes("--with-mailpit");
const pullDist = args.includes("--pull-dist");

const SSH_KEY = process.env.NOOKREL_SSH_KEY;
const KNOWN_HOSTS = process.env.NOOKREL_KNOWN_HOSTS || ".nk-work/T004/known_hosts";
const HOST = process.env.NOOKREL_BUILD_HOST;
if (!SSH_KEY || !HOST) {
  console.error("Set NOOKREL_BUILD_HOST and NOOKREL_SSH_KEY before running nk-remote-e2e.mjs");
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

// 1. Upload app/web (excluding node_modules and dist)
const tarWeb = spawnSync("tar", [
  "--exclude=node_modules", "--exclude=dist", "--exclude=test-results",
  "-cf", "-", "-C", "app/web", ".",
], { maxBuffer: 32 * 1024 * 1024 });
if (tarWeb.status !== 0) { console.error("tar web failed:", tarWeb.stderr.toString()); process.exit(1); }

const upWeb = ssh(
  `rm -rf /home/debian/nookrel-build/web-${tag} && mkdir -p /home/debian/nookrel-build/web-${tag} && tar -xf - -C /home/debian/nookrel-build/web-${tag}`,
  tarWeb.stdout,
);
if (upWeb.status !== 0) { console.error("upload web failed:", upWeb.stderr); process.exit(1); }

// 2. Run svelte-check, vitest, production build, and standalone playwright (a11y + t029)
const webScript = `set -euo pipefail
echo "## web-start $(date -u +%Y-%m-%dT%H:%M:%SZ)"
docker run --rm \\
  --user "$(id -u):$(id -g)" \\
  --cpus 8 --cpu-shares 256 --memory 8g --memory-swap 8g \\
  -e HOME=/tmp \\
  -v /home/debian/nookrel-build/web-${tag}:/work \\
  -v /home/debian/nookrel-build/cache:/cache \\
  -w /work \\
  nookrel-build/web:24.23.0-playwright \\
  bash -lc '
    set -euo pipefail
    trap "rm -rf /work/node_modules /work/test-results" EXIT
    LOCK_HASH=$(sha256sum /work/package-lock.json | cut -d" " -f1)
    CACHE_NM="/cache/web-nm-$LOCK_HASH"
    if [ ! -d "$CACHE_NM" ]; then
      npm ci --cache /cache/npm --prefer-offline
      mkdir -p /cache
      cp -a /work/node_modules "$CACHE_NM"
    else
      cp -a "$CACHE_NM" /work/node_modules
    fi
    npm run check
    echo "## svelte-check=OK"
    npm run test
    echo "## vitest=OK"
    npm run build
    echo "## prod-build=OK"
    cp -a dist dist-prod
    VITE_ENABLE_TEST_ROUTES=1 npm run build
    npx playwright test e2e/a11y.spec.ts e2e/t029-drafts.spec.ts
    echo "## standalone-e2e=OK"
    rm -rf dist
    mv dist-prod dist
  '
echo "## web-end $(date -u +%Y-%m-%dT%H:%M:%SZ)"
`;

const webRun = ssh("bash -s", webScript);
fs.writeFileSync(path.join(outDir, `${tag}-web.stdout.txt`), webRun.stdout);
fs.writeFileSync(path.join(outDir, `${tag}-web.stderr.txt`), webRun.stderr);
console.log(webRun.stdout);
if (webRun.stderr) console.error("WEB STDERR:\n" + webRun.stderr);
if (webRun.status !== 0) {
  ssh(`rm -rf /home/debian/nookrel-build/web-${tag}`);
  process.exit(webRun.status);
}

// 3. Optionally pull production dist back to local app/web/dist and precompress into embedded assets
if (pullDist) {
  const pullProc = spawnSync("ssh", [...SSH_ARGS, `tar -cf - -C /home/debian/nookrel-build/web-${tag}/dist .`], {
    maxBuffer: 32 * 1024 * 1024,
  });
  if (pullProc.status !== 0) {
    console.error("pull dist failed:", pullProc.stderr.toString());
    process.exit(1);
  }
  fs.rmSync("app/web/dist", { recursive: true, force: true });
  fs.mkdirSync("app/web/dist", { recursive: true });
  const untar = spawnSync("tar", ["-xf", "-", "-C", "app/web/dist"], { input: pullProc.stdout });
  if (untar.status !== 0) { console.error("untar dist failed"); process.exit(1); }
  const precomp = spawnSync(process.execPath, ["tools/nk-precompress-web.mjs"], { encoding: "utf8" });
  console.log(precomp.stdout);
  if (precomp.status !== 0) { console.error(precomp.stderr); process.exit(1); }
}

// 4. Optionally build real nookrel binary with latest embedded assets and run live full-stack Playwright E2E
if (withBackend && spec) {
  const tarRust = spawnSync("tar", ["-cf", "-", "-C", "app", "Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "crates"], {
    maxBuffer: 32 * 1024 * 1024,
  });
  if (tarRust.status !== 0) { console.error("tar rust failed"); process.exit(1); }
  const upRust = ssh(
    `rm -rf /home/debian/nookrel-build/src/${tag}-e2e && mkdir -p /home/debian/nookrel-build/src/${tag}-e2e && tar -xf - -C /home/debian/nookrel-build/src/${tag}-e2e`,
    tarRust.stdout,
  );
  if (upRust.status !== 0) { console.error("upload rust failed:", upRust.stderr); process.exit(1); }

  const e2eScript = `set -euo pipefail
echo "## fullstack-e2e-start $(date -u +%Y-%m-%dT%H:%M:%SZ)"
docker run --rm \\
  --user "$(id -u):$(id -g)" \\
  --cpus 16 --cpu-shares 256 --memory 32g --memory-swap 32g \\
  -v /home/debian/nookrel-build/src/${tag}-e2e:/work \\
  -v /home/debian/nookrel-build/cache:/cache \\
  -w /work \\
  -e CARGO_HOME=/cache/cargo \\
  -e CARGO_TARGET_DIR=/cache/target \\
  -e CARGO_BUILD_JOBS=8 \\
  nookrel-build/rust:1.100.1-slim-trixie \\
  sh -c 'nice -n 10 cargo build --bin nookrel --offline'

RUN_DIR=/home/debian/nookrel-build/run-${tag}
rm -rf "$RUN_DIR" && mkdir -p "$RUN_DIR/data" "$RUN_DIR/backups" "$RUN_DIR/keys"
head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \\n' > "$RUN_DIR/keys/master.key"
chmod 600 "$RUN_DIR/keys/master.key"

NET_NAME="nk-e2e-${tag}-$$"
docker network create "$NET_NAME" >/dev/null
MP_CID=""
SRV_CID=""
cleanup() {
  [ -n "$SRV_CID" ] && docker rm -f "$SRV_CID" >/dev/null 2>&1 || true
  [ -n "$MP_CID" ] && docker rm -f "$MP_CID" >/dev/null 2>&1 || true
  docker network rm "$NET_NAME" >/dev/null 2>&1 || true
  rm -rf "$RUN_DIR" /home/debian/nookrel-build/src/${tag}-e2e /home/debian/nookrel-build/web-${tag}
}
trap cleanup EXIT

SMTP_ENV=""
MP_ENV=""
${withMailpit ? `
SMTP_ENV="-e NOOKREL_SMTP_HOST=127.0.0.1 -e NOOKREL_SMTP_PORT=1025 -e NOOKREL_SMTP_FROM=noreply@nookrel.test"
MP_ENV="-e NOOKREL_E2E_MAILPIT_API=http://srv-${tag}-$$:8025"
` : ""}

SRV_CID=$(docker run -d --network "$NET_NAME" --name "srv-${tag}-$$" \\
  --user "$(id -u):$(id -g)" \\
  -v /home/debian/nookrel-build/cache/target/debug/nookrel:/usr/local/bin/nookrel:ro \\
  -v "$RUN_DIR/data":/data \\
  -v "$RUN_DIR/backups":/backups \\
  -v "$RUN_DIR/keys":/keys:ro \\
  -e NOOKREL_LISTEN_ADDR=0.0.0.0:8080 \\
  -e NOOKREL_DATA_DIR=/data \\
  -e NOOKREL_BACKUP_DIR=/backups \\
  -e NOOKREL_MASTER_KEY_FILE=/keys/master.key \\
  -e NOOKREL_ALLOW_FIRST_INIT=1 \\
  -e NOOKREL_ENV=test \\
  -e NOOKREL_OWNER_INIT_TOKEN=e2e-owner-init-token-2026 \\
  -e NOOKREL_EXTERNAL_URL=http://srv-${tag}-$$:8080 \\
  $SMTP_ENV \\
  nookrel-build/rust:1.100.1-slim-trixie \\
  /usr/local/bin/nookrel)
${withMailpit ? `
MP_CID=$(docker run -d --network "container:$SRV_CID" axllent/mailpit:latest)
` : ""}

# Wait for ready
READY=0
for i in $(seq 1 30); do
  if docker exec "$SRV_CID" /usr/local/bin/nookrel --healthcheck http://127.0.0.1:8080/health/ready >/dev/null 2>&1; then
    echo "## server-ready=OK"
    READY=1
    break
  fi
  sleep 0.5
done
if [ "$READY" -ne 1 ]; then
  echo "## server-ready=FAILED"
  docker logs "$SRV_CID" || true
  exit 1
fi

docker run --rm --network "$NET_NAME" \\
  --user "$(id -u):$(id -g)" \\
  --cpus 8 --cpu-shares 256 --memory 8g --memory-swap 8g \\
  -e HOME=/tmp \\
  -v /home/debian/nookrel-build/web-${tag}:/work \\
  -v /home/debian/nookrel-build/cache:/cache \\
  -w /work \\
  -e NOOKREL_E2E_BASE_URL=http://srv-${tag}-$$:8080 \\
  -e NOOKREL_E2E_INIT_TOKEN=e2e-owner-init-token-2026 \\
  $MP_ENV \\
  nookrel-build/web:24.23.0-playwright \\
  bash -lc '
    set -euo pipefail
    trap "rm -rf /work/node_modules /work/test-results" EXIT
    LOCK_HASH=$(sha256sum /work/package-lock.json | cut -d" " -f1)
    cp -a "/cache/web-nm-$LOCK_HASH" /work/node_modules
    npx playwright test ${spec}
  '
echo "## fullstack-e2e=OK"
`;

  const e2eRun = ssh("bash -s", e2eScript);
  fs.writeFileSync(path.join(outDir, `${tag}-fullstack-e2e.stdout.txt`), e2eRun.stdout);
  fs.writeFileSync(path.join(outDir, `${tag}-fullstack-e2e.stderr.txt`), e2eRun.stderr);
  console.log(e2eRun.stdout);
  if (e2eRun.stderr) console.error("E2E STDERR:\n" + e2eRun.stderr);
  process.exit(e2eRun.status);
} else {
  ssh(`rm -rf /home/debian/nookrel-build/web-${tag}`);
}

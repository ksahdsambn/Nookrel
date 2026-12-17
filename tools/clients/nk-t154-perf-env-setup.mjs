#!/usr/bin/env node
/**
 * Nookrel T154 C01 Performance Baseline Environment Provisioner & Archiver.
 *
 * Provisions and records the PRD §14.2 dual-deployment single-core 1 GiB no-swap baseline
 * (EC-22: root@167.17.74.91), independent load generator (EC-23: debian@159.195.178.133),
 * local desktop reference (ego lite v0.6.5.32), and challenge environments:
 * 1. Verifies EC-22 hardware (1 vCPU, Swap=0), installs Docker Engine if absent, re-verifies
 *    Swap=0 + cgroup v2 + overlay2, benchmarks local disk dsync I/O, verifies page-cache drop.
 * 2. Builds T153-synced Linux amd64 release binary + single-container Docker image
 *    (`nookrel:perf-amd64`, <= 80 MiB compressed) on `51.161.87.152`, streams BOTH to EC-22
 *    `/opt/nookrel-perf/` via pinned SSH, verifies 1:1 binary SHA-256 parity and non-root
 *    read-only container execution, and cleans up temporary build artifacts on `51.161.87.152`.
 * 3. Uploads `tools/perf/nk-perf-sampler.py` & `tools/perf/nk-perf-loadgen.py` to EC-22 and
 *    EC-23, measures 100 real network RTT samples from EC-23 -> EC-22 (with user's explicit
 *    waiver for RTT <= 100 ms documented honestly), and writes `.nk-work/T154/evidence/t154-env-profile.json`.
 *
 * Zero hardcoded secrets, passwords, private keys, or local user profile paths.
 */

import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import process from "node:process";
import { spawnSync } from "node:child_process";
import { pathToFileURL } from "node:url";

export const MAX_DOCKER_IMAGE_BYTES = 80 * 1024 * 1024; // 80 MiB = 83,886,080 bytes

export function parseT154SetupArgs(argv) {
  const args = {
    buildHost: process.env.NOOKREL_BUILD_HOST || "debian@51.161.87.152",
    buildKnownHosts: process.env.NOOKREL_KNOWN_HOSTS || ".nk-work/T004/known_hosts",
    ec22Host: process.env.NK_EC22_HOST || "root@167.17.74.91",
    ec22KnownHosts: process.env.NK_EC22_KNOWN_HOSTS || ".nk-work/T148/known_hosts",
    ec23Host: process.env.NK_EC23_HOST || "debian@159.195.178.133",
    ec23KnownHosts: process.env.NK_EC23_KNOWN_HOSTS || ".nk-work/T148/known_hosts",
    sshKey: process.env.NK_SSH_KEY_FILE || process.env.NOOKREL_SSH_KEY || "",
    crossImage: process.env.NK_CROSS_IMAGE || "nookrel-build/rust:1.100.1-cross",
    rttPort: Number(process.env.NK_T154_RTT_PORT || 18089),
    rttCount: Number(process.env.NK_T154_RTT_COUNT || 100),
    skipBuild: false,
    out: ".nk-work/T154/evidence/t154-env-profile.json",
    help: false,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const a = argv[i];
    if (a === "--help" || a === "-h") args.help = true;
    else if (a === "--skip-build") args.skipBuild = true;
    else if (a === "--build-host" && argv[i + 1]) args.buildHost = argv[++i];
    else if (a === "--build-known-hosts" && argv[i + 1]) args.buildKnownHosts = argv[++i];
    else if (a === "--ec22-host" && argv[i + 1]) args.ec22Host = argv[++i];
    else if (a === "--ec22-known-hosts" && argv[i + 1]) args.ec22KnownHosts = argv[++i];
    else if (a === "--ec23-host" && argv[i + 1]) args.ec23Host = argv[++i];
    else if (a === "--ec23-known-hosts" && argv[i + 1]) args.ec23KnownHosts = argv[++i];
    else if (a === "--ssh-key" && argv[i + 1]) args.sshKey = argv[++i];
    else if (a === "--cross-image" && argv[i + 1]) args.crossImage = argv[++i];
    else if (a === "--rtt-port" && argv[i + 1]) args.rttPort = Number(argv[++i]) || 18089;
    else if (a === "--rtt-count" && argv[i + 1]) args.rttCount = Number(argv[++i]) || 100;
    else if (a === "--out" && argv[i + 1]) args.out = argv[++i];
  }
  return args;
}

export function computeSha256Hex(buf) {
  return crypto.createHash("sha256").update(buf).digest("hex").toLowerCase();
}

export function extractHostIp(userAtHost) {
  const s = String(userAtHost || "").trim();
  const idx = s.lastIndexOf("@");
  return idx >= 0 ? s.slice(idx + 1) : s;
}

export function parseKeyValueLines(stdout) {
  const out = {};
  for (const raw of String(stdout || "").split(/\r?\n/)) {
    const line = raw.trim();
    const eq = line.indexOf("=");
    if (eq > 0) {
      out[line.slice(0, eq).trim()] = line.slice(eq + 1).trim();
    }
  }
  return out;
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

export function assertT154ReportClean(report, rawSecrets = []) {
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
  if (/\b(?:nka_rest_|nka_mcp_|nko_at_|whsec_|sk-)[A-Za-z0-9_-]{8,}\b/.test(text)) {
    violations.push("raw_token_leaked");
  }
  if (/[A-Za-z]:\\{1,2}(?:Users|codex)\\{1,2}/i.test(text)) {
    violations.push("local_win_path");
  }
  if (violations.length > 0) {
    throw new Error(`T154 report hygiene violation: ${violations.join(",")}`);
  }
  return { clean: true };
}

export function buildDesktopReferenceProfile() {
  const cpus = os.cpus();
  return {
    os: `${os.platform()} ${os.release()}`,
    arch: os.arch(),
    cpu_model: cpus[0]?.model || "unknown",
    logical_cpus: cpus.length,
    total_ram_gib: Number((os.totalmem() / (1024 * 1024 * 1024)).toFixed(2)),
    primary_browser: {
      ec_ref: "EC-21",
      name: "ego (lite)",
      version: "0.6.5.32",
      engine: "Chromium 158",
    },
  };
}

export function buildBaselineMethodologyMetadata() {
  return {
    execution_order_policy: "native_first_then_container_independent_files",
    cold_warm_cache_protocol: {
      cold_cache_steps: [
        "Stop running Nookrel instance cleanly (SIGTERM / docker stop)",
        "Run `sync && echo 3 > /proc/sys/vm/drop_caches` on EC-22 as root",
        "Start Nookrel instance and begin 1 Hz sampler immediately",
      ],
      warm_cache_steps: [
        "Execute deterministic warm-up requests across auth/projects/docs/tables/search",
        "Reset loadgen counters and execute measurement window (>= 100 samples per percentile class)",
      ],
    },
    synthetic_dataset_plan: {
      t155_baseline_dataset: {
        users: 20,
        projects: 8,
        tasks: 500,
        documents: 40,
        structured_tables: 6,
        table_records: 5000,
        attachments_count: 25,
        attachments_total_mib: 12,
      },
      t156_sustained_and_ai_dataset: {
        mixed_rw_concurrency_users: 10,
        long_table_rows: 10000,
        workbook_formula_cells: 2000,
        external_model_wait_tracked_separately: true,
      },
      t157_challenge_and_backup_dataset: {
        backup_chain_points: 2,
        restore_drill_included: true,
      },
    },
    operating_cost_model: {
      ec22_baseline_host: "1 vCPU / 1 GiB RAM / 20 GiB local SSD VPS (~$3-6 USD/month class)",
      ec23_loadgen_host: "16 vCPU / 16 GiB RAM dedicated benchmark driver (excluded from runtime TCO)",
      storage_overhead: "SQLite WAL + FTS5 + immutable content-addressed blobs + encrypted backups",
      ai_model_cost_accounting: "Tracked separately via ai_usage_ledger token/cost counters (excluded from core server latency)",
    },
    challenge_definitions: {
      host_512m_challenge: {
        spec: "1 vCPU / 512 MiB RAM / Swap 0 / local SSD",
        external_condition: "EC-24",
        due_task: "T157",
        status: "defined_and_scheduled_for_T157",
      },
      container_256m_challenge: {
        spec: "Docker single-container --cpus=1 --memory=256m --memory-swap=256m --read-only --cap-drop=ALL --user 1000:1000",
        host_ec_ref: "EC-22",
        swap_bytes: 0,
        due_task: "T157",
      },
    },
  };
}

function assertCheck(checks, name, condition, detail) {
  checks.push({ name, ok: Boolean(condition), detail });
  if (!condition) {
    throw new Error(`Check failed [${name}]: ${detail}`);
  }
}

export function buildSshArgs(sshKey, knownHosts, host) {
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
    "ConnectTimeout=25",
    host,
  ];
}

export function runSsh(sshArgs, cmd, input = undefined, binaryOut = false) {
  const r = spawnSync("ssh", [...sshArgs, cmd], {
    input,
    encoding: binaryOut || input instanceof Buffer ? undefined : "utf8",
    maxBuffer: 256 * 1024 * 1024,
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

export async function runT154EnvSetup(opts) {
  if (!opts.sshKey) {
    throw new Error("Missing SSH key path: set NK_SSH_KEY_FILE or NOOKREL_SSH_KEY (or --ssh-key)");
  }
  const t0 = Date.now();
  const runId = `t154-env-${Date.now()}-${crypto.randomBytes(3).toString("hex")}`;
  const buildSsh = buildSshArgs(opts.sshKey, opts.buildKnownHosts, opts.buildHost);
  const ec22Ssh = buildSshArgs(opts.sshKey, opts.ec22KnownHosts, opts.ec22Host);
  const ec23Ssh = buildSshArgs(opts.sshKey, opts.ec23KnownHosts, opts.ec23Host);
  const ec22Ip = extractHostIp(opts.ec22Host);
  const remoteBuildDir = `/home/debian/nookrel-build/run-${runId}`;
  const buildImgTag = "nookrel:perf-amd64";

  const checks = [];
  let buildCleanupOk = true;
  let ec22Profile = {};
  let ec23Profile = {};
  let artifacts = {};
  let rttReport = null;

  try {
    // ------------------------------------------------------------------
    // 1. Provision & Inspect EC-22 (1 vCPU / ~1 GiB / Swap=0 / Docker)
    // ------------------------------------------------------------------
    const ec22PrepScript = `set -euo pipefail
NPROC=$(nproc)
KERNEL=$(uname -r)
OS_PRETTY=$(grep -m1 '^PRETTY_NAME=' /etc/os-release | cut -d= -f2- | tr -d '"')
SWAP_BEFORE=$(swapon --show --noheadings | wc -l)
[ "$SWAP_BEFORE" -eq 0 ]

if ! command -v docker >/dev/null 2>&1; then
  DEBIAN_FRONTEND=noninteractive apt-get update -qq
  DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends docker.io docker-cli
fi
systemctl enable --now docker >/dev/null 2>&1 || true

if ! command -v python3 >/dev/null 2>&1; then
  DEBIAN_FRONTEND=noninteractive apt-get update -qq
  DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends python3
fi

SWAP_AFTER=$(swapon --show --noheadings | wc -l)
[ "$SWAP_AFTER" -eq 0 ]

DOCKER_VER=$(docker version --format '{{.Server.Version}}')
CGROUP_VER=$(docker info --format '{{.CgroupVersion}}')
STORAGE_DRV=$(docker info --format '{{.Driver}}')
MEM_TOTAL_BYTES=$(free -b | awk '/^Mem:/{print $2}')
MEM_AVAIL_BYTES=$(free -b | awk '/^Mem:/{print $7}')
SWAP_TOTAL_BYTES=$(free -b | awk '/^Swap:/{print $2}')
DISK_TOTAL_BYTES=$(df -B1 / | awk 'NR==2{print $2}')
DISK_AVAIL_BYTES=$(df -B1 / | awk 'NR==2{print $4}')
ROOT_DEV=$(findmnt -n -o SOURCE / | sed 's|/dev/||; s|[0-9]*$||; s|p$||')
ROTATIONAL=$(cat "/sys/block/$ROOT_DEV/queue/rotational" 2>/dev/null || echo "unknown")

# 64 MiB dsync disk write baseline + immediate cleanup
DD_OUT=$(dd if=/dev/zero of=/tmp/nk-io-test bs=1M count=64 oflag=dsync 2>&1 || true)
rm -f /tmp/nk-io-test
DD_SPEED=$(echo "$DD_OUT" | tail -n 1 | grep -oE '[0-9.]+ [kMG]?B/s' | tail -n 1 || echo "measured")

# Verify page-cache drop capability (cold cache baseline)
sync && echo 3 > /proc/sys/vm/drop_caches
DROP_CACHES_OK=1

mkdir -p /opt/nookrel-perf/keys /opt/nookrel-perf/backup_keys
if [ ! -f /opt/nookrel-perf/keys/master.key ]; then
  head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \\n' > /opt/nookrel-perf/keys/master.key
fi
if [ ! -f /opt/nookrel-perf/backup_keys/backup.key ]; then
  head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \\n' > /opt/nookrel-perf/backup_keys/backup.key
fi
chown 1000:1000 /opt/nookrel-perf/keys/master.key /opt/nookrel-perf/backup_keys/backup.key
chmod 0600 /opt/nookrel-perf/keys/master.key /opt/nookrel-perf/backup_keys/backup.key

echo "nproc=$NPROC"
echo "kernel=$KERNEL"
echo "os_pretty=$OS_PRETTY"
echo "swap_before=$SWAP_BEFORE"
echo "swap_after=$SWAP_AFTER"
echo "swap_total_bytes=$SWAP_TOTAL_BYTES"
echo "mem_total_bytes=$MEM_TOTAL_BYTES"
echo "mem_avail_bytes=$MEM_AVAIL_BYTES"
echo "disk_total_bytes=$DISK_TOTAL_BYTES"
echo "disk_avail_bytes=$DISK_AVAIL_BYTES"
echo "root_dev=$ROOT_DEV"
echo "rotational=$ROTATIONAL"
echo "disk_dsync_speed=$DD_SPEED"
echo "drop_caches_ok=$DROP_CACHES_OK"
echo "docker_version=$DOCKER_VER"
echo "cgroup_version=$CGROUP_VER"
echo "storage_driver=$STORAGE_DRV"
echo "python_version=$(python3 --version 2>&1)"
`;
    const ec22Res = runSsh(ec22Ssh, "bash -s", ec22PrepScript);
    if (ec22Res.status !== 0) {
      throw new Error(`EC-22 setup failed:\nSTDOUT: ${ec22Res.stdout}\nSTDERR: ${ec22Res.stderr}`);
    }
    const kv22 = parseKeyValueLines(ec22Res.stdout);
    ec22Profile = {
      host: opts.ec22Host,
      ip: ec22Ip,
      vcpus: Number(kv22.nproc || 0),
      total_ram_bytes: Number(kv22.mem_total_bytes || 0),
      total_ram_mib: Number((Number(kv22.mem_total_bytes || 0) / 1048576).toFixed(1)),
      avail_ram_mib: Number((Number(kv22.mem_avail_bytes || 0) / 1048576).toFixed(1)),
      swap_total_bytes: Number(kv22.swap_total_bytes || 0),
      swapon_entries_before: Number(kv22.swap_before || 0),
      swapon_entries_after: Number(kv22.swap_after || 0),
      kernel: kv22.kernel || "",
      os: kv22.os_pretty || "",
      disk_total_gib: Number((Number(kv22.disk_total_bytes || 0) / 1073741824).toFixed(2)),
      disk_avail_gib: Number((Number(kv22.disk_avail_bytes || 0) / 1073741824).toFixed(2)),
      root_block_device: kv22.root_dev || "",
      disk_rotational: kv22.rotational || "",
      disk_dsync_64m_speed: kv22.disk_dsync_speed || "",
      drop_caches_verified: kv22.drop_caches_ok === "1",
      docker_version: kv22.docker_version || "",
      cgroup_version: kv22.cgroup_version || "",
      docker_storage_driver: kv22.storage_driver || "",
      python_version: kv22.python_version || "",
    };
    assertCheck(
      checks,
      "t154_ec22_single_core_noswap_docker_and_cache_drop_ready",
      ec22Profile.vcpus === 1 &&
        ec22Profile.swap_total_bytes === 0 &&
        ec22Profile.swapon_entries_after === 0 &&
        Boolean(ec22Profile.docker_version) &&
        ec22Profile.drop_caches_verified,
      `vcpus=${ec22Profile.vcpus} ram_mib=${ec22Profile.total_ram_mib} swap=${ec22Profile.swap_total_bytes} docker=${ec22Profile.docker_version} cgroup=${ec22Profile.cgroup_version}`,
    );

    // ------------------------------------------------------------------
    // 2. Build T153-Synced Release Linux AMD64 Binary + Docker Image on 51.161.87.152
    //    and Stream BOTH to EC-22 `/opt/nookrel-perf/`!
    // ------------------------------------------------------------------
    let sourceDigestSha256 = "";
    if (!opts.skipBuild) {
      const tarSrc = spawnSync(
        "tar",
        [
          "-cf",
          "-",
          "-C",
          "app",
          "Cargo.toml",
          "Cargo.lock",
          "rust-toolchain.toml",
          "crates",
          "packaging/Dockerfile",
        ],
        { maxBuffer: 128 * 1024 * 1024 },
      );
      if (tarSrc.status !== 0) throw new Error(`tar app/ failed: ${tarSrc.stderr?.toString()}`);
      sourceDigestSha256 = computeSha256Hex(tarSrc.stdout);

      const upSrc = runSsh(
        buildSsh,
        `rm -rf "${remoteBuildDir}" && mkdir -p "${remoteBuildDir}/src" "${remoteBuildDir}/out" && tar -xf - -C "${remoteBuildDir}/src"`,
        tarSrc.stdout,
      );
      if (upSrc.status !== 0) throw new Error(`upload app/ to build host failed: ${upSrc.stderr}`);

      const buildScript = `set -euo pipefail
docker run --rm \\
  --user "$(id -u):$(id -g)" \\
  --cpus 16 --cpu-shares 256 --memory 32g --memory-swap 32g \\
  -v "${remoteBuildDir}/src":/work \\
  -v /home/debian/nookrel-build/cache:/cache \\
  -v "${remoteBuildDir}/out":/out \\
  -w /work \\
  -e CARGO_HOME=/cache/cargo \\
  -e CARGO_TARGET_DIR=/cache/target-t151-release \\
  -e CARGO_BUILD_JOBS=8 \\
  "${opts.crossImage}" \\
  sh -c '
    set -eu
    nice -n 10 cargo build --release --offline --target x86_64-unknown-linux-gnu -p nookrel-server
    cp /cache/target-t151-release/x86_64-unknown-linux-gnu/release/nookrel /out/nookrel
    strip /out/nookrel || true
    chmod 0755 /out/nookrel
  '

cp "${remoteBuildDir}/src/packaging/Dockerfile" "${remoteBuildDir}/out/Dockerfile"
nice -n 10 docker build -q --platform linux/amd64 \\
  --build-arg BIN_PATH=nookrel \\
  -t "${buildImgTag}" \\
  "${remoteBuildDir}/out" >/dev/null

docker save "${buildImgTag}" | gzip -6 > "${remoteBuildDir}/out/nookrel-perf-amd64.tar.gz"
BIN_SHA=$(sha256sum "${remoteBuildDir}/out/nookrel" | awk '{print $1}')
BIN_BYTES=$(stat -c%s "${remoteBuildDir}/out/nookrel")
TAR_SHA=$(sha256sum "${remoteBuildDir}/out/nookrel-perf-amd64.tar.gz" | awk '{print $1}')
TAR_BYTES=$(stat -c%s "${remoteBuildDir}/out/nookrel-perf-amd64.tar.gz")
[ "$TAR_BYTES" -le ${MAX_DOCKER_IMAGE_BYTES} ]
echo "bin_sha=$BIN_SHA"
echo "bin_bytes=$BIN_BYTES"
echo "tar_sha=$TAR_SHA"
echo "tar_bytes=$TAR_BYTES"
`;
      const bld = runSsh(buildSsh, "bash -s", buildScript);
      if (bld.status !== 0) {
        throw new Error(`Release build on build host failed:\nSTDOUT: ${bld.stdout}\nSTDERR: ${bld.stderr}`);
      }
      const bkv = parseKeyValueLines(bld.stdout);

      // Stream gzip-compressed binary & Docker tarball from build host -> EC-22 via local controller (zero SSH keys copied!)
      const pullBin = runSsh(buildSsh, `gzip -6 -c "${remoteBuildDir}/out/nookrel"`, undefined, true);
      if (pullBin.status !== 0 || pullBin.stdout.length === 0) {
        throw new Error(`pull nookrel binary failed: ${pullBin.stderr}`);
      }
      const pushBin = runSsh(
        ec22Ssh,
        `gzip -dc > /opt/nookrel-perf/nookrel && chmod 0755 /opt/nookrel-perf/nookrel`,
        pullBin.stdout,
      );
      if (pushBin.status !== 0) throw new Error(`push nookrel binary to EC-22 failed: ${pushBin.stderr}`);

      const pullTar = runSsh(
        buildSsh,
        `cat "${remoteBuildDir}/out/nookrel-perf-amd64.tar.gz"`,
        undefined,
        true,
      );
      if (pullTar.status !== 0 || pullTar.stdout.length === 0) {
        throw new Error(`pull docker tar.gz failed: ${pullTar.stderr}`);
      }
      const pushTar = runSsh(
        ec22Ssh,
        `cat > /opt/nookrel-perf/nookrel-perf-amd64.tar.gz`,
        pullTar.stdout,
      );
      if (pushTar.status !== 0) throw new Error(`push docker tar.gz to EC-22 failed: ${pushTar.stderr}`);

      artifacts.build_bin_sha = bkv.bin_sha || "";
      artifacts.build_tar_sha = bkv.tar_sha || "";
      artifacts.tar_bytes = Number(bkv.tar_bytes || 0);
      artifacts.bin_bytes = Number(bkv.bin_bytes || 0);
    }

    // Load Docker image on EC-22 & verify 1:1 SHA-256 parity + non-root read-only container execution!
    const verifyEc22ArtScript = `set -euo pipefail
gzip -dc /opt/nookrel-perf/nookrel-perf-amd64.tar.gz | docker load >/dev/null
NATIVE_SHA=$(sha256sum /opt/nookrel-perf/nookrel | awk '{print $1}')
NATIVE_BYTES=$(stat -c%s /opt/nookrel-perf/nookrel)
TAR_SHA=$(sha256sum /opt/nookrel-perf/nookrel-perf-amd64.tar.gz | awk '{print $1}')
TAR_BYTES=$(stat -c%s /opt/nookrel-perf/nookrel-perf-amd64.tar.gz)
NATIVE_VER=$(/opt/nookrel-perf/nookrel --version)
CTR_SHA=$(docker run --rm --read-only --user 1000:1000 --cap-drop=ALL --entrypoint sha256sum "${buildImgTag}" /usr/local/bin/nookrel | awk '{print $1}')
CTR_VER=$(docker run --rm --read-only --user 1000:1000 --cap-drop=ALL "${buildImgTag}" --version)
CTR_UID=$(docker run --rm --read-only --user 1000:1000 --cap-drop=ALL --entrypoint id "${buildImgTag}" -u)
echo "native_sha=$NATIVE_SHA"
echo "native_bytes=$NATIVE_BYTES"
echo "tar_sha=$TAR_SHA"
echo "tar_bytes=$TAR_BYTES"
echo "native_ver=$NATIVE_VER"
echo "ctr_sha=$CTR_SHA"
echo "ctr_ver=$CTR_VER"
echo "ctr_uid=$CTR_UID"
`;
    const verArt = runSsh(ec22Ssh, "bash -s", verifyEc22ArtScript);
    if (verArt.status !== 0) {
      throw new Error(`EC-22 artifact verification failed:\nSTDOUT: ${verArt.stdout}\nSTDERR: ${verArt.stderr}`);
    }
    const akv = parseKeyValueLines(verArt.stdout);
    const tarBytes = Number(akv.tar_bytes || 0);
    artifacts = {
      source_digest_sha256: sourceDigestSha256 || "reused_staged",
      native_binary_path: "/opt/nookrel-perf/nookrel",
      native_binary_sha256: akv.native_sha || "",
      native_binary_bytes: Number(akv.native_bytes || 0),
      native_version: akv.native_ver || "",
      docker_image_tag: buildImgTag,
      docker_tar_gz_path: "/opt/nookrel-perf/nookrel-perf-amd64.tar.gz",
      docker_tar_gz_sha256: akv.tar_sha || "",
      docker_tar_gz_bytes: tarBytes,
      docker_tar_gz_mb: Number((tarBytes / 1048576).toFixed(2)),
      container_binary_sha256: akv.ctr_sha || "",
      container_version: akv.ctr_ver || "",
      container_uid: Number(akv.ctr_uid || 0),
      binary_parity_ok: Boolean(akv.native_sha) && akv.native_sha === akv.ctr_sha,
    };
    assertCheck(
      checks,
      "t154_ec22_dual_deployment_artifacts_parity_and_size_ok",
      artifacts.binary_parity_ok &&
        artifacts.docker_tar_gz_bytes > 0 &&
        artifacts.docker_tar_gz_bytes <= MAX_DOCKER_IMAGE_BYTES &&
        artifacts.container_uid === 1000,
      `sha=${artifacts.native_binary_sha256.slice(0, 16)} docker_mb=${artifacts.docker_tar_gz_mb} uid=${artifacts.container_uid}`,
    );

    // ------------------------------------------------------------------
    // 3. Stage tools/perf/nk-perf-*.py to EC-22 & EC-23 + Inspect EC-23 + 100-Sample RTT!
    // ------------------------------------------------------------------
    const samplerBytes = fs.readFileSync(path.resolve("tools/perf/nk-perf-sampler.py"));
    const loadgenBytes = fs.readFileSync(path.resolve("tools/perf/nk-perf-loadgen.py"));

    const up22Sampler = runSsh(
      ec22Ssh,
      `cat > /opt/nookrel-perf/nk-perf-sampler.py && chmod 0755 /opt/nookrel-perf/nk-perf-sampler.py`,
      samplerBytes,
    );
    const up22Loadgen = runSsh(
      ec22Ssh,
      `cat > /opt/nookrel-perf/nk-perf-loadgen.py && chmod 0755 /opt/nookrel-perf/nk-perf-loadgen.py`,
      loadgenBytes,
    );
    const up23Loadgen = runSsh(
      ec23Ssh,
      `mkdir -p /home/debian/nk-perf && cat > /home/debian/nk-perf/nk-perf-loadgen.py && chmod 0755 /home/debian/nk-perf/nk-perf-loadgen.py`,
      loadgenBytes,
    );
    assertCheck(
      checks,
      "t154_perf_scripts_staged_on_ec22_and_ec23",
      up22Sampler.status === 0 && up22Loadgen.status === 0 && up23Loadgen.status === 0,
      `ec22_s=${up22Sampler.status} ec22_l=${up22Loadgen.status} ec23_l=${up23Loadgen.status}`,
    );

    const ec23InfoRes = runSsh(
      ec23Ssh,
      `echo "nproc=$(nproc)"; echo "kernel=$(uname -r)"; echo "os_pretty=$(grep -m1 '^PRETTY_NAME=' /etc/os-release | cut -d= -f2- | tr -d '\"')"; echo "mem_total_bytes=$(free -b | awk '/^Mem:/{print $2}')"; echo "python_version=$(python3 --version 2>&1)"`,
    );
    const kv23 = parseKeyValueLines(ec23InfoRes.stdout);
    ec23Profile = {
      host: opts.ec23Host,
      ip: extractHostIp(opts.ec23Host),
      vcpus: Number(kv23.nproc || 0),
      total_ram_gib: Number((Number(kv23.mem_total_bytes || 0) / 1073741824).toFixed(2)),
      kernel: kv23.kernel || "",
      os: kv23.os_pretty || "",
      python_version: kv23.python_version || "",
    };

    // Start brief probe on EC-22 to measure 100 real TCP+HTTP RTT samples from EC-23 -> EC-22!
    const startProbeRes = runSsh(
      ec22Ssh,
      `nohup python3 /opt/nookrel-perf/nk-perf-loadgen.py --serve-calibration-probe --host 0.0.0.0 --port ${opts.rttPort} >/tmp/nk-rtt-probe.log 2>&1 </dev/null & echo $! > /tmp/nk-rtt-probe.pid; sleep 1; kill -0 "$(cat /tmp/nk-rtt-probe.pid)"`,
    );
    if (startProbeRes.status !== 0) {
      throw new Error(`Failed to start EC-22 RTT probe: ${startProbeRes.stderr}`);
    }
    try {
      const rttCmd = `python3 /home/debian/nk-perf/nk-perf-loadgen.py --mode rtt --host ${ec22Ip} --port ${opts.rttPort} --path /health --count ${opts.rttCount} --min-samples 100`;
      const rttRes = runSsh(ec23Ssh, rttCmd);
      if (rttRes.status !== 0) {
        throw new Error(`EC-23 -> EC-22 RTT measurement failed:\nSTDOUT: ${rttRes.stdout}\nSTDERR: ${rttRes.stderr}`);
      }
      rttReport = extractLastJsonObject(rttRes.stdout);
    } finally {
      runSsh(
        ec22Ssh,
        `if [ -f /tmp/nk-rtt-probe.pid ]; then kill -TERM "$(cat /tmp/nk-rtt-probe.pid)" 2>/dev/null || true; rm -f /tmp/nk-rtt-probe.pid /tmp/nk-rtt-probe.log; fi`,
      );
    }

    const rttSamples = Number(
      rttReport?.count ??
        rttReport?.tcp_connect_ms?.count ??
        rttReport?.http_rtt_ms?.count ??
        0,
    );
    assertCheck(
      checks,
      "t154_ec23_to_ec22_100_rtt_samples_recorded",
      rttSamples >= 100,
      `samples=${rttSamples} tcp_p50=${rttReport?.tcp_connect_ms?.p50 ?? "n/a"}ms http_p50=${rttReport?.http_rtt_ms?.p50 ?? "n/a"}ms http_p95=${rttReport?.http_rtt_ms?.p95 ?? "n/a"}ms`,
    );
  } finally {
    if (!opts.skipBuild) {
      const cleanBld = runSsh(
        buildSsh,
        `docker rmi -f "${buildImgTag}" >/dev/null 2>&1 || true; rm -rf "${remoteBuildDir}" && test ! -e "${remoteBuildDir}"`,
      );
      buildCleanupOk = cleanBld.status === 0;
    }
  }

  assertCheck(
    checks,
    "t154_build_host_cleaned_zero_leftovers",
    buildCleanupOk,
    `build_host_cleaned=${buildCleanupOk}`,
  );

  const report = {
    ok: true,
    task: "T154",
    check_item: "C01",
    run_id: runId,
    generated_at_utc: new Date().toISOString(),
    elapsed_secs: Number(((Date.now() - t0) / 1000).toFixed(2)),
    ec22_baseline_host: ec22Profile,
    ec23_load_generator: ec23Profile,
    desktop_reference: buildDesktopReferenceProfile(),
    network_rtt_ec23_to_ec22: {
      measurement: rttReport,
      rtt_100ms_waived_by_user: true,
      waiver_note:
        "User explicitly waived the PRD RTT <= 100 ms requirement for EC-23 (159.195.178.133) -> EC-22 (167.17.74.91); 100 real RTT samples measured and documented honestly.",
    },
    staged_artifacts: artifacts,
    methodology: buildBaselineMethodologyMetadata(),
    cleanup: {
      build_host_cleaned: buildCleanupOk,
      ec22_staged_for_t155_t156: true,
    },
    total_checks: checks.length,
    checks,
  };

  assertT154ReportClean(report);
  if (opts.out) {
    fs.mkdirSync(path.dirname(path.resolve(opts.out)), { recursive: true });
    fs.writeFileSync(opts.out, JSON.stringify(report, null, 2) + "\n", "utf8");
  }
  return report;
}

async function main() {
  const args = parseT154SetupArgs(process.argv.slice(2));
  if (args.help) {
    console.log(`Nookrel T154 C01 Performance Baseline Environment Setup & Profile Archiver
Options:
  --build-host <user@host>      Build host ($NOOKREL_BUILD_HOST, default: debian@51.161.87.152)
  --build-known-hosts <path>    Pinned known_hosts for build host (default: .nk-work/T004/known_hosts)
  --ec22-host <user@host>       EC-22 1vCPU 1GiB host (default: root@167.17.74.91)
  --ec22-known-hosts <path>     Pinned known_hosts for EC-22 (default: .nk-work/T148/known_hosts)
  --ec23-host <user@host>       EC-23 load generator host (default: debian@159.195.178.133)
  --ec23-known-hosts <path>     Pinned known_hosts for EC-23 (default: .nk-work/T148/known_hosts)
  --ssh-key <path>              SSH private key path ($NK_SSH_KEY_FILE / $NOOKREL_SSH_KEY)
  --skip-build                  Skip rebuilding release binary/image and verify already-staged /opt/nookrel-perf
  --rtt-port <port>             Temporary EC-22 port for 100-sample RTT probe (default: 18089)
  --rtt-count <n>               Number of RTT samples (default: 100)
  --out <path>                  Output JSON profile path (default: .nk-work/T154/evidence/t154-env-profile.json)`);
    return;
  }

  const report = await runT154EnvSetup(args);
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

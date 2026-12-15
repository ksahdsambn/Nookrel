#!/usr/bin/env node
// T096 6-sample live Nookrel HTTP roundtrip driver:
// Starts an ephemeral nookrel-server on the remote build host using the already-compiled binary,
// imports all 6 app/fixtures/excel-reference/ref_01..ref_06.xlsx via POST /workbooks/import/xlsx,
// applies the exact T081 mutations via cells:patch + sheets/{suid}/meta, recalculates in Rust,
// exports via GET /workbooks/{wb_uid}/export/xlsx, and downloads all 6 exported .xlsx files
// to .nk-work/T096/exported/ for real Microsoft Excel 16.0 COM reopen verification!
import fs from "node:fs";
import path from "node:path";
import { spawnSync } from "node:child_process";

const SSH_KEY = process.env.NOOKREL_SSH_KEY;
const KNOWN_HOSTS = process.env.NOOKREL_KNOWN_HOSTS || ".nk-work/T004/known_hosts";
const HOST = process.env.NOOKREL_BUILD_HOST;
if (!SSH_KEY || !HOST) {
  console.error("Set NOOKREL_BUILD_HOST and NOOKREL_SSH_KEY");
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

const outDir = path.resolve(".nk-work/T096/exported");
fs.mkdirSync(outDir, { recursive: true });

// Upload fixtures/excel-reference + runner script to remote host
const remoteDriver = `
import fs from "node:fs";
import path from "node:path";

const BASE = "http://127.0.0.1:18096";
const ORIGIN = "http://127.0.0.1:18096";
const FIX_DIR = "/work/fixtures";
const OUT_DIR = "/work/exported";
fs.mkdirSync(OUT_DIR, { recursive: true });

function parseA1(addr) {
  const m = /^([A-Z]+)([0-9]+)$/i.exec(addr.trim());
  if (!m) throw new Error("Bad A1: " + addr);
  let col = 0;
  for (const ch of m[1].toUpperCase()) col = col * 26 + (ch.charCodeAt(0) - 64);
  return { row: parseInt(m[2], 10) - 1, col: col - 1 };
}

let cookieJar = "";
async function api(method, urlPath, body, csrf) {
  const headers = { origin: ORIGIN };
  if (cookieJar) headers["cookie"] = cookieJar;
  if (csrf) headers["x-csrf-token"] = csrf;
  if (body !== undefined) headers["content-type"] = "application/json";
  const resp = await fetch(BASE + urlPath, {
    method,
    headers,
    body: body !== undefined ? JSON.stringify(body) : undefined,
  });
  const setCookies = resp.headers.getSetCookie ? resp.headers.getSetCookie() : [];
  if (setCookies.length > 0) {
    cookieJar = setCookies.map((c) => c.split(";")[0]).join("; ");
  }
  return resp;
}

const manifest = JSON.parse(fs.readFileSync(path.join(FIX_DIR, "manifest.json"), "utf8"));
await api("POST", "/api/v1/auth/setup", {
  init_token: "t096-init-token",
  team_name: "T096 Roundtrip",
  admin_username: "admin96",
  admin_password: "AdminPassword123!",
});
const loginResp = await api("POST", "/api/v1/auth/login", {
  identifier: "admin96",
  password: "AdminPassword123!",
});
const loginJson = await loginResp.json();
const csrf = loginJson.csrf_token;

const projResp = await api("POST", "/api/v1/projects", { name: "T096 Ref Roundtrip" }, csrf);
const projectUid = (await projResp.json()).project.project_uid;

const summary = [];
for (const wbDef of manifest.workbooks) {
  const srcPath = path.join(FIX_DIR, wbDef.file);
  const srcBytes = fs.readFileSync(srcPath);
  const impResp = await api(
    "POST",
    \`/api/v1/projects/\${projectUid}/workbooks/import/xlsx\`,
    { name: wbDef.id, xlsx_base64: srcBytes.toString("base64") },
    csrf,
  );
  if (impResp.status !== 201) {
    throw new Error(\`Import failed for \${wbDef.id}: \${impResp.status} \${await impResp.text()}\`);
  }
  const impJson = await impResp.json();
  const wbUid = impJson.workbook.workbook_uid;
  const sheetByName = new Map(impJson.workbook.sheets.map((s) => [s.name, s]));

  const leaseResp = await api(
    "POST",
    \`/api/v1/projects/\${projectUid}/workbooks/\${wbUid}/lease\`,
    {},
    csrf,
  );
  const leaseToken = (await leaseResp.json()).lease.lease_token;

  const patches = [];
  let curVer = impJson.workbook.current_version ?? 1;
  for (const mut of wbDef.mutations) {
    const sh = sheetByName.get(mut.sheet);
    if (!sh) throw new Error(\`Sheet not found: \${mut.sheet} in \${wbDef.id}\`);
    if (mut.row_hidden) {
      const hiddenRows = (sh.grid_meta?.hidden_rows ?? []).filter((r) => r !== mut.row_hidden.row - 1);
      if (mut.row_hidden.hidden) hiddenRows.push(mut.row_hidden.row - 1);
      const mResp = await api(
        "PUT",
        \`/api/v1/projects/\${projectUid}/workbooks/\${wbUid}/sheets/\${sh.sheet_uid}/meta\`,
        {
          lease_token: leaseToken,
          grid_meta: { ...(sh.grid_meta ?? {}), hidden_rows: hiddenRows },
        },
        csrf,
      );
      if (mResp.status !== 200) {
        throw new Error(\`Meta update failed for \${wbDef.id}: \${mResp.status} \${await mResp.text()}\`);
      }
      const mJson = await mResp.json();
      if (mJson.workbook?.current_version) curVer = mJson.workbook.current_version;
    } else if (mut.address) {
      const { row, col } = parseA1(mut.address);
      let input = "";
      if (mut.new_formula !== undefined) input = String(mut.new_formula);
      else if (mut.new_value === null) input = "";
      else if (typeof mut.new_value === "boolean") input = mut.new_value ? "TRUE" : "FALSE";
      else input = String(mut.new_value);
      patches.push({ sheet_uid: sh.sheet_uid, row, col, input });
    }
  }

  if (patches.length > 0) {
    const pResp = await api(
      "POST",
      \`/api/v1/projects/\${projectUid}/workbooks/\${wbUid}/cells\`,
      { expected_version: curVer, lease_token: leaseToken, patches },
      csrf,
    );
    if (pResp.status !== 200) {
      throw new Error(\`Patch failed for \${wbDef.id}: \${pResp.status} \${await pResp.text()}\`);
    }
  }

  const expResp = await api(
    "GET",
    \`/api/v1/projects/\${projectUid}/workbooks/\${wbUid}/export/xlsx\`,
    undefined,
    undefined,
  );
  if (expResp.status !== 200) {
    throw new Error(\`Export failed for \${wbDef.id}: \${expResp.status} \${await expResp.text()}\`);
  }
  const expBuf = Buffer.from(await expResp.arrayBuffer());
  fs.writeFileSync(path.join(OUT_DIR, wbDef.file), expBuf);
  summary.push({
    id: wbDef.id,
    file: wbDef.file,
    imported_sheets: impJson.imported_sheets,
    imported_cells: impJson.imported_cells,
    imported_formulas: impJson.imported_formulas,
    exported_bytes: expBuf.length,
  });
}

fs.writeFileSync(path.join(OUT_DIR, "nookrel-roundtrip-summary.json"), JSON.stringify(summary, null, 2));
console.log(JSON.stringify({ ok: true, count: summary.length, summary }));
`;

const tarProc = spawnSync("tar", ["-cf", "-", "-C", "app/fixtures/excel-reference", "."], {
  maxBuffer: 32 * 1024 * 1024,
});
if (tarProc.status !== 0) {
  console.error("tar fixtures failed:", tarProc.stderr.toString());
  process.exit(1);
}

const up = ssh(
  "rm -rf /home/debian/nookrel-build/t096-rt && mkdir -p /home/debian/nookrel-build/t096-rt/fixtures /home/debian/nookrel-build/t096-rt/exported && tar -xf - -C /home/debian/nookrel-build/t096-rt/fixtures",
  tarProc.stdout,
);
if (up.status !== 0) {
  console.error("upload fixtures failed:", up.stderr);
  process.exit(1);
}

const upDriver = ssh(
  "cat > /home/debian/nookrel-build/t096-rt/driver.mjs",
  remoteDriver,
);
if (upDriver.status !== 0) {
  console.error("upload driver failed:", upDriver.stderr);
  process.exit(1);
}

const runScript = `set -euo pipefail
RUN_DIR=$(mktemp -d /home/debian/nookrel-build/t096-run-XXXXXX)
mkdir -p "$RUN_DIR/data" "$RUN_DIR/backups" "$RUN_DIR/keys"
head -c 32 /dev/urandom > "$RUN_DIR/keys/master.key"
chmod 600 "$RUN_DIR/keys/master.key"
SRV_CID=""
cleanup() {
  [ -n "$SRV_CID" ] && docker rm -f "$SRV_CID" >/dev/null 2>&1 || true
  rm -rf "$RUN_DIR"
}
trap cleanup EXIT

SRV_CID=$(docker run -d \\
  --user "$(id -u):$(id -g)" \\
  -v /home/debian/nookrel-build/cache/target/debug/nookrel:/usr/local/bin/nookrel:ro \\
  -v "$RUN_DIR/data":/data \\
  -v "$RUN_DIR/backups":/backups \\
  -v "$RUN_DIR/keys":/keys:ro \\
  -e NOOKREL_LISTEN_ADDR=127.0.0.1:18096 \\
  -e NOOKREL_DATA_DIR=/data \\
  -e NOOKREL_BACKUP_DIR=/backups \\
  -e NOOKREL_MASTER_KEY_FILE=/keys/master.key \\
  -e NOOKREL_ALLOW_FIRST_INIT=1 \\
  -e NOOKREL_ENV=test \\
  -e NOOKREL_OWNER_INIT_TOKEN=t096-init-token \\
  -e NOOKREL_EXTERNAL_URL=http://127.0.0.1:18096 \\
  nookrel-build/rust:1.100.1-slim-trixie \\
  /usr/local/bin/nookrel)

READY=0
for i in $(seq 1 40); do
  if docker exec "$SRV_CID" /usr/local/bin/nookrel --healthcheck http://127.0.0.1:18096/health/ready >/dev/null 2>&1; then
    READY=1
    break
  fi
  sleep 0.25
done
if [ "$READY" -ne 1 ]; then
  docker logs "$SRV_CID" >&2
  exit 1
fi

docker run --rm \\
  --network "container:$SRV_CID" \\
  --user "$(id -u):$(id -g)" \\
  -v /home/debian/nookrel-build/t096-rt:/work \\
  -w /work \\
  nookrel-build/web:24.23.0-playwright \\
  node /work/driver.mjs
`;

const runRes = ssh(runScript);
console.log(runRes.stdout);
if (runRes.stderr) console.error(runRes.stderr);
if (runRes.status !== 0) process.exit(runRes.status);

// Pull exported .xlsx files back locally
const pull = spawnSync(
  "ssh",
  [...SSH_ARGS, "tar -cf - -C /home/debian/nookrel-build/t096-rt/exported ."],
  { maxBuffer: 64 * 1024 * 1024 },
);
if (pull.status !== 0) {
  console.error("pull exported failed:", pull.stderr.toString());
  process.exit(1);
}
const untar = spawnSync("tar", ["-xf", "-", "-C", outDir], { input: pull.stdout });
if (untar.status !== 0) {
  console.error("untar exported failed:", untar.stderr.toString());
  process.exit(1);
}
console.log("Pulled exported .xlsx files to", outDir);

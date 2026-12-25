#!/usr/bin/env node
// Launch an isolated Nookrel server on 127.0.0.1:18080 with freshly generated
// 0600 master.key & backup.key and temporary data/backup directories for Playwright E2E.
import { execFileSync, spawn } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const e2eDir = path.dirname(fileURLToPath(import.meta.url));
const webDir = path.resolve(e2eDir, "..");
const appDir = path.resolve(webDir, "..");
const exeSuffix = process.platform === "win32" ? ".exe" : "";

function resolveBinary() {
  if (process.env.NOOKREL_BIN && fs.existsSync(process.env.NOOKREL_BIN)) {
    return path.resolve(process.env.NOOKREL_BIN);
  }
  const targetBase = process.env.CARGO_TARGET_DIR
    ? path.resolve(process.env.CARGO_TARGET_DIR)
    : path.join(appDir, "target");
  for (const profile of ["release", "debug"]) {
    const candidate = path.join(targetBase, profile, `nookrel${exeSuffix}`);
    if (fs.existsSync(candidate)) {
      return candidate;
    }
  }
  execFileSync(
    "cargo",
    ["build", "--manifest-path", path.join(appDir, "Cargo.toml"), "--bin", "nookrel"],
    { stdio: "inherit", cwd: appDir },
  );
  return path.join(targetBase, "debug", `nookrel${exeSuffix}`);
}

const binPath = resolveBinary();
const tmpRoot = fs.mkdtempSync(path.join(os.tmpdir(), "nookrel-e2e-"));
const dataDir = path.join(tmpRoot, "data");
const backupDir = path.join(tmpRoot, "backups");
const secretsDir = path.join(tmpRoot, "secrets");
fs.mkdirSync(dataDir, { recursive: true, mode: 0o700 });
fs.mkdirSync(backupDir, { recursive: true, mode: 0o700 });
fs.mkdirSync(secretsDir, { recursive: true, mode: 0o700 });

const masterKeyPath = path.join(secretsDir, "master.key");
const backupKeyPath = path.join(secretsDir, "backup.key");
fs.writeFileSync(masterKeyPath, crypto.randomBytes(32).toString("hex"), { mode: 0o600 });
fs.writeFileSync(backupKeyPath, crypto.randomBytes(32).toString("hex"), { mode: 0o600 });
if (process.platform !== "win32") {
  fs.chmodSync(masterKeyPath, 0o600);
  fs.chmodSync(backupKeyPath, 0o600);
}

const listenPort = process.env.NOOKREL_E2E_PORT || "18080";
const listenAddr = `127.0.0.1:${listenPort}`;
const initToken = process.env.NOOKREL_E2E_INIT_TOKEN || "e2e-owner-init-token-2026";

let cleaned = false;
let child = null;

function cleanup() {
  if (cleaned) return;
  cleaned = true;
  if (child && child.exitCode === null) {
    try {
      child.kill("SIGTERM");
    } catch {
      // ignore
    }
  }
  try {
    fs.rmSync(tmpRoot, { recursive: true, force: true });
  } catch {
    // ignore
  }
}

process.on("SIGINT", () => {
  cleanup();
  process.exit(0);
});
process.on("SIGTERM", () => {
  cleanup();
  process.exit(0);
});
process.on("exit", cleanup);

child = spawn(binPath, [], {
  cwd: appDir,
  stdio: "inherit",
  env: {
    ...process.env,
    NOOKREL_LISTEN_ADDR: listenAddr,
    NOOKREL_EXTERNAL_URL: `http://${listenAddr}`,
    NOOKREL_DATA_DIR: dataDir,
    NOOKREL_BACKUP_DIR: backupDir,
    NOOKREL_MASTER_KEY_FILE: masterKeyPath,
    NOOKREL_BACKUP_KEY_FILE: backupKeyPath,
    NOOKREL_ENV: "test",
    NOOKREL_INSTANCE_ID: "test-e2e-playwright",
    NOOKREL_ALLOW_FIRST_INIT: "true",
    NOOKREL_OWNER_INIT_TOKEN: initToken,
  },
});

child.on("exit", (code) => {
  cleanup();
  process.exit(code ?? 0);
});

#!/usr/bin/env node
// Compile nookrel-domain to wasm32-unknown-unknown and copy the fresh .wasm
// artifact into app/web/public/nookrel_domain.wasm before Vite bundling.
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const manifestPath = path.join(repoRoot, "app", "Cargo.toml");
const targetDir = process.env.CARGO_TARGET_DIR
  ? path.resolve(process.env.CARGO_TARGET_DIR)
  : path.join(repoRoot, "app", "target");
const wasmSrc = path.join(
  targetDir,
  "wasm32-unknown-unknown",
  "release",
  "nookrel_domain.wasm",
);
const wasmDst = path.join(repoRoot, "app", "web", "public", "nookrel_domain.wasm");

execFileSync(
  "cargo",
  [
    "build",
    "--manifest-path",
    manifestPath,
    "-p",
    "nookrel-domain",
    "--target",
    "wasm32-unknown-unknown",
    "--release",
    "--locked",
  ],
  { stdio: "inherit", cwd: repoRoot },
);

if (!fs.existsSync(wasmSrc)) {
  console.error(`Expected WASM artifact not found: ${wasmSrc}`);
  process.exit(1);
}

fs.mkdirSync(path.dirname(wasmDst), { recursive: true });
fs.copyFileSync(wasmSrc, wasmDst);
const stat = fs.statSync(wasmDst);
console.log(
  JSON.stringify({
    ok: true,
    wasm: path.relative(repoRoot, wasmDst).replaceAll("\\", "/"),
    bytes: stat.size,
  }),
);

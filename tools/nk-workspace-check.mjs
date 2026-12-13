#!/usr/bin/env node
// Nookrel Cargo 工作区与边界核对器（T005 C02/C03/C04/C10）。
// 用法：node tools/nk-workspace-check.mjs [--app app] [--metadata .nk-work/T005/evidence/c02-cargo-metadata.json]
import fs from "node:fs";
import path from "node:path";

const args = process.argv.slice(2);
const arg = (name, def) => {
  const i = args.indexOf(`--${name}`);
  return i >= 0 && args[i + 1] ? args[i + 1] : def;
};

const appDir = arg("app", "app");
const metaPath = arg("metadata", ".nk-work/T005/evidence/c02-cargo-metadata.json");
const depsPath = arg("deps", "app/docs/architecture/dependencies.json");
const problems = [];
const P = (msg) => problems.push(msg);

// 1. Check rust-toolchain.toml
const tcPath = path.join(appDir, "rust-toolchain.toml");
if (!fs.existsSync(tcPath)) P("缺少 app/rust-toolchain.toml");
else {
  const tc = fs.readFileSync(tcPath, "utf8");
  if (!/channel\s*=\s*"1\.100\.1"/.test(tc)) P("rust-toolchain.toml 未锁定 channel = \"1.100.1\"");
  if (!tc.includes('"rustfmt"') || !tc.includes('"clippy"')) P("rust-toolchain.toml 缺少 rustfmt 或 clippy 组件");
}

// 2. Parse [workspace.dependencies] from app/Cargo.toml
const cargoTomlPath = path.join(appDir, "Cargo.toml");
const cargoToml = fs.readFileSync(cargoTomlPath, "utf8");
const depSection = cargoToml.split("[workspace.dependencies]")[1] ?? "";
const registeredCrates = new Map(
  JSON.parse(fs.readFileSync(depsPath, "utf8"))
    .filter((d) => d.kind === "crate" && d.scope === "runtime")
    .map((d) => [d.name, d]),
);

const declaredRuntime = new Map();
for (const rawLine of depSection.split(/\r?\n/)) {
  const line = rawLine.trim();
  if (!line || line.startsWith("#") || line.startsWith("[")) continue;
  const m = /^([A-Za-z0-9_-]+)\s*=\s*\{(.+)\}$/.exec(line);
  if (!m) continue;
  const [, name, body] = m;
  if (body.includes("path =")) continue; // workspace member
  declaredRuntime.set(name, body);
  if (!registeredCrates.has(name)) P(`工作区声明了 T003 未登记的运行时 crate：${name}`);
  if (!/default-features\s*=\s*false/.test(body)) P(`运行时 crate 未关闭默认特性：${name}`);
  const vm = /version\s*=\s*"=([^"]+)"/.exec(body);
  if (!vm) P(`运行时 crate 未按精确版本固定（=...）：${name}`);
  else if (registeredCrates.has(name) && vm[1] !== registeredCrates.get(name).candidate_version) {
    P(`运行时 crate 版本与 T003 候选不一致：${name} (${vm[1]} vs ${registeredCrates.get(name).candidate_version})`);
  }
}
for (const name of registeredCrates.keys()) {
  if (!declaredRuntime.has(name)) P(`T003 登记的运行时 crate 未在工作区声明：${name}`);
}

// 3. Check member boundaries via cargo metadata
if (!fs.existsSync(metaPath)) P(`缺少 cargo metadata 文件：${metaPath}`);
else {
  const meta = JSON.parse(fs.readFileSync(metaPath, "utf8"));
  const pkgById = new Map(meta.packages.map((p) => [p.id, p]));
  const resolveById = new Map((meta.resolve?.nodes ?? []).map((n) => [n.id, n]));
  const memberNames = meta.workspace_members.map((id) => pkgById.get(id)?.name).filter(Boolean).sort();
  const expectedMembers = ["nookrel-adapters", "nookrel-contracts", "nookrel-domain", "nookrel-server", "nookrel-web"];
  if (JSON.stringify(memberNames) !== JSON.stringify(expectedMembers)) {
    P(`工作区成员不符：实际 ${JSON.stringify(memberNames)}，预期 ${JSON.stringify(expectedMembers)}`);
  }

  const forbiddenForPure = new Set(["axum", "axum-extra", "tower", "tower-http", "reqwest", "rmcp", "rusqlite", "tokio", "hyper"]);
  for (const pureName of ["nookrel-contracts", "nookrel-domain"]) {
    const pkg = meta.packages.find((p) => p.name === pureName);
    if (!pkg) continue;
    // BFS transitive deps
    const seen = new Set();
    const queue = [pkg.id];
    while (queue.length) {
      const id = queue.shift();
      if (seen.has(id)) continue;
      seen.add(id);
      const node = resolveById.get(id);
      for (const dep of node?.deps ?? []) {
        const dp = pkgById.get(dep.pkg);
        if (dp && forbiddenForPure.has(dp.name)) {
          P(`纯净层 ${pureName} 不得依赖 Web 框架、驱动或异步运行时：发现 ${dp.name}`);
        }
        queue.push(dep.pkg);
      }
    }
  }
}

const ok = problems.length === 0;
console.log(JSON.stringify({ ok, declared_runtime_crates: declaredRuntime.size, registered_runtime_crates: registeredCrates.size, problems }));
process.exit(ok ? 0 : 1);

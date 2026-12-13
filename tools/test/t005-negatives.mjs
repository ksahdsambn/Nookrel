#!/usr/bin/env node
// T005 C10 工具反例测试：在隔离临时副本中逐类制造偏差，确认检查工具均非零退出并点名；恢复后全部通过。
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import crypto from "node:crypto";
import { spawnSync } from "node:child_process";

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "nookrel-t005-neg-"));
let passed = 0;
let failed = 0;

function runNode(script, args) {
  const r = spawnSync(process.execPath, [script, ...args], { encoding: "utf8" });
  return { status: r.status ?? 1, stdout: r.stdout ?? "", stderr: r.stderr ?? "" };
}

function check(name, cond, detail = "") {
  if (cond) {
    passed++;
    console.log(`ok ${passed + failed} - ${name}`);
  } else {
    failed++;
    console.log(`not ok ${passed + failed} - ${name} :: ${detail}`);
  }
}

try {
  // 1. License negatives
  {
    const baseLic = JSON.parse(fs.readFileSync("app/THIRD-PARTY-LICENSES.json", "utf8"));
    const bad1 = path.join(tmp, "lic-forbidden.json");
    const d1 = structuredClone(baseLic);
    d1.packages[0].license = "GPL-2.0-only";
    fs.writeFileSync(bad1, JSON.stringify(d1));
    const r1 = runNode("tools/nk-license-check.mjs", ["--licenses", bad1]);
    check("L01 许可清单出现禁止许可 GPL-2.0-only 被拒", r1.status !== 0 && r1.stdout.includes("GPL-2.0-only"), r1.stdout);

    const bad2 = path.join(tmp, "lic-missing.json");
    const d2 = structuredClone(baseLic);
    d2.packages[0].license = "";
    fs.writeFileSync(bad2, JSON.stringify(d2));
    const r2 = runNode("tools/nk-license-check.mjs", ["--licenses", bad2]);
    check("L02 许可清单出现缺失许可被拒", r2.status !== 0 && r2.stdout.includes("许可缺失"), r2.stdout);

    const rOk = runNode("tools/nk-license-check.mjs", []);
    check("L03 真实许可清单恢复通过", rOk.status === 0, rOk.stdout);
  }

  // 2. i18n negatives
  {
    const locDir = path.join(tmp, "locales");
    fs.mkdirSync(locDir, { recursive: true });
    const zh = JSON.parse(fs.readFileSync("app/web/src/i18n/locales/zh-CN.json", "utf8"));
    const en = JSON.parse(fs.readFileSync("app/web/src/i18n/locales/en.json", "utf8"));

    // Missing key in en
    const enMissing = { ...en };
    delete enMissing["auth.login.submit"];
    fs.writeFileSync(path.join(locDir, "zh-CN.json"), JSON.stringify(zh));
    fs.writeFileSync(path.join(locDir, "en.json"), JSON.stringify(enMissing));
    const r1 = runNode("tools/nk-i18n-check.mjs", ["--locales", locDir]);
    check("I01 消息目录缺译被拒", r1.status !== 0 && r1.stdout.includes("auth.login.submit"), r1.stdout);

    // Parameter mismatch
    const enBadParam = { ...en, "system.status.ready": "Service ready ({wrongParam})" };
    fs.writeFileSync(path.join(locDir, "en.json"), JSON.stringify(enBadParam));
    const r2 = runNode("tools/nk-i18n-check.mjs", ["--locales", locDir]);
    check("I02 消息参数不一致被拒", r2.status !== 0 && r2.stdout.includes("参数集合不一致"), r2.stdout);

    // Third locale
    fs.writeFileSync(path.join(locDir, "en.json"), JSON.stringify(en));
    fs.writeFileSync(path.join(locDir, "fr.json"), JSON.stringify(en));
    const r3 = runNode("tools/nk-i18n-check.mjs", ["--locales", locDir]);
    check("I03 出现第三种语言被拒", r3.status !== 0 && r3.stdout.includes("fr.json"), r3.stdout);
    fs.unlinkSync(path.join(locDir, "fr.json"));

    const rOk = runNode("tools/nk-i18n-check.mjs", ["--locales", locDir]);
    check("I04 恢复后双语检查通过", rOk.status === 0, rOk.stdout);
  }

  // 3. Manifest extra file & secret scan negatives
  {
    const copyDir = path.join(tmp, "clean-copy");
    fs.mkdirSync(copyDir, { recursive: true });
    const f1 = path.join(copyDir, "a.txt");
    fs.writeFileSync(f1, "hello clean world\n");
    const h1 = crypto.createHash("sha256").update(fs.readFileSync(f1)).digest("hex").toUpperCase();
    const manifest = path.join(tmp, "manifest.json");
    fs.writeFileSync(manifest, JSON.stringify({ files: [{ path: "a.txt", sha256: h1 }] }));

    // Extra file outside manifest
    fs.writeFileSync(path.join(copyDir, "legacy.sql"), "SELECT 1;\n");
    const r1 = runNode("tools/nk-secret-scan.mjs", ["--dir", copyDir, "--manifest", manifest]);
    check("S01 清单外多出文件被拒", r1.status !== 0 && r1.stdout.includes("legacy.sql"), r1.stdout);
    fs.unlinkSync(path.join(copyDir, "legacy.sql"));

    // Secret / private key hit
    fs.writeFileSync(f1, "-----BEGIN OPENSSH PRIVATE KEY-----\nabc\n");
    const r2 = runNode("tools/nk-secret-scan.mjs", ["--dir", copyDir]);
    check("S02 私钥正文被凭据扫描拦截", r2.status !== 0 && r2.stdout.includes("PRIVATE_KEY"), r2.stdout);

    // Local Windows path hit
    fs.writeFileSync(f1, "path=C:\\Users\\Administrator\\secret\n");
    const r3 = runNode("tools/nk-secret-scan.mjs", ["--dir", copyDir]);
    check("S03 本机路径被扫描拦截", r3.status !== 0 && r3.stdout.includes("LOCAL_WIN_PATH"), r3.stdout);

    // Restore
    fs.writeFileSync(f1, "hello clean world\n");
    const rOk = runNode("tools/nk-secret-scan.mjs", ["--dir", copyDir, "--manifest", manifest]);
    check("S04 恢复后清单与凭据扫描通过", rOk.status === 0, rOk.stdout);
  }

  // 4. Workspace boundary & default-features negatives
  {
    const badApp = path.join(tmp, "bad-app");
    fs.mkdirSync(badApp, { recursive: true });
    fs.copyFileSync("app/rust-toolchain.toml", path.join(badApp, "rust-toolchain.toml"));
    const toml = fs.readFileSync("app/Cargo.toml", "utf8");
    const badToml = toml.replace(
      'serde = { version = "=1.0.230", default-features = false, features = ["std", "derive"] }',
      'serde = { version = "=1.0.230", default-features = true, features = ["std", "derive"] }',
    );
    fs.writeFileSync(path.join(badApp, "Cargo.toml"), badToml);
    const r1 = runNode("tools/nk-workspace-check.mjs", ["--app", badApp]);
    check("W01 运行时 crate 开启默认特性被拒", r1.status !== 0 && r1.stdout.includes("未关闭默认特性"), r1.stdout);

    const rOk = runNode("tools/nk-workspace-check.mjs", ["--app", "app"]);
    check("W02 真实工作区检查通过", rOk.status === 0, rOk.stdout);
  }

  console.log(`# cases=${passed + failed} failed=${failed}`);
  process.exit(failed === 0 ? 0 : 1);
} finally {
  fs.rmSync(tmp, { recursive: true, force: true });
}

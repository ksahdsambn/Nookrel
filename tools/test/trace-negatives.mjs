#!/usr/bin/env node
// T002 追踪表核对器的反例：在隔离副本上逐类制造偏差，确认 check 以非零退出并点名该类问题；
// 每类恢复后再核对一次，须重新通过。输出 TAP，任一类不符即退出 1。
//
//   node tools/test/trace-negatives.mjs
//
import fs from "node:fs";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { root, SCRATCH_DIR } from "../nk-lib.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const TOOLS = path.resolve(HERE, "..");
const rootDir = root();
const REQ = "requirements.txt";
const SURF = "i18n-surfaces.txt";

// 原样复制一份工具与追踪表源到隔离目录；核对器只读自己目录下的源文件。
function makeIsolated() {
  const dir = path.join(rootDir, SCRATCH_DIR, `trace-negatives-${process.pid}`);
  fs.mkdirSync(path.join(dir, "tools", "trace"), { recursive: true });
  for (const name of fs.readdirSync(TOOLS)) {
    if (/^nk-.*\.mjs$/.test(name)) fs.copyFileSync(path.join(TOOLS, name), path.join(dir, "tools", name));
  }
  for (const name of [REQ, SURF]) fs.copyFileSync(path.join(TOOLS, "trace", name), path.join(dir, "tools", "trace", name));
  return dir;
}

const read = (dir, name) => fs.readFileSync(path.join(dir, "tools", "trace", name), "utf8");
const write = (dir, name, text) => fs.writeFileSync(path.join(dir, "tools", "trace", name), text);

function runCheck(dir) {
  const r = spawnSync(process.execPath, [path.join(dir, "tools", "nk-trace.mjs"), "check"], {
    cwd: rootDir,
    env: { ...process.env, NOOKREL_ROOT: rootDir },
    encoding: "utf8",
  });
  let problems = null;
  try {
    problems = JSON.parse(r.stdout.trim().split("\n").pop()).problems;
  } catch {
    problems = null;
  }
  return { code: r.status, problems, stdout: r.stdout, stderr: r.stderr };
}

// 偏差以“在原文上必须命中一次的替换”表达，原文不含目标即视为脚本自身失效。
function replaceOnce(text, from, to) {
  const at = text.indexOf(from);
  if (at < 0 || text.indexOf(from, at + from.length) >= 0) throw new Error(`替换目标不存在或不唯一：${from.slice(0, 40)}`);
  return text.slice(0, at) + to + text.slice(at + from.length);
}
const dropLine = (text, prefix) => {
  const lines = text.split("\n");
  const hits = lines.filter((l) => l.startsWith(prefix));
  if (hits.length !== 1) throw new Error(`删行目标不存在或不唯一：${prefix}`);
  return lines.filter((l) => !l.startsWith(prefix)).join("\n");
};
const dupLine = (text, prefix) => {
  const lines = text.split("\n");
  const at = lines.findIndex((l) => l.startsWith(prefix));
  if (at < 0) throw new Error(`重复行目标不存在：${prefix}`);
  lines.splice(at + 1, 0, lines[at]);
  return lines.join("\n");
};

const NAV = "§02/2.1 | 能力 | 星标、最近使用、全部项目";
// “常规读写”一行只有一条追踪行；删掉后该表格行成为孤项且缺少数值登记。
// （“冷启动与空闲”同一表格行另有挑战行，删掉数值行仍属“按数值或挑战登记”，不是偏差。）
const PERF = "§14/14.2 | 数值 | 95% 的读请求";
const CASES = [
  { id: "C09-01", title: "缺行", file: REQ, expect: "O 孤项条款 §15/15.3#", apply: (t) => dropLine(t, "§15/15.3 | 交付 | 全部验收项一次签收") },
  {
    id: "C09-02",
    title: "排除项挂实施编号",
    file: REQ,
    expect: "排除项却有实施编号",
    apply: (t) => replaceOnce(t, "工时核算。 | 无 | T031,T152 |", "工时核算。 | T031 | T031,T152 |"),
  },
  {
    id: "C09-03",
    title: "同一条款既排除又实施",
    file: REQ,
    expect: "§01#1 同时登记为排除项与实施条款",
    apply: (t) => `${t}\n§01 | 排除 | 成员从项目主页进入工作 | 无 | T152 | 反例 | A02\n`,
  },
  { id: "C09-04", title: "重复行", file: REQ, expect: "重复条目", apply: (t) => dupLine(t, "§00 | 交付 | 各支持 AMD64、ARM64") },
  {
    id: "C09-05",
    title: "补验早于实施",
    file: REQ,
    expect: "补验 T001 不晚于首个实施编号 T001",
    apply: (t) => replaceOnce(t, "从零实现 | T001,T005 | T160 |", "从零实现 | T001,T005 | T001 |"),
  },
  {
    id: "C09-06",
    title: "无效任务编号",
    file: REQ,
    expect: "实施编号无效",
    apply: (t) => replaceOnce(t, "多个独立项目 | T015 | T161 |", "多个独立项目 | T999 | T161 |"),
  },
  {
    id: "C09-07",
    title: "无效验收路径",
    file: REQ,
    expect: "验收路径无效",
    apply: (t) => replaceOnce(t, "多个独立项目 | T015 | T161 | 出现第二个根团队或团队切换入口即失败 | A01", "多个独立项目 | T015 | T161 | 反例 | A29"),
  },
  {
    id: "C09-08",
    title: "不存在的短语",
    file: REQ,
    expect: "定位短语在 §00 中不存在",
    apply: (t) => replaceOnce(t, "§00 | 能力 | 单实例一个根团队，多个独立项目", "§00 | 能力 | 单实例两个根团队"),
  },
  {
    id: "C09-09",
    title: "不唯一的短语",
    file: REQ,
    expect: "定位短语在 §02/2.3 中不唯一",
    apply: (t) => `${t}\n§02/2.3 | 能力 | 语言 | T005 | T153 | 反例 | A22\n`,
  },
  { id: "C09-10", title: "删除四导航行", file: REQ, expect: "四导航之“项目”未关联 T031", apply: (t) => dropLine(t, NAV) },
  { id: "C09-11", title: "删除性能指标行", file: REQ, expect: "性能指标未完整关联", apply: (t) => dropLine(t, PERF) },
  {
    id: "C09-12",
    title: "表面登记缺负责人",
    file: SURF,
    expect: "2.3 登记行缺少负责人、测试编号或预期：页面",
    apply: (t) => replaceOnce(t, "页面 | 网页层（路由与页面） |", "页面 |  |"),
  },
  {
    id: "C09-13",
    title: "表面依据在 PRD 中不存在",
    file: SURF,
    expect: "2.3 登记行的依据在 PRD 中不存在",
    apply: (t) => replaceOnce(t, "§02/2.3|覆盖所有产品提供的页面", "§02/2.3|覆盖所有产品提供的网页"),
  },
  {
    id: "C09-14",
    title: "数值条款的短语不含数字",
    file: REQ,
    expect: "数值条款的定位短语须含数字",
    apply: (t) => replaceOnce(t, "§13/13.3 | 数值 | 应用缓存总计 8 MiB", "§13/13.3 | 数值 | 模型流上限三路"),
  },
  {
    id: "C09-15",
    title: "排除项缺核验编号",
    file: REQ,
    expect: "排除项须有核验其不存在的补验编号",
    apply: (t) => replaceOnce(t, "工时核算。 | 无 | T031,T152 |", "工时核算。 | 无 | — |"),
  },
  {
    id: "C09-16",
    title: "验收路径未被引用",
    file: REQ,
    expect: "未被引用的验收路径 15.2-5",
    apply: (t) => replaceOnce(t, "即失败 | 15.2-5", "即失败 | 15.2-4"),
  },
  {
    id: "C09-17",
    title: "未知类型",
    file: REQ,
    expect: "未知类型 说明",
    apply: (t) => replaceOnce(t, "§00 | 描述 | 第 14 节为待验证目标", "§00 | 说明 | 第 14 节为待验证目标"),
  },
  {
    id: "C09-18",
    title: "指定核对：部署条款缺复验编号",
    file: REQ,
    expect: "双部署双架构条款未完整关联",
    apply: (t) => replaceOnce(t, "各支持 AMD64、ARM64 | T008 | T158,T195 |", "各支持 AMD64、ARM64 | T008 | T194 |"),
  },
  {
    id: "C09-19",
    title: "指定核对：AI 填充列归类不符",
    file: REQ,
    expect: "结构化数据表条款归类不符",
    apply: (t) => replaceOnce(t, "§07/7.2 | 能力 | AI 填充 | T126 | T145,T169 |", "§07/7.2 | 能力 | AI 填充 | T070 | T145,T169 |"),
  },
  {
    id: "C09-20",
    title: "指定核对：工作簿条款越出区间",
    file: REQ,
    expect: "工作簿与导入导出条款的首个实施编号不在 T081–T102",
    apply: (t) => replaceOnce(t, "追加行、创建工作表、重算、核验结果、保存版本并导出 | T097,T127,T133,T138 |", "追加行、创建工作表、重算、核验结果、保存版本并导出 | T127,T133,T138 |"),
  },
  {
    id: "C09-21",
    title: "指定核对：单进程限制条款未关联",
    file: REQ,
    expect: "单进程限制条款未关联",
    apply: (t) => replaceOnce(t, "拒绝无限线程、队列、日志、缓存和全量加载 | T007,T013 | T155,T157 |", "拒绝无限线程、队列、日志、缓存和全量加载 | T005 | T155,T157 |"),
  },
  {
    id: "C09-22",
    title: "指定核对：负载说明未按数值或挑战登记",
    file: REQ,
    expect: "14.2 负载与挑战条件未按数值或挑战登记并关联 A22",
    apply: (t) => replaceOnce(t, "§14/14.2 | 挑战 | 以下业务负载与资源指标同时纳入签收。", "§14/14.2 | 能力 | 以下业务负载与资源指标同时纳入签收。"),
  },
  {
    id: "C09-23",
    title: "删除必需的表面登记行",
    file: SURF,
    expect: "2.3 表面登记缺少：辅助技术",
    apply: (t) => dropLine(t, "辅助技术 | 网页层（可访问性）"),
  },
  {
    id: "C09-24",
    title: "删除整个数据不变量小节",
    file: SURF,
    expect: "2.3 登记缺少“数据不变量”一节或为空",
    // “数据不变量”是文件最后一节：截掉标题及其后全部行。
    apply: (t) => t.slice(0, t.indexOf("## 数据不变量")),
  },
  {
    id: "C09-25",
    title: "指定核对：同块另一行的首个实施编号越出区间",
    file: REQ,
    expect: "结构化数据表条款的首个实施编号不在",
    // 该条款块首行落在 T059–T080；只把第二行首个列出的编号改到区间之外，逐行核对须识别。
    apply: (t) => replaceOnce(t, "不泄露原值 | T063,T022 |", "不泄露原值 | T022,T063 |"),
  },
  {
    id: "C09-26",
    title: "指定核对：单进程限制条款的表格行",
    file: REQ,
    expect: "单进程限制条款未关联",
    apply: (t) => replaceOnce(t, "每架构镜像压缩后不超过 80 MB | T008 | T155,T158 |", "每架构镜像压缩后不超过 80 MB | T154 | T155,T158 |"),
  },
];

function main() {
  const dir = makeIsolated();
  const out = [];
  let failed = 0;
  try {
    const baseline = runCheck(dir);
    out.push(`1..${CASES.length + 1}`);
    out.push(`ok 1 - 原样副本通过双向核对`);
    if (baseline.code !== 0) {
      failed++;
      out[out.length - 1] = "not ok 1 - 原样副本通过双向核对";
      out.push(`# 原样副本即失败：${JSON.stringify(baseline.problems ?? baseline.stderr).slice(0, 300)}`);
    }
    CASES.forEach((c, i) => {
      const original = read(dir, c.file);
      let ok = true;
      const notes = [];
      try {
        write(dir, c.file, c.apply(original));
      } catch (e) {
        ok = false;
        notes.push(`# 制造偏差失败：${e.message}`);
      }
      const broken = ok ? runCheck(dir) : null;
      if (ok) {
        const hit = Array.isArray(broken.problems) && broken.problems.some((p) => p.includes(c.expect));
        if (broken.code === 0) {
          ok = false;
          notes.push("# 偏差未被识别：check 退出 0");
        } else if (!hit) {
          ok = false;
          notes.push(`# 未点名预期问题“${c.expect}”：${JSON.stringify(broken.problems ?? broken.stderr).slice(0, 300)}`);
        }
      }
      // 恢复原样后须重新通过。
      write(dir, c.file, original);
      const restored = runCheck(dir);
      if (restored.code !== 0) {
        ok = false;
        notes.push(`# 恢复后未通过：${JSON.stringify(restored.problems ?? restored.stderr).slice(0, 300)}`);
      }
      if (!ok) failed++;
      out.push(`${ok ? "ok" : "not ok"} ${i + 2} - ${c.id} ${c.title}${broken && broken.code !== null ? `（退出 ${broken.code}）` : ""}`);
      out.push(...notes);
    });
    out.push(`# cases=${CASES.length + 1} failed=${failed} source=${path.relative(rootDir, path.join(TOOLS, "trace", REQ)).split(path.sep).join("/")}`);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
  process.stdout.write(out.join("\n") + "\n");
  return failed ? 1 : 0;
}

process.exit(main());

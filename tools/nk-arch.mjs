#!/usr/bin/env node
// T003 架构与依赖决策核对：领域逐条比对、单体边界、依赖登记、注册表快照、许可、商业边界、
// 字体与参考环境授权、SQLite、MCP、分发条件、双语规范与第 16 节官方资料，并核对追踪表关联条款的落点。
//
//   node tools/nk-arch.mjs check     任一问题即非零退出
//   node tools/nk-arch.mjs render    生成 app/docs/architecture/T003-架构与依赖决策.md
//   node tools/nk-arch.mjs verify    从磁盘重读，与按决策源和快照重新生成的结果逐行比对（生成时间一行除外）
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { ARCH_DIR, RENDERED_FILE, DECISION_FILES, evaluate } from "./nk-arch-lib.mjs";
import { root, stamp, sha256, sha256File, log } from "./nk-lib.mjs";

const rootDir = root();
const OUT = path.join(rootDir, ARCH_DIR, RENDERED_FILE);
const cell = (s) => String(s ?? "").replace(/\|/g, "\\|").replace(/\r?\n/g, " ").trim();
const list = (a) => (Array.isArray(a) && a.length ? a.map(cell).join("；") : "—");
const srcText = (s) => (s ? `[${cell(s.title)}](${s.url})（${s.accessed}）` : "—");
const srcs = (a) => (Array.isArray(a) ? a.map(srcText).join("；") : "—");

// 可读决策记录：全部内容来自决策源与快照，不含手工维护的第二份事实。
export function renderText(ev, generated) {
  const { d, f, fx, landing, counts } = ev;
  const snap = d.snapshot ?? {};
  const deps = d.dependencies ?? [];
  const classes = d.licensing?.classes ?? [];
  const className = new Map(classes.map((c) => [c.id, c.spdx.join("、") || c.id]));
  const o = [];
  const table = (head, rows) => {
    o.push(`| ${head.map(cell).join(" | ")} |`, `| ${head.map(() => "---").join(" | ")} |`, ...rows.map((r) => `| ${r.map(cell).join(" | ")} |`), "");
  };
  o.push("# T003 架构与依赖决策", "");
  o.push(`生成于 ${generated}。依据 PRD 第 13.1、13.2、13.3 节与第 16 节及追踪表中实施编号含 T003 的关联条款。${cell(d.layers?.principle ?? "")}`, "");
  o.push("本文件由 `node tools/nk-arch.mjs render` 从 `app/docs/architecture/` 下的决策源和注册表快照生成，不手工编辑；`verify` 退出 0 表示与源一致。", "");

  o.push("## 1 核对结论", "");
  table(
    ["项目", "结果"],
    [
      ["领域决策", `${counts.layers ?? 0} 个领域与 PRD 13.1 表逐字一致`],
      ["单体边界", `${counts.boundary_rules ?? 0} 条规则；常驻依赖禁止清单 ${counts.resident_reject ?? 0} 类`],
      ["依赖登记", `${counts.deps ?? 0} 项，其中运行时 ${counts.runtime_deps ?? 0} 项、候选 ${counts.candidates ?? 0} 项`],
      ["注册表快照", `${counts.snapshot_packages ?? 0} 个包、${counts.snapshot_sources ?? 0} 个来源；抓取于 ${cell(snap.fetched_at_local ?? "缺失")}`],
      ["许可", `仓库 GNU AGPL 第三版；${counts.license_classes ?? 0} 个许可族均有再分发条件`],
      ["SQLite", `${cell(d.sqlite?.rusqlite_version ?? "未知")} 内置 SQLite ${cell(d.sqlite?.candidate_version ?? "未知")}；具名 WAL 修复 ${counts.wal_fixes ?? 0} 项，窗口内提到 WAL 的发布 ${counts.wal_mention_releases ?? 0} 个`],
      ["MCP", `${cell(d.mcp?.sdk ?? "RMCP")} ${cell(d.mcp?.sdk_version ?? "未知")}，最新协议版本 ${cell(d.mcp?.latest_protocol_version ?? "未知")}，已知 ${d.mcp?.protocol_versions?.length ?? 0} 个`],
      ["双语", `术语 ${counts.glossary ?? 0} 条；消息标识、参数、复数与回退顺序已登记`],
      ["关联条款落点", `${counts.trace_landed ?? 0}/${counts.trace_rows ?? 0}`],
      ["问题", `${ev.problems.length} 项${ev.problems.length ? "：" + ev.problems.slice(0, 5).map(cell).join("；") : ""}`],
    ],
  );

  o.push("## 2 单体边界与资源隔离", "");
  table(["规则", "取值", "说明", "PRD 原文"], (d.boundaries?.rules ?? []).map((r) => [r.id, String(r.value), r.text, r.quote]));
  table(
    ["禁止的常驻依赖", "示例", "验证编号"],
    (d.boundaries?.resident_reject ?? []).map((r) => [r.category, list(r.examples), list(r.verify)]),
  );
  o.push(`特性策略：${cell(d.boundaries?.feature_policy?.text ?? "")}`, "");

  o.push("## 3 分层决策", "");
  for (const l of d.layers?.layers ?? []) {
    table(["领域", "选型（PRD 原文）", "职责与资源边界（PRD 原文）"], [[`${l.name}（${l.prd_clause}）`, l.selection, l.boundary]]);
    table(["依据", "限制", "替代候选", "同负载实测", "验证编号"], [[srcs(l.basis), list(l.limits), l.alternatives.map((a) => `${a.name}：${a.status}，${a.reason}`).join("；"), list(l.measure), list(l.verify)]]);
  }

  o.push("## 4 依赖登记", "");
  o.push("版本与许可是快照抓取时注册表或官方清单给出的值；实际锁定的版本在 T005 由锁文件确定。", "");
  table(
    ["标识", "类别", "领域", "作用域", "版本", "许可", "再分发条件", "启用特性", "决策", "同负载实测", "验证编号", "限制", "替代候选"],
    deps.map((e) => [
      e.id,
      e.kind,
      e.layer,
      e.scope,
      e.candidate_version ?? "—",
      e.license ?? "—",
      (e.condition ?? []).map((c) => `${c}（${className.get(c) ?? c}）`).join("；") || "—",
      e.features ? `${e.features.default ? "默认" : "默认关闭"}；${list(e.features.enable)}${e.feature_note ? `。${cell(e.feature_note)}` : ""}` : "—",
      e.decision === "fixed" ? "固定" : e.decision === "candidate" ? "候选" : "辅助",
      list(e.measure),
      list(e.verify),
      list(e.limits),
      list(e.alternatives),
    ]),
  );

  o.push("## 5 许可与再分发条件", "");
  const li = d.licensing ?? {};
  o.push(`仓库许可：${cell(li.repository_license?.text)}（${cell(li.repository_license?.spdx)}），正文来源 ${srcText(li.repository_license?.source)}。${cell(li.repository_license?.note ?? "")}`, "");
  table(["交付物", "负责编号", "补验编号", "存放位置"], (li.deliverables ?? []).map((x) => [x.name, list(x.owner), list(x.reverify), x.where]));
  table(["许可族", "SPDX 标识", "再分发条件", "正文来源"], classes.map((c) => [c.id, list(c.spdx), list(c.conditions), srcText(c.source)]));
  o.push(`不进入分发物的许可：${list(li.forbidden?.spdx)}；特征：${list(li.forbidden?.patterns)}。${cell(li.forbidden?.reason ?? "")}`, "");
  table(["组件", "开源部分", "商业部分", "结论", "依据", "验证编号"], (li.commercial ?? []).map((c) => [c.id, list(c.open), list(c.commercial), c.conclusion, srcs(c.sources), list(c.verify)]));
  // 快照从所引正文的标题句识别出的许可：结论所依赖的正文须与登记的许可对得上。
  table(["许可正文地址", "识别出的许可"], Object.entries(fx.license_texts ?? {}).map(([url, hit]) => [url, Object.keys(hit).filter((k) => hit[k]).join("、") || "未识别"]));
  const fonts = li.fonts ?? {};
  o.push(`字体：界面${cell(fonts.ui)} ${cell(fonts.bundled ?? "")}`, "");
  table(["PDF 字体候选", "许可", "用途", "限制", "依据"], (fonts.candidates ?? []).map((c) => [c.name, c.spdx, c.purpose, list(c.limits), srcs(c.sources)]));
  o.push(`字体结论：${cell(fonts.conclusion)} 正文来源 ${srcText(fonts.source)}；验证编号 ${list(fonts.verify)}。`, "");
  const excel = li.excel ?? {};
  table(
    ["项目", "内容"],
    [
      ["参考环境", excel.environment],
      ["许可要求", excel.license_requirement],
      ["可以保存", list(excel.may_keep)],
      ["不得再分发", list(excel.must_not_redistribute)],
      ["依据", srcs(excel.sources)],
      ["缺口", excel.gap],
      ["验证编号", list(excel.verify)],
    ],
  );

  o.push("## 6 部署边界与二进制分发条件", "");
  const dist = d.distribution ?? {};
  const targetState = (c) => {
    const t = fx.rust?.targets?.[c];
    return `${c}：工具链${t?.toolchain ? "有" : "无"}、标准库${t?.std ? "有" : "无"}、clippy ${t?.clippy ? "有" : "无"}、rustfmt ${t?.rustfmt ? "有" : "无"}`;
  };
  table(["架构", "候选目标", "决策", "理由", "同负载实测", "验证编号", "稳定通道清单"], (dist.targets ?? []).map((t) => [t.arch, list(t.candidates), t.decision, t.reason, list(t.measure), list(t.verify), t.candidates.map(targetState).join("；")]));
  table(
    ["对象", "内容", "禁止项"],
    [
      ["原生分发物", list(dist.native?.contents), list(dist.native?.forbidden)],
      ["镜像", list(dist.image?.contents), list(dist.image?.forbidden)],
    ],
  );
  table(
    ["项目", "内容"],
    [
      ["原生服务", dist.native?.service],
      ["原生安装", dist.native?.install],
      ["镜像构建", dist.image?.build],
      ["镜像用户", dist.image?.user],
      ["镜像根文件系统", dist.image?.root_filesystem],
      ["编排", dist.image?.compose],
      ["健康检查", dist.image?.health],
      ["静态资源", `${dist.static_assets?.built_on ?? ""}预制 ${list(dist.static_assets?.precompress)}，嵌入程序：${dist.static_assets?.embedded ? "是" : "否"}`],
      ["TLS", `直接终止：${dist.tls?.direct}；可信反代：${dist.tls?.proxy}；核对：${list(dist.tls?.checks)}`],
      ["限制", list(dist.limits)],
    ],
  );
  o.push(`依据：${srcs(dist.sources)}`, "");

  o.push("## 7 SQLite 候选版本核查", "");
  const s = d.sqlite ?? {};
  table(
    ["项目", "内容"],
    [
      ["驱动与候选版本", `${cell(s.rusqlite_version)} 内置 SQLite ${cell(s.candidate_version)}，源码标识 ${cell(s.source_id)}`],
      ["版本头文件来源", srcText(s.header_source)],
      ["内置编译选项", list(fx.sqlite?.compile_flags)],
      ["驱动特性", list(fx.sqlite?.rusqlite_features)],
      ["FTS5", `须启用 ${list(s.fts5?.required_flags)}；文档所列内置分词器 ${list(s.fts5?.built_in_tokenizers)}；${cell(s.fts5?.plan)}；来源 ${srcText(s.fts5?.source)}；验证编号 ${list(s.fts5?.verify)}`],
      ["在线备份接口", `${cell(s.backup?.api)}；须启用特性 ${list(s.backup?.required_feature)}；来源 ${srcText(s.backup?.source)}；验证编号 ${list(s.backup?.verify)}`],
      ["WAL 模式", `${cell(s.wal?.mode)}；依据 ${srcs(s.wal?.sources)}`],
      ["发布日志窗口", `${cell(fx.sqlite?.window?.from)} 至 ${cell(fx.sqlite?.window?.to)}，共 ${fx.sqlite?.window?.releases ?? "—"} 个版本`],
      ["WAL 结论", s.wal?.conclusion],
      ["WebAssembly 目标", `${cell(s.wasm_target?.target)}：${cell(s.wasm_target?.support)}；来源 ${srcText(s.wasm_target?.source)}；验证编号 ${list(s.wasm_target?.verify)}`],
      ["限制", list(s.limits)],
      ["验证编号", list(s.verify)],
    ],
  );
  table(
    ["具名修复", "影响范围", "修复版本", "回移版本", "候选是否包含", "依据（WAL 文档原文）"],
    (s.wal?.named_fixes ?? []).map((x) => [`${x.name}（${x.source_name}）`, `${x.affected_from} 至 ${x.affected_through}`, `${x.fixed_in}（${x.fixed_on}）`, list(x.backports), x.included ? "已包含" : "未包含", list(x.quotes)]),
  );
  table(
    ["发布版本", "发布日志中提到 WAL 的句子"],
    (s.wal?.release_log_mentions ?? []).map((m) => [m.version, list(m.mentions)]),
  );

  o.push("## 8 MCP 协议与授权规范", "");
  const m = d.mcp ?? {};
  table(
    ["项目", "内容"],
    [
      ["SDK 与版本", `${cell(m.sdk)} ${cell(m.sdk_version)}`],
      ["已知协议版本", list(m.protocol_versions)],
      ["最新协议版本", m.latest_protocol_version],
      ["服务端特性", m.server_feature],
      ["客户端特性", m.client_feature],
      ["第二监听端口", m.second_listen_port ? "需要" : "不需要"],
      ["承担的角色", list(m.roles)],
      ["授权框架", `${cell(m.authorization?.framework)}；资源服务器：${m.authorization?.resource_server ? "是" : "否"}；受保护资源元数据 ${cell(m.authorization?.protected_resource_metadata)}；规范版本 ${cell(m.authorization?.spec_version)}`],
      ["授权服务器发现", list(m.authorization?.server_discovery)],
      ["客户端注册", list(m.authorization?.client_registration)],
      ["说明", m.authorization?.note],
      ["限制", list(m.limits)],
      ["依据", srcs(m.sources)],
      ["验证编号", list(m.verify)],
    ],
  );

  o.push("## 9 双语术语、消息格式、复数与参数规范", "");
  const i18n = d.i18n ?? {};
  table(
    ["项目", "内容"],
    [
      ["支持的语言", `默认 ${i18n.default}；${list(i18n.supported)}`],
      ["消息标识格式", `${cell(i18n.message_id?.pattern)}，示例 ${cell(i18n.message_id?.example)}`],
      ["消息标识规则", list(i18n.message_id?.rules)],
      ["参数语法", `${cell(i18n.parameters?.syntax)}，参数名 ${cell(i18n.parameters?.name_pattern)}`],
      ["参数规则", list(i18n.parameters?.rules)],
      ["格式化函数", list(i18n.format_functions)],
      ["复数类别", Object.entries(i18n.plural?.categories ?? {}).map(([k, v]) => `${k}：${v.join("、")}`).join("；")],
      ["复数语法", i18n.plural?.syntax],
      ["复数规则", list(i18n.plural?.rules)],
      ["缺失条目", `运行时：${cell(i18n.missing_key?.runtime)}；构建时：${cell(i18n.missing_key?.build)}`],
      ["回退顺序", list(i18n.fallback_order)],
      ["跨语言稳定", list(i18n.stable_across_languages)],
      ["按语言显示", list(i18n.display_by_language)],
      ["语言选择不得改变", list(i18n.invariants)],
      ["保持原文", list(i18n.kept_verbatim)],
      ["切换语言是否调用模型", i18n.no_model_on_switch ? "否" : "是"],
      ["验证编号", list(i18n.verify)],
    ],
  );
  table(["表面", "语言选择规则"], (i18n.surface_rules ?? []).map((r) => [r.surface, r.rule]));
  const terms = d.glossary?.terms ?? [];
  table(["主导航（简体中文）", "主导航（英语）"], terms.filter((t) => t.nav).map((t) => [t["zh-CN"], t.en]));
  o.push(`术语表（${terms.length} 条）：${cell(d.glossary?.source)}`, "");
  table(
    ["编号", "简体中文", "英语", "备注"],
    terms.map((t) => [t.id, t["zh-CN"], t.en, t.note ?? ""]),
  );
  for (const r of d.glossary?.rules ?? []) o.push(`- ${r}`);
  o.push("");

  o.push("## 10 第 16 节官方资料核对", "");
  const ref = d.references ?? {};
  table(["交付记录", "负责编号", "补验编号", "存放位置"], (ref.intro?.records ?? []).map((r) => [r.item, list(r.owner), list(r.reverify), r.where]));
  table(
    ["条款", "PRD 所列资料", "核对事项", "结论", "实际依据", "验证编号"],
    f.refs.map((row) => {
      const hit = (ref.rows ?? []).find((r) => r.clause === row.id);
      return [
        row.id,
        row.sources.replace(/\]\(/g, "（").replace(/\)/g, "）"),
        row.check,
        hit?.conclusion ?? "缺少结论",
        srcs(hit?.sources ?? []),
        list(hit?.verify),
      ];
    }),
  );
  table(
    ["PRD 所列地址", "探测结果"],
    (fx.prd_urls ?? []).map((p) => [p.url, p.ok ? "可达" : `不可达：${p.status}${p.error ? `，${p.error}` : ""}`]),
  );
  for (const row of ref.rows ?? []) if (row.prd_url_note) o.push(`- ${row.clause}：${row.prd_url_note}`);
  o.push("");

  o.push("## 11 追踪表关联条款落点", "");
  table(["追踪行", "条款", "类型", "定位短语", "实施编号", "落点"], landing.map((l) => [l.id, l.block, l.type, l.phrase, l.impl.join("、"), list(l.files)]));

  o.push("## 12 注册表快照", "");
  o.push(`抓取时间 ${cell(snap.fetched_at_local)}（UTC ${cell(snap.fetched_at_utc)}）；工具链 rustc ${cell(fx.rust?.rustc)}、cargo ${cell(fx.rust?.cargo)}、clippy ${cell(fx.rust?.clippy)}、rustfmt ${cell(fx.rust?.rustfmt)}（清单日期 ${cell(fx.rust?.manifest_date)}）。`, "");
  table(
    ["注册表", "名称", "最新稳定版", "许可", "最低 Rust 版本", "发布日期", "尝试次数"],
    (snap.packages ?? []).map((p) => [p.registry, p.name, p.latest, p.license ?? "—", p.msrv ?? "—", p.published_at ?? "—", String(Array.isArray(p.attempts) ? p.attempts.join("+") : p.attempts)]),
  );
  table(
    ["地址", "状态", "字节", "摘要", "抓取方式"],
    (snap.sources ?? []).map((s) => [s.url, s.ok ? "成功" : `失败 ${s.status}`, s.bytes, s.sha256 ?? "—", s.via]),
  );
  return o.join("\n") + "\n";
}

function doCheck() {
  const ev = evaluate(rootDir);
  const d = ev.d ?? {};
  log({ ok: ev.problems.length === 0, problems: ev.problems, ...ev.counts, layers: d.layers?.layers?.length, snapshot_on: d.snapshot?.fetched_on ?? null });
  return ev.problems.length ? 1 : 0;
}

function doRender() {
  const ev = evaluate(rootDir);
  if (ev.problems.length) {
    log({ ok: false, code: "PROBLEMS", problems: ev.problems, hint: "先解决问题再生成" });
    return 3;
  }
  const text = renderText(ev, stamp().local);
  fs.writeFileSync(OUT, text, "utf8");
  log({ ok: true, op: "render", file: `${ARCH_DIR}/${RENDERED_FILE}`, bytes: Buffer.byteLength(text), lines: text.split("\n").length - 1, sha256: sha256(Buffer.from(text, "utf8")) });
  return 0;
}

function doVerify() {
  if (!fs.existsSync(OUT)) {
    log({ ok: false, code: "RENDER_MISSING", file: OUT });
    return 3;
  }
  const disk = fs.readFileSync(OUT, "utf8").split("\n");
  const ev = evaluate(rootDir);
  const fresh = renderText(ev, "").split("\n");
  const skip = (l) => l.startsWith("生成于 ");
  let firstDiff = null;
  const n = Math.max(disk.length, fresh.length);
  for (let i = 0; i < n; i++) {
    const a = disk[i] ?? null;
    const b = fresh[i] ?? null;
    if (a === b || (a !== null && b !== null && skip(a) && skip(b))) continue;
    firstDiff = i + 1;
    break;
  }
  const ok = firstDiff === null && ev.problems.length === 0;
  log({ ok, file: `${ARCH_DIR}/${RENDERED_FILE}`, bytes: fs.statSync(OUT).size, sha256: sha256File(OUT), matches_sources: firstDiff === null, first_diff_line: firstDiff, problems: ev.problems, landing: `${ev.counts.trace_landed ?? 0}/${ev.counts.trace_rows ?? 0}` });
  return ok ? 0 : 3;
}

function main() {
  const cmd = process.argv[2];
  switch (cmd) {
    case "check":
      return doCheck();
    case "render":
      return doRender();
    case "verify":
      return doVerify();
    default:
      log({ ok: false, code: "USAGE", usage: "check | render | verify" });
      return 2;
  }
}

// 被其他模块导入时不执行命令。
if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) process.exit(main());

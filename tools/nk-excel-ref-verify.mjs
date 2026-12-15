#!/usr/bin/env node
// T081 Excel 独立参考工作簿集与逐格比对规则校验器（含 7 类负向反例测试）
// 用法：node tools/nk-excel-ref-verify.mjs [--out .nk-work/T081/evidence/t081-c02-verify.json]
import fs from "node:fs";
import path from "node:path";
import crypto from "node:crypto";

const args = process.argv.slice(2);
const outIdx = args.indexOf("--out");
const outPath = outIdx >= 0 ? args[outIdx + 1] : null;

const REF_DIR = path.resolve("app/fixtures/excel-reference");
const MANIFEST_PATH = path.join(REF_DIR, "manifest.json");
const EXPECTED_PATH = path.join(REF_DIR, "expected-cells.json");

const REQUIRED_FUNCTIONS = [
  "IF", "IFS", "AND", "OR", "IFERROR",
  "SUMIFS", "COUNTIFS", "AVERAGEIFS", "SUMPRODUCT", "SUBTOTAL",
  "XLOOKUP", "VLOOKUP", "INDEX", "MATCH",
  "FILTER", "SORT", "UNIQUE", "SEQUENCE",
  "TEXT", "TEXTJOIN", "DAYS", "DATEDIF", "EOMONTH", "WORKDAY", "NETWORKDAYS",
  "ROUND", "PMT", "NPV", "IRR", "LET",
];

function sha256File(p) {
  return crypto.createHash("sha256").update(fs.readFileSync(p)).digest("hex").toUpperCase();
}

// PRD §8.3 逐格比对函数：供 T081 反例验证与后续 T086–T097 复用
export function compareCell(expected, actual) {
  if (expected.value_type !== actual.value_type) {
    return { ok: false, reason: `TYPE_MISMATCH: expected ${expected.value_type}, got ${actual.value_type}` };
  }
  const es = expected.spill_shape ?? [1, 1];
  const as = actual.spill_shape ?? [1, 1];
  if (es[0] !== as[0] || es[1] !== as[1]) {
    return { ok: false, reason: `ARRAY_SHAPE_MISMATCH: expected [${es}], got [${as}]` };
  }
  switch (expected.compare_mode) {
    case "error_exact":
      return expected.error_code === actual.error_code
        ? { ok: true }
        : { ok: false, reason: `ERROR_MISMATCH: expected ${expected.error_code}, got ${actual.error_code}` };
    case "bool_exact":
      return expected.value === actual.value
        ? { ok: true }
        : { ok: false, reason: `BOOL_MISMATCH: expected ${expected.value}, got ${actual.value}` };
    case "string_exact":
      return expected.value === actual.value
        ? { ok: true }
        : { ok: false, reason: `STRING_MISMATCH: expected ${JSON.stringify(expected.value)}, got ${JSON.stringify(actual.value)}` };
    case "empty_exact":
      return actual.value === null || actual.value === undefined
        ? { ok: true }
        : { ok: false, reason: `EMPTY_MISMATCH: got ${JSON.stringify(actual.value)}` };
    case "date_serial_exact":
      return Number(expected.value) === Number(actual.value)
        ? { ok: true }
        : { ok: false, reason: `DATE_SERIAL_MISMATCH: expected ${expected.value}, got ${actual.value}` };
    case "currency_display_exact": {
      const eCents = Math.round(Number(expected.value) * 100);
      const aCents = Math.round(Number(actual.value) * 100);
      if (eCents !== aCents) {
        return { ok: false, reason: `CURRENCY_MISMATCH: expected ${eCents} cents, got ${aCents} cents` };
      }
      if (expected.display_text && actual.display_text && expected.display_text !== actual.display_text) {
        return { ok: false, reason: `CURRENCY_DISPLAY_MISMATCH: expected ${expected.display_text}, got ${actual.display_text}` };
      }
      return { ok: true };
    }
    case "float_1e9": {
      const e = Number(expected.value);
      const a = Number(actual.value);
      const absErr = Math.abs(e - a);
      const relErr = e === 0 ? absErr : absErr / Math.abs(e);
      if (absErr <= 1e-9 || relErr <= 1e-9) return { ok: true };
      return { ok: false, reason: `FLOAT_TOLERANCE_EXCEEDED: abs=${absErr}, rel=${relErr}` };
    }
    default:
      return { ok: false, reason: `UNKNOWN_COMPARE_MODE: ${expected.compare_mode}` };
  }
}

const problems = [];
const manifest = JSON.parse(fs.readFileSync(MANIFEST_PATH, "utf8"));
const expected = JSON.parse(fs.readFileSync(EXPECTED_PATH, "utf8"));

// 1. Environment & version metadata
if (manifest.excel_environment?.application_name !== "Microsoft Excel") {
  problems.push("MISSING_EXCEL_APP_NAME");
}
if (!manifest.excel_environment?.version_report || !manifest.excel_environment?.build) {
  problems.push("MISSING_EXCEL_VERSION_BUILD");
}
if (manifest.excel_environment?.fixed_clock_serial_1900 !== 46371 || manifest.excel_environment?.fixed_clock_serial_1904 !== 44909) {
  problems.push("INVALID_FIXED_CLOCK_SERIALS");
}
if (manifest.compatibility_boundary?.clause !== "R08/8.3#11a" || (manifest.compatibility_boundary?.unsupported_not_promised?.length ?? 0) < 4) {
  problems.push("MISSING_COMPATIBILITY_BOUNDARY");
}

// 2. Verify all 6 workbooks SHA-256, date systems, mutations, pre/post expectations
const coveredFns = new Set();
const dateSystems = new Set();
let totalCellChecks = 0;

for (const wb of manifest.workbooks ?? []) {
  const filePath = path.join(REF_DIR, wb.file);
  if (!fs.existsSync(filePath)) {
    problems.push(`MISSING_WORKBOOK_FILE:${wb.file}`);
    continue;
  }
  const actualHash = sha256File(filePath);
  if (actualHash !== wb.sha256) {
    problems.push(`SHA256_MISMATCH:${wb.file}`);
  }
  dateSystems.add(wb.date_system);
  for (const fn of wb.functions ?? []) coveredFns.add(fn.toUpperCase());

  const exp = expected[wb.id];
  if (!exp || !exp.pre || !exp.post) {
    problems.push(`MISSING_PRE_POST_EXPECTED:${wb.id}`);
    continue;
  }
  if (Array.isArray(exp.pre)) {
    totalCellChecks += exp.pre.length + exp.post.length;
    if (exp.pre.length !== exp.post.length) {
      problems.push(`PRE_POST_COUNT_MISMATCH:${wb.id}`);
    }
    // Verify mutation actually changed at least one formula output
    const diffs = exp.pre.filter((c, idx) => JSON.stringify(c.value) !== JSON.stringify(exp.post[idx].value) || JSON.stringify(c.spill_shape) !== JSON.stringify(exp.post[idx].spill_shape));
    if (diffs.length === 0) {
      problems.push(`MUTATION_NO_OBSERVABLE_CHANGE:${wb.id}`);
    }
  } else {
    // ref_06_charts_pivot
    if (JSON.stringify(exp.pre.chart_series) === JSON.stringify(exp.post.chart_series)) {
      problems.push(`CHART_MUTATION_NO_CHANGE:${wb.id}`);
    }
    if (JSON.stringify(exp.pre.pivot_rows) === JSON.stringify(exp.post.pivot_rows)) {
      problems.push(`PIVOT_MUTATION_NO_CHANGE:${wb.id}`);
    }
  }
}

if (!dateSystems.has("1900") || !dateSystems.has("1904")) {
  problems.push("MISSING_1900_OR_1904_DATE_SYSTEM");
}
for (const fn of REQUIRED_FUNCTIONS) {
  if (!coveredFns.has(fn)) {
    problems.push(`MISSING_REQUIRED_FUNCTION:${fn}`);
  }
}

// 3. Verify 7 negative counter-examples against compareCell
const negatives = [
  {
    name: "currency_off_by_0_01",
    expected: { value_type: "number", value: 180.50, display_text: "$180.50", compare_mode: "currency_display_exact", spill_shape: [1, 1] },
    actual:   { value_type: "number", value: 180.51, display_text: "$180.51", compare_mode: "currency_display_exact", spill_shape: [1, 1] },
  },
  {
    name: "float_exceeds_1e9",
    expected: { value_type: "number", value: 1.0, compare_mode: "float_1e9", spill_shape: [1, 1] },
    actual:   { value_type: "number", value: 1.000000002, compare_mode: "float_1e9", spill_shape: [1, 1] },
  },
  {
    name: "error_code_mismatch",
    expected: { value_type: "error", error_code: "#DIV/0!", compare_mode: "error_exact", spill_shape: [1, 1] },
    actual:   { value_type: "error", error_code: "#VALUE!", compare_mode: "error_exact", spill_shape: [1, 1] },
  },
  {
    name: "array_shape_mismatch",
    expected: { value_type: "number", value: 10, compare_mode: "float_1e9", spill_shape: [3, 2] },
    actual:   { value_type: "number", value: 10, compare_mode: "float_1e9", spill_shape: [2, 3] },
  },
  {
    name: "date_serial_off_by_1",
    expected: { value_type: "number", value: 46371, compare_mode: "date_serial_exact", spill_shape: [1, 1] },
    actual:   { value_type: "number", value: 46372, compare_mode: "date_serial_exact", spill_shape: [1, 1] },
  },
  {
    name: "string_mismatch",
    expected: { value_type: "string", value: "北京 / Shanghai", compare_mode: "string_exact", spill_shape: [1, 1] },
    actual:   { value_type: "string", value: "北京/Shanghai", compare_mode: "string_exact", spill_shape: [1, 1] },
  },
  {
    name: "bool_vs_number_type_mismatch",
    expected: { value_type: "bool", value: true, compare_mode: "bool_exact", spill_shape: [1, 1] },
    actual:   { value_type: "number", value: 1, compare_mode: "bool_exact", spill_shape: [1, 1] },
  },
];

const negativeResults = [];
for (const neg of negatives) {
  const res = compareCell(neg.expected, neg.actual);
  const intercepted = !res.ok;
  negativeResults.push({ name: neg.name, intercepted, reason: res.reason ?? null });
  if (!intercepted) problems.push(`NEGATIVE_NOT_INTERCEPTED:${neg.name}`);
}

const report = {
  ok: problems.length === 0,
  excel_version: manifest.excel_environment?.version_report,
  workbooks_count: manifest.workbooks?.length ?? 0,
  date_systems: [...dateSystems],
  required_functions_covered: REQUIRED_FUNCTIONS.length,
  total_pre_post_cell_checks: totalCellChecks,
  negatives_tested: negativeResults.length,
  negatives_intercepted: negativeResults.filter((n) => n.intercepted).length,
  negative_results: negativeResults,
  problems,
};

if (outPath) {
  fs.mkdirSync(path.dirname(outPath), { recursive: true });
  fs.writeFileSync(outPath, JSON.stringify(report, null, 2) + "\n");
}
console.log(JSON.stringify(report, null, 2));
process.exit(report.ok ? 0 : 1);

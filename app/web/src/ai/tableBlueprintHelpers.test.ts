import { describe, expect, it } from "vitest";
import { formatMessage } from "../i18n/index";
import en from "../i18n/locales/en.json";
import zhCn from "../i18n/locales/zh-CN.json";
import {
  extractCyclePath,
  formatBlueprintError,
  formatSampleValues,
  makeBlueprintIdempotencyKey,
  summarizeBlueprint,
  type TableBlueprintDetail,
} from "./tableBlueprintHelpers";

const tZh = (id: string, params?: Record<string, string | number | Date>) =>
  formatMessage("zh-CN", zhCn, id, params);
const tEn = (id: string, params?: Record<string, string | number | Date>) =>
  formatMessage("en", en, id, params);

describe("tableBlueprintHelpers (T124)", () => {
  it("summarizes tables, fields, relations, formulas, views, and isolated sample counts", () => {
    expect(summarizeBlueprint(null)).toEqual({
      tables: 0,
      fields: 0,
      views: 0,
      samples: 0,
      relations: 0,
      formulas: 0,
    });

    const bp: TableBlueprintDetail = {
      blueprint_uid: "tbp-1",
      project_uid: "prj-1",
      idempotency_key: "idem-1",
      status: "preview",
      conflicts: [],
      created_table_uids: [],
      draft_schema: {
        tables: [
          {
            table_key: "vendors",
            name: "Vendors",
            fields: [{ name: "Name", field_type: "text" }],
            views: [{ name: "All", view_type: "grid" }],
            sample_records: [{ Name: "CloudCo" }],
          },
          {
            table_key: "assets",
            name: "Assets",
            fields: [
              { name: "Name", field_type: "text" },
              { name: "Vendor", field_type: "relation", relation_target_table_key: "vendors" },
              { name: "Annual Fee", field_type: "formula", formula_expr: "{monthly_fee} * 12" },
            ],
            views: [
              { name: "Grid", view_type: "grid" },
              { name: "Monthly", view_type: "grid", group_by_field_key: "billing_month" },
            ],
            sample_records: [{ Name: "Server A" }, { Name: "Server B" }],
          },
        ],
      },
    };
    expect(summarizeBlueprint(bp)).toEqual({
      tables: 2,
      fields: 4,
      views: 3,
      samples: 3,
      relations: 1,
      formulas: 1,
    });
  });

  it("extracts circular formula cycle_path and formats errors bilingually", () => {
    const err = {
      status: 400,
      code: "CIRCULAR_FORMULA_DETECTED",
      message: "cycle",
      details: { cycle_path: ["a", "b", "a"] },
    };
    expect(extractCyclePath(err)).toEqual(["a", "b", "a"]);
    const zh = formatBlueprintError(tZh, err);
    const enText = formatBlueprintError(tEn, err);
    expect(zh).toContain("a → b → a");
    expect(enText).toContain("a → b → a");
    expect(zh).not.toEqual(enText);
  });

  it("formats sample record values and generates unique idempotency keys", () => {
    expect(formatSampleValues({})).toBe("-");
    expect(formatSampleValues({ 设备名称: "节点A", 月费: 20 })).toContain("设备名称: 节点A");
    expect(makeBlueprintIdempotencyKey()).not.toBe(makeBlueprintIdempotencyKey());
  });
});

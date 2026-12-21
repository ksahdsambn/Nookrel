import { describe, expect, it } from "vitest";
import {
  aggregatableTableFields,
  batchErrorsCsvUrl,
  batchStatusI18nKey,
  buildAiQueryPayload,
  buildBatchPreviewPayload,
  buildRetryPayload,
  editableTableFields,
  formatCurrencyBreakdown,
  formatRecordCellPreview,
  parsePatchValueForField,
  rowStatusI18nKey,
} from "./tableOpsHelpers";
import type { FieldDef } from "../tables/types";

const sampleFields: FieldDef[] = [
  {
    field_uid: "fld_name",
    name: "名称",
    field_type: "text",
    description: "",
    position: 0,
    is_primary: true,
    is_required: true,
    is_unique: false,
    is_indexed: false,
  },
  {
    field_uid: "fld_fee",
    name: "月费",
    field_type: "currency",
    description: "",
    position: 1,
    is_primary: false,
    is_required: false,
    is_unique: false,
    is_indexed: false,
  },
  {
    field_uid: "fld_qty",
    name: "数量",
    field_type: "integer",
    description: "",
    position: 2,
    is_primary: false,
    is_required: false,
    is_unique: false,
    is_indexed: false,
  },
  {
    field_uid: "fld_annual",
    name: "年费",
    field_type: "formula",
    description: "",
    position: 3,
    is_primary: false,
    is_required: false,
    is_unique: false,
    is_indexed: false,
  },
];

describe("tableOpsHelpers (T125)", () => {
  it("separates editable fields from computed fields and identifies aggregatable fields", () => {
    expect(editableTableFields(sampleFields).map((f) => f.field_uid)).toEqual([
      "fld_name",
      "fld_fee",
      "fld_qty",
    ]);
    expect(aggregatableTableFields(sampleFields).map((f) => f.field_uid)).toEqual([
      "fld_fee",
      "fld_qty",
    ]);
  });

  it("formats per-currency totals sorted deterministically without mixing currencies", () => {
    const entries = formatCurrencyBreakdown({ USD: "160.00", CNY: "250.00", EUR: "15.50" });
    expect(entries).toEqual([
      { currency: "CNY", amount: "250.00" },
      { currency: "EUR", amount: "15.50" },
      { currency: "USD", amount: "160.00" },
    ]);
    expect(formatCurrencyBreakdown(undefined)).toEqual([]);
  });

  it("coerces patch values by field type and preserves invalid numeric text for server validation", () => {
    expect(parsePatchValueForField({ field_type: "text" }, " published ")).toBe("published");
    expect(parsePatchValueForField({ field_type: "integer" }, "42")).toBe(42);
    expect(parsePatchValueForField({ field_type: "integer" }, 99)).toBe(99);
    expect(parsePatchValueForField({ field_type: "integer" }, "not-a-number")).toBe("not-a-number");
    expect(parsePatchValueForField({ field_type: "currency" }, "120.50", "cny")).toEqual({
      amount: "120.50",
      currency: "CNY",
    });
    expect(parsePatchValueForField({ field_type: "boolean" }, "true")).toBe(true);
  });

  it("builds query and batch preview payloads preserving frozen scope targets and manual protection", () => {
    const q = buildAiQueryPayload({
      viewUid: "viw_1",
      search: " Server ",
      aggFieldUids: ["fld_fee"],
      filter: { logic: "and", nodes: [] },
    });
    expect(q).toEqual({
      limit: 100,
      view_uid: "viw_1",
      search: "Server",
      agg_field_uids: ["fld_fee"],
    });

    const preview = buildBatchPreviewPayload({
      scope: "current_page",
      currentPageRecordUids: ["rec_1", "rec_2"],
      selectedRecordUids: ["rec_1"],
      fieldPatches: { fld_name: "Updated" },
      protectManualValues: true,
    });
    expect(preview).toEqual({
      scope: "current_page",
      target_record_uids: ["rec_1", "rec_2"],
      field_patches: { fld_name: "Updated" },
      protect_manual_values: true,
    });

    const filtered = buildBatchPreviewPayload({
      scope: "all_filtered",
      currentPageRecordUids: ["rec_1"],
      selectedRecordUids: [],
      fieldPatches: { fld_qty: 5 },
      protectManualValues: true,
      search: "draft",
    });
    expect(filtered).toEqual({
      scope: "all_filtered",
      field_patches: { fld_qty: 5 },
      protect_manual_values: true,
      search: "draft",
    });
  });

  it("builds retry payloads and encodes errors.csv URLs safely", () => {
    expect(buildRetryPayload(true, { rec_2: { fld_qty: 10 }, rec_empty: {} })).toEqual({
      refresh_expected_versions: true,
      patch_overrides: { rec_2: { fld_qty: 10 } },
    });
    expect(buildRetryPayload(false, {})).toEqual({
      refresh_expected_versions: false,
    });
    expect(batchErrorsCsvUrl("prj/1", "tbl 2", "bat_3")).toBe(
      "/api/v1/projects/prj%2F1/ai/tables/tbl%202/batch-update/bat_3/errors.csv",
    );
    expect(batchStatusI18nKey("partial_failed")).toBe("ai.table_ops.status.partial_failed");
    expect(rowStatusI18nKey("manual_protected")).toBe("ai.table_ops.row_status.manual_protected");
    expect(formatRecordCellPreview({ amount: "100.00", currency: "USD" })).toBe("100.00 USD");
  });
});

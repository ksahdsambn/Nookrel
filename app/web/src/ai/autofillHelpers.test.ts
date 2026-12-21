import { describe, expect, it } from "vitest";
import {
  autofillCandidateFields,
  availableInputFields,
  buildConfigureAutofillPayload,
  buildRunAutofillPayload,
  cellStatusI18nKey,
  formatRunTimestamp,
  formatSourceSummary,
  isQuotaExceededError,
  parseNonNegativeInt,
} from "./autofillHelpers";
import type { FieldDef } from "../tables/types";

const fields: FieldDef[] = [
  {
    field_uid: "fld_title",
    name: "标题",
    field_type: "text",
    description: "",
    position: 0,
    is_primary: true,
    is_required: true,
    is_unique: false,
    is_indexed: false,
  },
  {
    field_uid: "fld_summary",
    name: "AI摘要",
    field_type: "ai_fill",
    description: "",
    position: 1,
    is_primary: false,
    is_required: false,
    is_unique: false,
    is_indexed: false,
  },
  {
    field_uid: "fld_formula",
    name: "公式",
    field_type: "formula",
    description: "",
    position: 2,
    is_primary: false,
    is_required: false,
    is_unique: false,
    is_indexed: false,
  },
];

describe("autofillHelpers (T126)", () => {
  it("prioritizes ai_fill fields and excludes self from input fields", () => {
    expect(autofillCandidateFields(fields).map((f) => f.field_uid)).toEqual([
      "fld_summary",
      "fld_title",
    ]);
    expect(availableInputFields(fields, "fld_summary").map((f) => f.field_uid)).toEqual([
      "fld_title",
      "fld_formula",
    ]);
  });

  it("parses Svelte 5 numeric inputs safely including 0 and null", () => {
    expect(parseNonNegativeInt("0", 100)).toBe(0);
    expect(parseNonNegativeInt(25, 100)).toBe(25);
    expect(parseNonNegativeInt(null, 100)).toBe(100);
    expect(parseNonNegativeInt("-5", 100)).toBe(100);
    expect(parseNonNegativeInt("", 3000)).toBe(3000);
  });

  it("builds configure and run payloads matching T126 DTOs", () => {
    const cfg = buildConfigureAutofillPayload({
      inputFieldUids: ["fld_title"],
      modelId: "builtin-summary-v1",
      promptTemplate: "  总结标题  ",
      outputType: "text",
      triggerMode: "manual",
      overwriteScope: "empty_only",
      protectManualValues: true,
      dailyCallLimit: 50,
      monthlyCallLimit: "1000",
      enabled: true,
    });
    expect(cfg).toEqual({
      input_field_uids: ["fld_title"],
      model_id: "builtin-summary-v1",
      prompt_template: "总结标题",
      output_type: "text",
      trigger_mode: "manual",
      overwrite_scope: "empty_only",
      protect_manual_values: true,
      daily_call_limit: 50,
      monthly_call_limit: 1000,
      enabled: true,
    });

    expect(
      buildRunAutofillPayload({
        recordUids: ["rec_1"],
        mode: "regenerate",
        confirmed: true,
      }),
    ).toEqual({
      record_uids: ["rec_1"],
      mode: "regenerate",
      confirmed: true,
    });
  });

  it("formats cell statuses, source summaries, timestamps, and quota errors", () => {
    expect(cellStatusI18nKey("skipped_manual")).toBe("ai.autofill.cell_status.skipped_manual");
    expect(cellStatusI18nKey("skipped_dedup")).toBe("ai.autofill.cell_status.skipped_dedup");
    expect(cellStatusI18nKey("blocked_quota")).toBe("ai.autofill.cell_status.blocked_quota");
    expect(
      formatSourceSummary({ fld_title: "服务器续费" }, { fld_title: "标题" }),
    ).toBe("标题: 服务器续费");
    expect(formatRunTimestamp(1760000000000)).toContain("2025-");
    expect(isQuotaExceededError({ status: 429, code: "AUTOFILL_QUOTA_EXCEEDED" })).toBe(true);
    expect(isQuotaExceededError({ status: 400, code: "SELF_LOOP_FORBIDDEN" })).toBe(false);
  });
});

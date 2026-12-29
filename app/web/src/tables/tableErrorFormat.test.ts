import { describe, expect, it } from "vitest";
import enTables from "../i18n/modules/tables-en.json";
import zhTables from "../i18n/modules/tables-zh-CN.json";
import type { ApiError } from "../api/client";
import type { MessageParams } from "../i18n/index";
import { formatTableApiError } from "./tableErrorFormat";

function makeTranslator(dict: Record<string, string>) {
  return (id: string, params?: MessageParams): string => {
    let text = dict[id] ?? id;
    if (params) {
      for (const [k, v] of Object.entries(params)) {
        text = text.replaceAll(`{${k}}`, String(v));
      }
    }
    return text;
  };
}

const zhFt = makeTranslator(zhTables);
const enFt = makeTranslator(enTables);

const FIELDS = [
  { field_uid: "fld_faf05dcf633b746d", name: "名称" },
  { field_uid: "fld_status_001", name: "状态" },
  { field_uid: "fld_secret_002", name: "薪资" },
];

describe("formatTableApiError", () => {
  it("resolves table.field.required:<field_uid> into a friendly named column error (zh-CN & en)", () => {
    const err: ApiError = {
      status: 400,
      code: "VALIDATION_ERROR",
      message_id: "table.field.required",
      message: "table.field.required:fld_faf05dcf633b746d",
    };

    const zhMsg = formatTableApiError(err, zhFt, FIELDS);
    expect(zhMsg).toContain("名称");
    expect(zhMsg).not.toContain("fld_faf05dcf633b746d");
    expect(zhMsg).not.toContain("table.field.required");

    const enMsg = formatTableApiError(err, enFt, FIELDS);
    expect(enMsg).toContain("名称");
    expect(enMsg).toContain("required");
    expect(enMsg).not.toContain("fld_faf05dcf633b746d");
  });

  it("resolves unique violation, invalid option, and edit forbidden field errors via details.detail or message", () => {
    const uniqueErr: ApiError = {
      status: 409,
      code: "CONFLICT",
      message_id: "table.field.unique_violation",
      message: "conflict",
      details: { detail: "table.field.unique_violation:fld_faf05dcf633b746d" },
    };
    expect(formatTableApiError(uniqueErr, zhFt, FIELDS)).toContain("名称");

    const optErr: ApiError = {
      status: 400,
      code: "VALIDATION_ERROR",
      message_id: "table.field.option_not_found",
      message: "table.field.option_not_found:fld_status_001:unknown_opt",
    };
    expect(formatTableApiError(optErr, zhFt, FIELDS)).toContain("状态");

    const forbiddenErr: ApiError = {
      status: 403,
      code: "FORBIDDEN",
      message_id: "tables.sensitive.forbidden",
      message: "table.field.edit_forbidden:fld_secret_002",
    };
    expect(formatTableApiError(forbiddenErr, zhFt, FIELDS)).toContain("薪资");
  });

  it("falls back cleanly to message_id when no field suffix is present", () => {
    const err: ApiError = {
      status: 400,
      code: "VALIDATION_ERROR",
      message_id: "table.name.invalid",
      message: "table.name.invalid",
    };
    expect(formatTableApiError(err, zhFt, FIELDS)).toBe(zhTables["table.name.invalid"]);
    expect(formatTableApiError(err, enFt, FIELDS)).toBe(enTables["table.name.invalid"]);
  });
});

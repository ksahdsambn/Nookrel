import { describe, expect, it } from "vitest";
import {
  formatComputedTimestamp,
  formatDerivedCellValue,
  formatDerivedErrorLabel,
  formatDerivedValue,
  getComputedError,
  getComputedStatus,
  getDerivedError,
  hasLastValidValue,
  isRedactedCell,
} from "./derivedFormat";
import type { ComputedCellMeta, Translator } from "./types";

const MESSAGES: Record<string, string> = {
  "tables.sensitive.redacted": "Restricted",
  "tables.relation.stale_badge": "Stale or deleted",
  "tables.bool.yes": "Yes",
  "tables.bool.no": "No",
  "tables.derived.error.currency.mixed_without_fx": "Mixed currencies without FX rate",
  "tables.derived.error.formula.div_by_zero": "Division by zero",
  "tables.derived.error.formula.type_error": "Formula type mismatch",
  "tables.derived.error.generic": "Calculation error ({code})",
};

const ft: Translator = (id, params) => {
  const tpl = MESSAGES[id] ?? id;
  if (!params) return tpl;
  return tpl.replace(/\{(\w+)\}/g, (_m, k: string) =>
    params[k] !== undefined ? String(params[k]) : `{${k}}`,
  );
};

describe("derivedFormat (T076/T078 Lookup, Rollup & Formula)", () => {
  it("detects and formats redacted sentinel without raw JSON", () => {
    const val = { __redacted: true, reason: "sensitive_source" };
    expect(isRedactedCell(val)).toBe(true);
    expect(formatDerivedValue(val, ft)).toBe("Restricted");
    expect(isRedactedCell({ __redacted: true })).toBe(true);
    expect(formatDerivedValue({ __redacted: true }, ft)).toBe("Restricted");
    expect(isRedactedCell(0)).toBe(false);
    expect(isRedactedCell(null)).toBe(false);
  });

  it("detects and formats derived and formula error sentinels with localized codes", () => {
    const mixed = {
      __error: true,
      code: "currency.mixed_without_fx",
      message: "USD and CNY cannot be summed",
    };
    const parsed = getDerivedError(mixed);
    expect(parsed).toEqual({
      __error: true,
      code: "currency.mixed_without_fx",
      message: "USD and CNY cannot be summed",
    });
    expect(formatDerivedErrorLabel(ft, parsed!)).toBe("Mixed currencies without FX rate");
    expect(formatDerivedValue(mixed, ft)).toBe("Mixed currencies without FX rate");

    const divByZero = { __error: true, code: "formula.div_by_zero" };
    expect(getDerivedError(divByZero)).toEqual({
      __error: true,
      code: "formula.div_by_zero",
    });
    expect(formatDerivedValue(divByZero, ft)).toBe("Division by zero");

    const typeErr = { __error: true, code: "formula.type_error", message: "Expected number" };
    expect(formatDerivedValue(typeErr, ft)).toBe("Formula type mismatch");

    const unknownErr = getDerivedError({ __error: true, code: "custom.failure" });
    expect(unknownErr?.code).toBe("custom.failure");
    expect(formatDerivedErrorLabel(ft, unknownErr!)).toBe("Calculation error (custom.failure)");
  });

  it("distinguishes 0, '0', '', null, undefined, false, and true without conflation", () => {
    expect(formatDerivedValue(0, ft)).toBe("0");
    expect(formatDerivedValue(-0, ft)).toBe("0");
    expect(formatDerivedValue("0", ft)).toBe("0");
    expect(formatDerivedValue("", ft)).toBe("");
    expect(formatDerivedValue(null, ft)).toBe("");
    expect(formatDerivedValue(undefined, ft)).toBe("");
    expect(formatDerivedValue(false, ft)).toBe("No");
    expect(formatDerivedValue(true, ft)).toBe("Yes");
  });

  it("preserves exact string currency precision without JS Number rounding", () => {
    expect(formatDerivedValue({ amount: "0.30", currency: "USD" }, ft)).toBe("USD 0.30");
    expect(formatDerivedValue({ amount: "130.00", currency: "USD" }, ft)).toBe("USD 130.00");
    expect(
      formatDerivedValue({ amount: "99999999999999999999.01", currency: "USD" }, ft),
    ).toBe("USD 99999999999999999999.01");
  });

  it("formats arrays and scalars cleanly while preserving 0 and false items", () => {
    expect(formatDerivedValue(["Supplier Alpha"], ft)).toBe("Supplier Alpha");
    expect(
      formatDerivedValue(
        [
          { amount: "100.00", currency: "USD" },
          { amount: "30.00", currency: "USD" },
        ],
        ft,
      ),
    ).toBe("USD 100.00, USD 30.00");
    expect(formatDerivedValue([0, "", null, false, true, "OK-4"], ft)).toBe("0, No, Yes, OK-4");
    expect(formatDerivedValue(2, ft)).toBe("2");
  });

  it("handles T079 computed_meta statuses, last_valid_value protection, and timestamps", () => {
    const staleMeta: ComputedCellMeta = {
      status: "stale",
      recalc_seq: 3,
      last_valid_value: "50",
      last_valid_at_ms: 1700000000000,
    };
    expect(getComputedStatus("50", staleMeta)).toBe("stale");
    expect(hasLastValidValue(staleMeta)).toBe(true);
    expect(formatDerivedCellValue(staleMeta.last_valid_value, ft)).toBe("50");

    const errMeta: ComputedCellMeta = {
      status: "error",
      recalc_seq: 4,
      error_code: "formula.div_by_zero",
      last_valid_value: 50,
      last_valid_at_ms: 1700000000000,
    };
    expect(getComputedStatus({ __error: true, code: "formula.div_by_zero" }, errMeta)).toBe(
      "error",
    );
    expect(getComputedError(null, errMeta)).toEqual({
      __error: true,
      code: "formula.div_by_zero",
    });
    expect(hasLastValidValue(errMeta)).toBe(true);
    expect(formatComputedTimestamp(1700000000000, "en")).toMatch(/2023/);
    expect(formatComputedTimestamp(null, "en")).toBe("");

    // Redacted cells MUST never expose last_valid_value or error details
    const redactedMeta: ComputedCellMeta = {
      status: "redacted",
      recalc_seq: 5,
      error_code: "formula.div_by_zero",
      last_valid_value: "999",
      last_valid_at_ms: 1700000000000,
    };
    expect(getComputedStatus({ __redacted: true }, redactedMeta)).toBe("redacted");
    expect(getComputedError({ __redacted: true }, redactedMeta)).toBeNull();
    expect(hasLastValidValue(redactedMeta)).toBe(false);
  });
});

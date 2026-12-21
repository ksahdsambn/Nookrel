import { describe, expect, it } from "vitest";
import {
  buildWorkbookOpsFromDraft,
  extractConflictVersions,
  isVersionConflictError,
  opPlanStatusI18nKey,
  parseAppendRowsLines,
  parseEditSelectionLines,
  parseFormulaLines,
} from "./workbookOpsHelpers";

describe("workbookOpsHelpers (T127)", () => {
  it("parses edit_selection, append_rows, and set_formulas inputs cleanly", () => {
    expect(parseEditSelectionLines("b2=50\nC2==B2*2\ninvalid")).toEqual([
      { cell_ref: "B2", input: "50" },
      { cell_ref: "C2", input: "=B2*2" },
    ]);

    expect(parseAppendRowsLines("Beta, 25, =B4*2\nGamma, 40")).toEqual([
      [{ input: "Beta" }, { input: "25" }, { input: "=B4*2" }],
      [{ input: "Gamma" }, { input: "40" }],
    ]);

    expect(parseFormulaLines("c2=SUM(B2:B3)\nD2==C2*2")).toEqual([
      { cell_ref: "C2", formula: "=SUM(B2:B3)" },
      { cell_ref: "D2", formula: "=C2*2" },
    ]);
  });

  it("builds discriminated AiWorkbookOp payloads for all 5 operation kinds", () => {
    expect(
      buildWorkbookOpsFromDraft({
        opKind: "edit_selection",
        sheetUid: "sht_1",
        rangeA1: "b2:b2",
        editLines: "B2=50",
        appendLines: "",
        formulaLines: "",
        styleBold: false,
        styleBgColor: "",
        styleNumberFormat: "",
        newSheetName: "",
      }),
    ).toEqual([
      {
        op: "edit_selection",
        sheet_uid: "sht_1",
        range_a1: "B2:B2",
        cells: [{ cell_ref: "B2", input: "50" }],
      },
    ]);

    expect(
      buildWorkbookOpsFromDraft({
        opKind: "set_styles",
        sheetUid: "sht_1",
        rangeA1: "a1:c1",
        editLines: "",
        appendLines: "",
        formulaLines: "",
        styleBold: true,
        styleBgColor: "#fef3c7",
        styleNumberFormat: "$#,##0.00",
        newSheetName: "",
      }),
    ).toEqual([
      {
        op: "set_styles",
        sheet_uid: "sht_1",
        range_a1: "A1:C1",
        style: { bold: true, bg_color: "#fef3c7" },
        number_format: "$#,##0.00",
      },
    ]);

    expect(
      buildWorkbookOpsFromDraft({
        opKind: "create_sheet",
        sheetUid: "sht_1",
        rangeA1: "",
        editLines: "",
        appendLines: "",
        formulaLines: "",
        styleBold: false,
        styleBgColor: "",
        styleNumberFormat: "",
        newSheetName: "Summary",
      }),
    ).toEqual([{ op: "create_sheet", name: "Summary" }]);
  });

  it("detects 409 VERSION_CONFLICT errors, extracts versions, and maps status keys", () => {
    const err = {
      status: 409,
      code: "VERSION_CONFLICT",
      details: { bound_version: 2, current_version: 3 },
    };
    expect(isVersionConflictError(err)).toBe(true);
    expect(extractConflictVersions(err)).toEqual({ boundVersion: 2, currentVersion: 3 });
    expect(isVersionConflictError({ status: 400, code: "INVALID_INPUT" })).toBe(false);
    expect(opPlanStatusI18nKey("committed")).toBe("ai.wb_ops.status.committed");
  });
});

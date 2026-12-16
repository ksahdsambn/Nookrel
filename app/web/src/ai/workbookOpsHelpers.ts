import type { ApiError } from "../api/client";

export type AiWorkbookOpKind =
  | "edit_selection"
  | "append_rows"
  | "set_formulas"
  | "set_styles"
  | "create_sheet";

export interface WorkbookCellPatchInput {
  cell_ref: string;
  input?: string | null;
  number_format?: string | null;
  style?: Record<string, unknown> | null;
}

export interface WorkbookAppendCellInput {
  col?: number;
  input?: string | null;
  number_format?: string | null;
  style?: Record<string, unknown> | null;
}

export interface WorkbookFormulaCellInput {
  cell_ref: string;
  formula: string;
  number_format?: string | null;
}

export type AiWorkbookOp =
  | {
      op: "edit_selection";
      sheet_uid: string;
      range_a1: string;
      cells: WorkbookCellPatchInput[];
    }
  | {
      op: "append_rows";
      sheet_uid: string;
      rows: WorkbookAppendCellInput[][];
    }
  | {
      op: "set_formulas";
      sheet_uid: string;
      cells: WorkbookFormulaCellInput[];
    }
  | {
      op: "set_styles";
      sheet_uid: string;
      range_a1: string;
      style: Record<string, unknown>;
      number_format?: string | null;
    }
  | {
      op: "create_sheet";
      name: string;
      tab_color?: string | null;
    };

export interface WorkbookCellDiffItem {
  sheet_uid: string;
  cell_ref: string;
  row: number;
  col: number;
  before_input?: string | null;
  before_display: string;
  before_style?: Record<string, unknown> | null;
  after_input?: string | null;
  after_style?: Record<string, unknown> | null;
  after_number_format?: string | null;
  op_kind: string;
}

export interface WorkbookReadbackCell {
  sheet_uid: string;
  cell_ref: string;
  display_text?: string;
  raw?: string | null;
  formula?: string | null;
  verified?: boolean;
}

export interface WorkbookJobStatusDto {
  job_id: string;
  status: string;
  job_kind?: string;
  artifact_ready?: boolean;
  last_error?: string | null;
}

export interface AiWorkbookOpPlanDetail {
  op_plan_uid: string;
  plan_uid?: string | null;
  project_uid: string;
  workbook_uid: string;
  title: string;
  bound_version: number;
  current_version: number;
  is_stale: boolean;
  status: "preview" | "committed" | "canceled" | string;
  ops: AiWorkbookOp[];
  target_ranges: string[];
  diffs: WorkbookCellDiffItem[];
  applied_version?: number | null;
  recalc_job_id?: string | null;
  readback_verified: boolean;
  readback_cells: WorkbookReadbackCell[];
  created_at_ms: number;
  updated_at_ms: number;
}

export interface PreviewWorkbookOpsResponse {
  op_plan: AiWorkbookOpPlanDetail;
  plan?: { plan_uid: string; status: string } | null;
  items?: Array<{ item_uid: string; status: string }>;
}

export interface CommitWorkbookOpsResponse {
  op_plan: AiWorkbookOpPlanDetail;
  applied_version: number;
  untouched_verified: boolean;
  readback_verified: boolean;
  readback_cells: WorkbookReadbackCell[];
  recalc_job?: WorkbookJobStatusDto | null;
}

export interface ExportWorkbookAiResponse {
  workbook_uid: string;
  version: number;
  format: string;
  filename: string;
  content_type: string;
  byte_len: number;
  sha256_hex: string;
  base64_data: string;
  readback_verified: boolean;
  inspected_sheet_count: number;
  inspected_formula_count: number;
  inspected_sheets: string[];
}

/**
 * Parses lines of the form `B2=50` or `C2==B2*2` into cell edit items.
 */
export function parseEditSelectionLines(raw: string): WorkbookCellPatchInput[] {
  const out: WorkbookCellPatchInput[] = [];
  for (const line of raw.split(/\r?\n/)) {
    const trimmed = line.trim();
    if (!trimmed) continue;
    const eqIdx = trimmed.indexOf("=");
    if (eqIdx <= 0) continue;
    const cellRef = trimmed.slice(0, eqIdx).trim().toUpperCase();
    const val = trimmed.slice(eqIdx + 1).trim();
    if (!/^[A-Z]+[1-9][0-9]*$/.test(cellRef)) continue;
    out.push({ cell_ref: cellRef, input: val });
  }
  return out;
}

/**
 * Parses lines of comma-separated cell values into `append_rows` rows.
 */
export function parseAppendRowsLines(raw: string): WorkbookAppendCellInput[][] {
  const rows: WorkbookAppendCellInput[][] = [];
  for (const line of raw.split(/\r?\n/)) {
    const trimmed = line.trim();
    if (!trimmed) continue;
    const cells = trimmed.split(",").map((part) => ({
      input: part.trim(),
    }));
    if (cells.length > 0) rows.push(cells);
  }
  return rows;
}

/**
 * Parses lines of `C2==B2*2` or `C2=B2*2` into `set_formulas` items (ensuring leading `=`).
 */
export function parseFormulaLines(raw: string): WorkbookFormulaCellInput[] {
  const out: WorkbookFormulaCellInput[] = [];
  for (const line of raw.split(/\r?\n/)) {
    const trimmed = line.trim();
    if (!trimmed) continue;
    const eqIdx = trimmed.indexOf("=");
    if (eqIdx <= 0) continue;
    const cellRef = trimmed.slice(0, eqIdx).trim().toUpperCase();
    const rhs = trimmed.slice(eqIdx + 1).trim();
    if (!/^[A-Z]+[1-9][0-9]*$/.test(cellRef) || !rhs) continue;
    const formula = rhs.startsWith("=") ? rhs : `=${rhs}`;
    out.push({ cell_ref: cellRef, formula });
  }
  return out;
}

export interface WorkbookOpDraft {
  opKind: AiWorkbookOpKind;
  sheetUid: string;
  rangeA1: string;
  editLines: string;
  appendLines: string;
  formulaLines: string;
  styleBold: boolean;
  styleBgColor: string;
  styleNumberFormat: string;
  newSheetName: string;
}

export function buildWorkbookOpsFromDraft(draft: WorkbookOpDraft): AiWorkbookOp[] {
  const rangeA1 = draft.rangeA1.trim().toUpperCase();
  switch (draft.opKind) {
    case "edit_selection": {
      const cells = parseEditSelectionLines(draft.editLines);
      if (!draft.sheetUid || !rangeA1 || cells.length === 0) return [];
      return [
        {
          op: "edit_selection",
          sheet_uid: draft.sheetUid,
          range_a1: rangeA1,
          cells,
        },
      ];
    }
    case "append_rows": {
      const rows = parseAppendRowsLines(draft.appendLines);
      if (!draft.sheetUid || rows.length === 0) return [];
      return [
        {
          op: "append_rows",
          sheet_uid: draft.sheetUid,
          rows,
        },
      ];
    }
    case "set_formulas": {
      const cells = parseFormulaLines(draft.formulaLines);
      if (!draft.sheetUid || cells.length === 0) return [];
      return [
        {
          op: "set_formulas",
          sheet_uid: draft.sheetUid,
          cells,
        },
      ];
    }
    case "set_styles": {
      if (!draft.sheetUid || !rangeA1) return [];
      const style: Record<string, unknown> = { bold: draft.styleBold };
      const bg = draft.styleBgColor.trim();
      if (bg) style.bg_color = bg;
      const numFmt = draft.styleNumberFormat.trim();
      return [
        {
          op: "set_styles",
          sheet_uid: draft.sheetUid,
          range_a1: rangeA1,
          style,
          ...(numFmt ? { number_format: numFmt } : {}),
        },
      ];
    }
    case "create_sheet": {
      const name = draft.newSheetName.trim();
      if (!name) return [];
      return [{ op: "create_sheet", name }];
    }
  }
}

export function isVersionConflictError(err: Partial<ApiError> | null | undefined): boolean {
  if (!err) return false;
  if (err.status === 409) return true;
  if (err.code === "VERSION_CONFLICT") return true;
  const nested = err.details?.error as { code?: string } | undefined;
  return nested?.code === "VERSION_CONFLICT";
}

export function extractConflictVersions(
  err: Partial<ApiError> | null | undefined,
): { boundVersion: number | null; currentVersion: number | null } {
  const details = err?.details ?? {};
  const nested =
    details.error && typeof details.error === "object"
      ? (details.error as Record<string, unknown>)
      : details;
  const boundRaw = nested.bound_version ?? details.bound_version;
  const currentRaw = nested.current_version ?? details.current_version;
  return {
    boundVersion: typeof boundRaw === "number" ? boundRaw : null,
    currentVersion: typeof currentRaw === "number" ? currentRaw : null,
  };
}

export function opPlanStatusI18nKey(status: string): string {
  switch (status) {
    case "preview":
      return "ai.wb_ops.status.preview";
    case "committed":
      return "ai.wb_ops.status.committed";
    case "canceled":
      return "ai.wb_ops.status.canceled";
    default:
      return "ai.wb_ops.status.preview";
  }
}

export function decodeBase64ToBytes(b64: string): Uint8Array<ArrayBuffer> {
  const binary = atob(b64);
  const bytes = new Uint8Array(new ArrayBuffer(binary.length));
  for (let i = 0; i < binary.length; i += 1) {
    bytes[i] = binary.charCodeAt(i);
  }
  return bytes;
}

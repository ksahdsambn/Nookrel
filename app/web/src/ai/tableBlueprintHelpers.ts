import type { ApiError } from "../api/client";

export type BlueprintTranslator = (
  id: string,
  params?: Record<string, string | number | Date>,
) => string;

export interface BlueprintFieldDraft {
  field_key?: string;
  name: string;
  field_type: string;
  purpose?: string;
  options?: string[];
  formula_expression?: string | null;
  formula_expr?: string | null;
  relation_target_table_key?: string | null;
  relation?: unknown;
  rollup?: unknown;
  lookup?: unknown;
}

export interface BlueprintViewDraft {
  view_key?: string;
  name: string;
  view_type: string;
  group_by_field_key?: string | null;
  sort_field_key?: string | null;
}

export interface BlueprintTableDraft {
  table_key: string;
  name: string;
  description?: string;
  fields: BlueprintFieldDraft[];
  views: BlueprintViewDraft[];
  sample_records: Array<Record<string, unknown>>;
}

export interface BlueprintConflictItem {
  kind?: string;
  target?: string;
  message?: string;
  detail?: string;
}

export interface CreatedTableSummary {
  table_uid: string;
  table_key?: string;
  name?: string;
}

export interface TableBlueprintDetail {
  blueprint_uid: string;
  plan_uid?: string | null;
  project_uid: string;
  idempotency_key?: string | null;
  status: string;
  tables?: BlueprintTableDraft[];
  draft_schema?: {
    tables: BlueprintTableDraft[];
  };
  conflicts?: BlueprintConflictItem[];
  created_tables?: CreatedTableSummary[];
  created_table_uids?: string[];
  created_sample_count?: number;
}

export interface SampleRecordItem {
  sample_uid: string;
  table_uid?: string;
  values: Record<string, unknown>;
  created_by_uid?: string;
  created_at_ms?: number;
}

export function getBlueprintTables(bp: TableBlueprintDetail | null | undefined): BlueprintTableDraft[] {
  if (!bp) return [];
  if (Array.isArray(bp.tables)) return bp.tables;
  if (Array.isArray(bp.draft_schema?.tables)) return bp.draft_schema.tables;
  return [];
}

export function summarizeBlueprint(bp: TableBlueprintDetail | null | undefined): {
  tables: number;
  fields: number;
  views: number;
  samples: number;
  relations: number;
  formulas: number;
} {
  const tableList = getBlueprintTables(bp);
  if (tableList.length === 0) {
    return { tables: 0, fields: 0, views: 0, samples: 0, relations: 0, formulas: 0 };
  }
  let fields = 0;
  let views = 0;
  let samples = 0;
  let relations = 0;
  let formulas = 0;
  for (const tbl of tableList) {
    const fList = Array.isArray(tbl.fields) ? tbl.fields : [];
    fields += fList.length;
    relations += fList.filter(
      (f) =>
        f.field_type === "relation" ||
        Boolean(f.relation_target_table_key) ||
        Boolean(f.relation),
    ).length;
    formulas += fList.filter(
      (f) =>
        f.field_type === "formula" ||
        Boolean(f.formula_expression) ||
        Boolean(f.formula_expr),
    ).length;
    views += Array.isArray(tbl.views) ? tbl.views.length : 0;
    samples += Array.isArray(tbl.sample_records) ? tbl.sample_records.length : 0;
  }
  return {
    tables: tableList.length,
    fields,
    views,
    samples,
    relations,
    formulas,
  };
}

export function extractCyclePath(err: unknown): string[] {
  if (!err || typeof err !== "object") return [];
  const apiErr = err as Partial<ApiError>;
  const top = apiErr.details?.cycle_path;
  if (Array.isArray(top)) return top.map((x) => String(x));
  const nestedErr = apiErr.details?.error;
  if (nestedErr && typeof nestedErr === "object" && "cycle_path" in nestedErr) {
    const nestedPath = (nestedErr as { cycle_path?: unknown }).cycle_path;
    if (Array.isArray(nestedPath)) return nestedPath.map((x) => String(x));
  }
  return [];
}

export function formatBlueprintError(t: BlueprintTranslator, err: unknown): string {
  if (err && typeof err === "object") {
    const apiErr = err as Partial<ApiError>;
    const nestedCode =
      apiErr.details?.error && typeof apiErr.details.error === "object"
        ? (apiErr.details.error as { code?: unknown }).code
        : undefined;
    const code = apiErr.code === "HTTP_ERROR" && typeof nestedCode === "string" ? nestedCode : apiErr.code;
    if (code === "CIRCULAR_FORMULA_DETECTED") {
      const cycle = extractCyclePath(err);
      return t("ai.table_bp.error.circular_formula", {
        path: cycle.length > 0 ? cycle.join(" → ") : t("ai.plan.none"),
      });
    }
    if (code === "INVALID_FIELD_TYPE") {
      return t("ai.table_bp.error.invalid_field_type");
    }
    if (typeof apiErr.message === "string" && apiErr.message.trim()) {
      return apiErr.message;
    }
  }
  return err instanceof Error ? err.message : String(err);
}

export function formatSampleValues(values: Record<string, unknown>): string {
  const inner =
    values && typeof values === "object" && "values" in values && typeof values.values === "object" && values.values !== null
      ? (values.values as Record<string, unknown>)
      : values;
  const entries = Object.entries(inner ?? {});
  if (entries.length === 0) return "-";
  return entries
    .map(([k, v]) => `${k}: ${typeof v === "object" && v !== null ? JSON.stringify(v) : String(v ?? "")}`)
    .join(" · ");
}

export function makeBlueprintIdempotencyKey(): string {
  return `tbp-${Date.now()}-${Math.random().toString(36).slice(2, 10)}`;
}

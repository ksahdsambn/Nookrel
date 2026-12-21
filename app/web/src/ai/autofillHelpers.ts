import type { ApiError } from "../api/client";
import type { FieldDef } from "../tables/types";

export type AutofillTriggerMode = "manual" | "on_create" | "on_input_change" | "scheduled";
export type AutofillOverwriteScope = "empty_only" | "ai_only" | "all_with_confirm";
export type AutofillOutputType =
  | "text"
  | "integer"
  | "decimal"
  | "currency"
  | "date"
  | "single_select"
  | "checkbox";
export type AutofillCellStatus =
  | "succeeded"
  | "failed"
  | "skipped_manual"
  | "skipped_non_empty"
  | "skipped_dedup"
  | "blocked_quota";

export interface AutofillConfigView {
  config_uid: string;
  table_uid: string;
  field_uid: string;
  input_field_uids: string[];
  model_uid?: string | null;
  model_id?: string | null;
  prompt_template: string;
  output_type: string;
  output_constraints: Record<string, unknown>;
  trigger_mode: AutofillTriggerMode | string;
  overwrite_scope: AutofillOverwriteScope | string;
  protect_manual_values: boolean;
  daily_call_limit: number;
  monthly_call_limit: number;
  calls_used_today: number;
  calls_used_month: number;
  usage_day_key: string;
  usage_month_key: string;
  enabled: boolean;
  created_by_uid: string;
  created_at_ms: number;
  updated_at_ms: number;
}

export interface AutofillCellStateView {
  record_uid: string;
  field_uid: string;
  config_uid: string;
  status: AutofillCellStatus | string;
  last_input_hash: string;
  last_input_version: number;
  model_uid?: string | null;
  model_id?: string | null;
  source_summary: Record<string, unknown>;
  failure_reason: string;
  ran_at_ms: number;
  trigger_source: string;
}

export interface AutofillRunResult {
  config_uid: string;
  table_uid: string;
  field_uid: string;
  mode: "manual" | "regenerate" | string;
  model_calls_made: number;
  succeeded_count: number;
  failed_count: number;
  skipped_manual_count: number;
  skipped_non_empty_count: number;
  skipped_dedup_count: number;
  blocked_quota_count: number;
  trigger_suppression_token: string;
  cells: AutofillCellStateView[];
}

export interface AutofillStatesResponse {
  table_uid: string;
  field_uid: string;
  config: AutofillConfigView | null;
  items: AutofillCellStateView[];
  states: AutofillCellStateView[];
  total: number;
}

export const AUTOFILL_OUTPUT_TYPES: AutofillOutputType[] = [
  "text",
  "integer",
  "decimal",
  "currency",
  "date",
  "single_select",
  "checkbox",
];

const SYSTEM_READONLY_TYPES = new Set([
  "formula",
  "lookup",
  "rollup",
  "auto_number",
  "created_at",
  "created_by",
  "updated_at",
  "updated_by",
]);

/**
 * Returns candidate target fields for AI auto-fill, prioritizing `ai_fill` fields first.
 */
export function autofillCandidateFields(fields: FieldDef[]): FieldDef[] {
  const aiFill = fields.filter((f) => f.field_type === "ai_fill");
  const others = fields.filter(
    (f) => f.field_type !== "ai_fill" && !SYSTEM_READONLY_TYPES.has(f.field_type),
  );
  return [...aiFill, ...others];
}

/**
 * Returns eligible input fields excluding the target field itself (prevents self-loop).
 */
export function availableInputFields(fields: FieldDef[], targetFieldUid: string): FieldDef[] {
  return fields.filter((f) => f.field_uid !== targetFieldUid);
}

/**
 * Svelte 5 `<input type="number">` safe integer parser (accepts string | number | null).
 */
export function parseNonNegativeInt(
  raw: string | number | null | undefined,
  fallback: number,
): number {
  if (raw === null || raw === undefined) return fallback;
  const trimmed = String(raw).trim();
  if (trimmed.length === 0) return fallback;
  const parsed = Number(trimmed);
  if (!Number.isFinite(parsed) || parsed < 0) return fallback;
  return Math.floor(parsed);
}

export interface ConfigureAutofillDraft {
  inputFieldUids: string[];
  modelId: string;
  promptTemplate: string;
  outputType: string;
  triggerMode: AutofillTriggerMode;
  overwriteScope: AutofillOverwriteScope;
  protectManualValues: boolean;
  dailyCallLimit: string | number | null;
  monthlyCallLimit: string | number | null;
  enabled: boolean;
}

export function buildConfigureAutofillPayload(
  draft: ConfigureAutofillDraft,
): Record<string, unknown> {
  const payload: Record<string, unknown> = {
    input_field_uids: [...draft.inputFieldUids],
    prompt_template: draft.promptTemplate.trim(),
    output_type: draft.outputType,
    trigger_mode: draft.triggerMode,
    overwrite_scope: draft.overwriteScope,
    protect_manual_values: draft.protectManualValues,
    daily_call_limit: parseNonNegativeInt(draft.dailyCallLimit, 100),
    monthly_call_limit: parseNonNegativeInt(draft.monthlyCallLimit, 3000),
    enabled: draft.enabled,
  };
  const trimmedModel = draft.modelId.trim();
  if (trimmedModel.length > 0) {
    payload.model_id = trimmedModel;
  }
  return payload;
}

export function buildRunAutofillPayload(input: {
  recordUids?: string[];
  mode?: "manual" | "regenerate";
  confirmed?: boolean;
}): Record<string, unknown> {
  const payload: Record<string, unknown> = {
    mode: input.mode ?? "manual",
    confirmed: input.confirmed ?? false,
  };
  if (input.recordUids && input.recordUids.length > 0) {
    payload.record_uids = [...input.recordUids];
  }
  return payload;
}

export function cellStatusI18nKey(status: string): string {
  switch (status) {
    case "succeeded":
      return "ai.autofill.cell_status.succeeded";
    case "failed":
      return "ai.autofill.cell_status.failed";
    case "skipped_manual":
      return "ai.autofill.cell_status.skipped_manual";
    case "skipped_non_empty":
      return "ai.autofill.cell_status.skipped_non_empty";
    case "skipped_dedup":
      return "ai.autofill.cell_status.skipped_dedup";
    case "blocked_quota":
      return "ai.autofill.cell_status.blocked_quota";
    default:
      return "ai.autofill.cell_status.failed";
  }
}

export function formatSourceSummary(
  summary: Record<string, unknown> | null | undefined,
  fieldNames: Record<string, string>,
): string {
  if (!summary || typeof summary !== "object") return "—";
  const entries = Object.entries(summary);
  if (entries.length === 0) return "—";
  return entries
    .map(([key, val]) => {
      const label = fieldNames[key] ?? key;
      const text =
        val === null || val === undefined
          ? "—"
          : typeof val === "string"
            ? val
            : typeof val === "number" || typeof val === "boolean"
              ? String(val)
              : JSON.stringify(val);
      return `${label}: ${text}`;
    })
    .join(" · ");
}

export function formatRunTimestamp(ms: number | null | undefined): string {
  if (!ms || !Number.isFinite(ms)) return "—";
  try {
    return new Date(ms).toISOString().replace("T", " ").slice(0, 19);
  } catch {
    return String(ms);
  }
}

export function isQuotaExceededError(err: Partial<ApiError> | null | undefined): boolean {
  if (!err) return false;
  if (err.status === 429) return true;
  if (err.code === "AUTOFILL_QUOTA_EXCEEDED") return true;
  const nested = err.details?.error as { code?: string } | undefined;
  return nested?.code === "AUTOFILL_QUOTA_EXCEEDED";
}

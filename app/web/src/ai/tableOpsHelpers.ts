import type {
  FieldAggregateSummary,
  FieldDef,
  FilterGroup,
  GroupLevelSpec,
  RecordGroupBucket,
  SortSpec,
} from "../tables/types";

export interface CurrencyAmount {
  amount: string;
  currency: string;
}

export interface CurrencyAggregateItem {
  field_uid: string;
  field_name: string;
  sums_by_currency: Record<string, string>;
  grand_total?: CurrencyAmount | null;
  mixed_currencies: boolean;
  error_code?: string | null;
}

export interface AiTableQueryRecord {
  record_uid: string;
  version: number;
  values: Record<string, unknown>;
}

export interface AiTableQueryResponse {
  table_uid: string;
  view_uid?: string | null;
  schema_version: number;
  total_matched: number;
  records: AiTableQueryRecord[];
  groups: RecordGroupBucket[];
  totals: FieldAggregateSummary[];
  currency_aggregates: CurrencyAggregateItem[];
  engine_computed: boolean;
  hidden_sensitive_count: number;
}

export type AiTableBatchScope = "current_page" | "selected" | "all_filtered";
export type AiTableBatchStatus = "preview" | "succeeded" | "partial_failed" | "failed";
export type AiTableBatchRowStatus = "pending" | "succeeded" | "failed" | "manual_protected";

export interface AiTableBatchRowItem {
  row_uid: string;
  seq_no: number;
  record_uid: string;
  expected_version: number;
  applied_version?: number | null;
  status: AiTableBatchRowStatus | string;
  patch_fields: Record<string, unknown>;
  protected_field_uids: string[];
  applied_field_uids: string[];
  attempt_count: number;
  error_code?: string | null;
  error_message?: string | null;
  updated_at_ms: number;
}

export interface AiTableBatchDetail {
  batch_uid: string;
  plan_uid?: string | null;
  project_uid: string;
  table_uid: string;
  scope: AiTableBatchScope | string;
  status: AiTableBatchStatus | string;
  protect_manual_values: boolean;
  total_rows: number;
  pending_count: number;
  succeeded_count: number;
  failed_count: number;
  manual_protected_count: number;
  rows: AiTableBatchRowItem[];
  created_at_ms: number;
  updated_at_ms: number;
}

export interface AiTableBatchPreviewResponse {
  batch: AiTableBatchDetail;
  plan?: { plan_uid: string; status: string } | null;
  items?: Array<{ item_uid: string; status: string }>;
}

export interface AiTableBatchCommitResponse {
  batch: AiTableBatchDetail;
}

export interface AiTableBatchRetryResponse {
  batch: AiTableBatchDetail;
  retried_count: number;
}

export interface CurrencySumEntry {
  currency: string;
  amount: string;
}

const COMPUTED_FIELD_TYPES = new Set(["formula", "lookup", "rollup", "auto_number", "created_time", "updated_time"]);
const AGGREGATABLE_FIELD_TYPES = new Set(["currency", "number", "decimal", "integer", "percent"]);

export function editableTableFields(fields: FieldDef[]): FieldDef[] {
  return fields.filter((f) => !COMPUTED_FIELD_TYPES.has(f.field_type));
}

export function aggregatableTableFields(fields: FieldDef[]): FieldDef[] {
  return fields.filter((f) => AGGREGATABLE_FIELD_TYPES.has(f.field_type));
}

/**
 * Sorts per-currency totals deterministically by ISO currency code so mixed
 * currencies are always shown separately and never merged without an FX rate.
 */
export function formatCurrencyBreakdown(
  sumsByCurrency: Record<string, string> | null | undefined,
): CurrencySumEntry[] {
  if (!sumsByCurrency || typeof sumsByCurrency !== "object") return [];
  return Object.entries(sumsByCurrency)
    .filter(([k]) => k.trim().length > 0)
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([currency, amount]) => ({
      currency,
      amount: String(amount),
    }));
}

/**
 * Coerces a form input value into the appropriate JSON patch value for a field.
 * Preserves invalid numeric strings so backend type validation can flag per-row
 * errors cleanly when desired.
 */
export function parsePatchValueForField(
  field: Pick<FieldDef, "field_type"> | null | undefined,
  raw: string | number | boolean | null | undefined,
  currencyCode = "USD",
): unknown {
  if (raw === null || raw === undefined) return null;
  const ftype = field?.field_type ?? "text";
  if (ftype === "boolean" || ftype === "checkbox") {
    if (typeof raw === "boolean") return raw;
    const lowered = String(raw).trim().toLowerCase();
    return lowered === "true" || lowered === "1" || lowered === "yes";
  }
  const str = String(raw).trim();
  if (ftype === "currency") {
    const code = currencyCode.trim().toUpperCase() || "USD";
    return { amount: str, currency: code };
  }
  if (ftype === "integer" || ftype === "number" || ftype === "decimal" || ftype === "percent") {
    if (str.length === 0) return null;
    const parsed = Number(str);
    return Number.isFinite(parsed) ? parsed : str;
  }
  return str;
}

export interface BuildQueryPayloadInput {
  viewUid?: string | null;
  filter?: FilterGroup | null;
  sorts?: SortSpec[];
  groups?: GroupLevelSpec[];
  search?: string;
  aggFieldUids?: string[];
  limit?: number;
}

export function hasActiveFilterNodes(filter: FilterGroup | null | undefined): boolean {
  if (!filter || !Array.isArray(filter.nodes)) return false;
  return filter.nodes.some((n) =>
    n.kind === "condition" ? true : hasActiveFilterNodes(n),
  );
}

export function buildAiQueryPayload(input: BuildQueryPayloadInput): Record<string, unknown> {
  const payload: Record<string, unknown> = {
    limit: input.limit ?? 100,
  };
  if (input.viewUid) payload.view_uid = input.viewUid;
  if (input.filter && hasActiveFilterNodes(input.filter)) {
    payload.filter = input.filter;
  }
  if (input.sorts && input.sorts.length > 0) payload.sorts = input.sorts;
  if (input.groups && input.groups.length > 0) payload.groups = input.groups;
  const trimmedSearch = (input.search ?? "").trim();
  if (trimmedSearch.length > 0) payload.search = trimmedSearch;
  if (input.aggFieldUids && input.aggFieldUids.length > 0) {
    payload.agg_field_uids = [...input.aggFieldUids];
  }
  return payload;
}

export interface BuildBatchPreviewPayloadInput {
  scope: AiTableBatchScope;
  currentPageRecordUids: string[];
  selectedRecordUids: string[];
  viewUid?: string | null;
  filter?: FilterGroup | null;
  search?: string;
  fieldPatches: Record<string, unknown>;
  protectManualValues: boolean;
  idempotencyKey?: string;
}

export function buildBatchPreviewPayload(
  input: BuildBatchPreviewPayloadInput,
): Record<string, unknown> {
  const payload: Record<string, unknown> = {
    scope: input.scope,
    field_patches: input.fieldPatches,
    protect_manual_values: input.protectManualValues,
  };
  if (input.scope === "selected") {
    payload.target_record_uids = [...input.selectedRecordUids];
  } else if (input.scope === "current_page") {
    payload.target_record_uids = [...input.currentPageRecordUids];
  }
  if (input.viewUid) payload.view_uid = input.viewUid;
  if (input.filter && hasActiveFilterNodes(input.filter)) {
    payload.filter = input.filter;
  }
  const trimmedSearch = (input.search ?? "").trim();
  if (trimmedSearch.length > 0) payload.search = trimmedSearch;
  if (input.idempotencyKey) payload.idempotency_key = input.idempotencyKey;
  return payload;
}

export function buildRetryPayload(
  refreshExpectedVersions: boolean,
  rowOverrides: Record<string, Record<string, unknown>>,
): Record<string, unknown> {
  const cleanedOverrides: Record<string, Record<string, unknown>> = {};
  for (const [recordUid, patch] of Object.entries(rowOverrides)) {
    if (patch && Object.keys(patch).length > 0) {
      cleanedOverrides[recordUid] = patch;
    }
  }
  const payload: Record<string, unknown> = {
    refresh_expected_versions: refreshExpectedVersions,
  };
  if (Object.keys(cleanedOverrides).length > 0) {
    payload.patch_overrides = cleanedOverrides;
  }
  return payload;
}

export function batchStatusI18nKey(status: string): string {
  switch (status) {
    case "preview":
      return "ai.table_ops.status.preview";
    case "succeeded":
      return "ai.table_ops.status.succeeded";
    case "partial_failed":
      return "ai.table_ops.status.partial_failed";
    case "failed":
      return "ai.table_ops.status.failed";
    default:
      return "ai.table_ops.status.preview";
  }
}

export function rowStatusI18nKey(status: string): string {
  switch (status) {
    case "pending":
      return "ai.table_ops.row_status.pending";
    case "succeeded":
      return "ai.table_ops.row_status.succeeded";
    case "failed":
      return "ai.table_ops.row_status.failed";
    case "manual_protected":
      return "ai.table_ops.row_status.manual_protected";
    default:
      return "ai.table_ops.row_status.pending";
  }
}

export function batchErrorsCsvUrl(
  projectUid: string,
  tableUid: string,
  batchUid: string,
): string {
  return `/api/v1/projects/${encodeURIComponent(projectUid)}/ai/tables/${encodeURIComponent(tableUid)}/batch-update/${encodeURIComponent(batchUid)}/errors.csv`;
}

export function formatRecordCellPreview(val: unknown): string {
  if (val === null || val === undefined) return "—";
  if (typeof val === "string") return val;
  if (typeof val === "number" || typeof val === "boolean") return String(val);
  if (typeof val === "object" && "amount" in val && "currency" in val) {
    const obj = val as { amount: unknown; currency: unknown };
    return `${String(obj.amount)} ${String(obj.currency)}`;
  }
  try {
    return JSON.stringify(val);
  } catch {
    return String(val);
  }
}

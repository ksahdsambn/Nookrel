import type { ApiError } from "../api/client";

export type DocAiTranslator = (
  id: string,
  params?: Record<string, string | number | Date>,
) => string;

export const DOC_SELECTION_OPS = ["rewrite", "polish", "proofread", "summarize"] as const;
export type DocSelectionOp = (typeof DOC_SELECTION_OPS)[number];

export interface DocStaleSourceItem {
  resource_kind: string;
  resource_uid: string;
  bound_version: string | number;
  current_version: string | number | null;
}

export interface DocSourceFreshness {
  has_binding: boolean;
  source_updated: boolean;
  generated_at_ms?: number | null;
  criteria_text?: string;
  stale_sources: DocStaleSourceItem[];
  bound_sources?: Array<Record<string, unknown>>;
  unconfirmed_inferences: string[];
}

export interface DocDataCheckDiscrepancy {
  source_kind?: string;
  source_uid?: string;
  expected_value?: unknown;
  live_value?: unknown;
  detail: string;
}

export interface DocDataCheckResult {
  doc_uid: string;
  checked_at_ms?: number;
  is_consistent: boolean;
  source_updated: boolean;
  discrepancies: DocDataCheckDiscrepancy[];
  stale_sources: DocStaleSourceItem[];
  unconfirmed_inferences: string[];
}

export function normalizeFreshnessResponse(raw: unknown): DocSourceFreshness {
  const obj = (raw && typeof raw === "object" ? raw : {}) as Record<string, unknown>;
  const inner = (
    obj.freshness && typeof obj.freshness === "object" ? obj.freshness : obj
  ) as Record<string, unknown>;
  const stale = Array.isArray(inner.stale_sources)
    ? (inner.stale_sources as DocStaleSourceItem[])
    : [];
  const inferences = Array.isArray(inner.unconfirmed_inferences)
    ? inner.unconfirmed_inferences.map((x) => String(x))
    : [];
  return {
    has_binding: Boolean(inner.has_binding ?? (stale.length > 0 || inferences.length > 0 || inner.generated_at_ms)),
    source_updated: Boolean(inner.source_updated ?? stale.length > 0),
    generated_at_ms: typeof inner.generated_at_ms === "number" ? inner.generated_at_ms : null,
    criteria_text: typeof inner.criteria_text === "string" ? inner.criteria_text : "",
    stale_sources: stale,
    bound_sources: Array.isArray(inner.bound_sources)
      ? (inner.bound_sources as Array<Record<string, unknown>>)
      : [],
    unconfirmed_inferences: inferences,
  };
}

export function normalizeDataCheckResponse(raw: unknown, docUidFallback = ""): DocDataCheckResult {
  const obj = (raw && typeof raw === "object" ? raw : {}) as Record<string, unknown>;
  const inner = (
    obj.check && typeof obj.check === "object" ? obj.check : obj
  ) as Record<string, unknown>;
  const discrepancies = Array.isArray(inner.discrepancies)
    ? (inner.discrepancies as DocDataCheckDiscrepancy[])
    : [];
  const stale = Array.isArray(inner.stale_sources)
    ? (inner.stale_sources as DocStaleSourceItem[])
    : [];
  const inferences = Array.isArray(inner.unconfirmed_inferences)
    ? inner.unconfirmed_inferences.map((x) => String(x))
    : [];
  return {
    doc_uid: typeof inner.doc_uid === "string" ? inner.doc_uid : docUidFallback,
    ...(typeof inner.checked_at_ms === "number" ? { checked_at_ms: inner.checked_at_ms } : {}),
    is_consistent: Boolean(inner.is_consistent ?? (discrepancies.length === 0 && stale.length === 0)),
    source_updated: Boolean(inner.source_updated ?? stale.length > 0),
    discrepancies,
    stale_sources: stale,
    unconfirmed_inferences: inferences,
  };
}

export function docSelectionOpLabel(t: DocAiTranslator, op: string): string {
  switch (op) {
    case "rewrite":
      return t("ai.doc.op.rewrite");
    case "polish":
      return t("ai.doc.op.polish");
    case "proofread":
      return t("ai.doc.op.proofread");
    case "summarize":
      return t("ai.doc.op.summarize");
    default:
      return op;
  }
}

export function formatDocAiError(t: DocAiTranslator, err: unknown): string {
  if (err && typeof err === "object") {
    const apiErr = err as Partial<ApiError>;
    switch (apiErr.code) {
      case "EMPTY_SELECTION":
        return t("ai.doc.error.empty_selection");
      case "VERSION_CONFLICT":
        return t("ai.doc.error.source_conflict");
      case "NO_REPORT_BINDING":
        return t("ai.doc.error.no_binding");
      default:
        break;
    }
    if (typeof apiErr.message === "string" && apiErr.message.trim()) {
      return apiErr.message;
    }
  }
  return err instanceof Error ? err.message : String(err);
}

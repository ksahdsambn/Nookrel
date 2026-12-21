export interface SourceVersionRef {
  resource_kind: string;
  resource_uid: string;
  title: string;
  version: number;
  updated_at_ms: number;
}

export interface AiProjectSummaryRecord {
  summary_uid: string;
  project_uid: string;
  kind: "home_summary" | "weekly_report" | "risk_analysis" | string;
  generated_at_ms: number;
  criteria: Record<string, unknown>;
  filter_scope: Record<string, unknown>;
  source_versions: SourceVersionRef[];
  omissions: string[];
  unconfirmed_inferences: string[];
  stale_recalculating: boolean;
  partial_failure_notice: string;
  content: Record<string, unknown>;
  created_by_uid: string;
}

export interface InsightChangePlanPreview {
  summary_uid: string;
  plan: { plan_uid: string; status?: string; title?: string };
  items: Array<{ item_uid?: string; item_key?: string; status?: string }>;
}

export interface FinancialCurrencyTotal {
  currency: string;
  income_total: string;
  expense_total: string;
  net_total: string;
  row_count: number;
}

export interface StaleFormulaItem {
  table_uid: string;
  table_name: string;
  field_uid: string;
  field_name: string;
  record_uid: string;
  status: string;
  last_valid_value?: unknown;
  last_valid_at_ms?: number | null;
  last_valid_seq?: number | null;
}

export interface RiskItem {
  risk_key: string;
  severity: string;
  category: string;
  title: string;
  reason: string;
  suggested_followup_title?: string;
  source_kind?: string;
  source_uid?: string;
  source_version?: number;
}

export interface WorkspaceDraftItem {
  item_key: string;
  title?: string;
  name?: string;
  label?: string;
  kind?: string;
  config_label?: string;
  selected?: boolean;
  canceled?: boolean;
  list_key?: string;
  field_count?: number;
  sheet_count?: number;
  depends_on?: string[];
  status?: string;
}

export interface WorkspaceCrossLink {
  from_kind?: string;
  from_uid?: string;
  to_kind?: string;
  to_uid?: string;
  link_kind?: string;
  verified?: boolean;
  label?: string;
}

export interface FullWorkspacePlanDetail {
  workspace_plan_uid: string;
  plan_uid: string;
  initiator_uid: string;
  idempotency_key: string;
  prompt_text: string;
  template_key: string;
  locale: string;
  project_draft: { name?: string; description?: string; timezone?: string };
  modules_draft: WorkspaceDraftItem[];
  lists_draft: WorkspaceDraftItem[];
  tasks_draft: WorkspaceDraftItem[];
  docs_draft: WorkspaceDraftItem[];
  tables_draft: WorkspaceDraftItem[];
  workbooks_draft: WorkspaceDraftItem[];
  auth_scope?: { initiator_uid?: string; project_role?: string };
  created_project_uid?: string | null;
  created_resources?: Record<string, unknown>;
  cross_links: WorkspaceCrossLink[];
  status: "preview" | "partial_failed" | "committed" | "canceled" | string;
  active_items_count: number;
  canceled_items_count: number;
  broken_dependency_count: number;
  valid_for_commit: boolean;
  created_at_ms: number;
  updated_at_ms: number;
}

export function unwrapSummaryResponse(res: unknown): AiProjectSummaryRecord | null {
  if (!res || typeof res !== "object") return null;
  const obj = res as Record<string, unknown>;
  const candidate = obj.summary ?? obj.report ?? obj.analysis ?? obj;
  if (!candidate || typeof candidate !== "object") return null;
  const rec = candidate as Record<string, unknown>;
  if (typeof rec.summary_uid !== "string") return null;
  return rec as unknown as AiProjectSummaryRecord;
}

export function unwrapPreviewPlanUid(res: unknown): string | null {
  if (!res || typeof res !== "object") return null;
  const obj = res as Record<string, unknown>;
  const plan =
    (obj.plan as { plan_uid?: string } | undefined) ??
    ((obj.preview as { plan?: { plan_uid?: string } } | undefined)?.plan);
  return typeof plan?.plan_uid === "string" ? plan.plan_uid : null;
}

export function formatFinancialTotals(
  rawTotals: unknown,
): FinancialCurrencyTotal[] {
  if (!rawTotals || typeof rawTotals !== "object") return [];
  return Object.entries(rawTotals as Record<string, unknown>)
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([currency, entry]) => {
      const obj = (entry && typeof entry === "object" ? entry : {}) as Record<string, unknown>;
      return {
        currency: typeof obj.currency === "string" ? obj.currency : currency,
        income_total: String(obj.income_total ?? "0.00"),
        expense_total: String(obj.expense_total ?? "0.00"),
        net_total: String(obj.net_total ?? "0.00"),
        row_count: typeof obj.row_count === "number" ? obj.row_count : 0,
      };
    });
}

export function extractStaleFormulas(content: Record<string, unknown> | null | undefined): StaleFormulaItem[] {
  if (!content || !Array.isArray(content.stale_formulas)) return [];
  return content.stale_formulas as StaleFormulaItem[];
}

export function extractRiskAnalysis(content: Record<string, unknown> | null | undefined): {
  currentManualHealth: string;
  healthModified: boolean;
  suggestedAdvisory: string;
  risks: RiskItem[];
} {
  if (!content || typeof content !== "object") {
    return {
      currentManualHealth: "normal",
      healthModified: false,
      suggestedAdvisory: "",
      risks: [],
    };
  }
  return {
    currentManualHealth: String(content.current_manual_health_status ?? "normal"),
    healthModified: Boolean(content.health_status_modified ?? false),
    suggestedAdvisory: String(content.suggested_health_advisory ?? ""),
    risks: Array.isArray(content.risks) ? (content.risks as RiskItem[]) : [],
  };
}

export function extractStringLines(val: unknown): string[] {
  if (!Array.isArray(val)) return [];
  return val
    .map((item) => {
      if (typeof item === "string") return item;
      if (item && typeof item === "object") {
        const obj = item as Record<string, unknown>;
        return String(
          obj.title ?? obj.summary ?? obj.message ?? obj.reason ?? obj.label ?? JSON.stringify(obj),
        );
      }
      return String(item ?? "");
    })
    .filter((s) => s.trim().length > 0);
}

export function isDraftItemSelected(item: WorkspaceDraftItem): boolean {
  if (typeof item.selected === "boolean") return item.selected;
  if (typeof item.canceled === "boolean") return !item.canceled;
  if (item.status === "canceled") return false;
  return true;
}

export function countWorkspaceDraftResources(plan: FullWorkspacePlanDetail | null): {
  modules: number;
  lists: number;
  tasks: number;
  docs: number;
  tables: number;
  workbooks: number;
} {
  if (!plan) {
    return { modules: 0, lists: 0, tasks: 0, docs: 0, tables: 0, workbooks: 0 };
  }
  const count = (arr?: WorkspaceDraftItem[]) =>
    Array.isArray(arr) ? arr.filter(isDraftItemSelected).length : 0;
  return {
    modules: count(plan.modules_draft),
    lists: count(plan.lists_draft),
    tasks: count(plan.tasks_draft),
    docs: count(plan.docs_draft),
    tables: count(plan.tables_draft),
    workbooks: count(plan.workbooks_draft),
  };
}

export function formatInsightTimestamp(ms: number | null | undefined): string {
  if (!ms || !Number.isFinite(ms)) return "—";
  try {
    return new Date(ms).toISOString().replace("T", " ").slice(0, 19);
  } catch {
    return String(ms);
  }
}

export function workspacePlanStatusKey(status: string): string {
  switch (status) {
    case "preview":
      return "ai.ws_plan.status.preview";
    case "partial_failed":
      return "ai.ws_plan.status.partial_failed";
    case "committed":
      return "ai.ws_plan.status.committed";
    case "canceled":
      return "ai.ws_plan.status.canceled";
    default:
      return "ai.ws_plan.status.preview";
  }
}

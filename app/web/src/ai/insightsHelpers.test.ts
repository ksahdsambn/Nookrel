import { describe, expect, it } from "vitest";
import {
  countWorkspaceDraftResources,
  extractRiskAnalysis,
  extractStringLines,
  formatFinancialTotals,
  formatInsightTimestamp,
  unwrapPreviewPlanUid,
  unwrapSummaryResponse,
  workspacePlanStatusKey,
  type FullWorkspacePlanDetail,
} from "./insightsHelpers";

describe("insightsHelpers (T128)", () => {
  it("unwraps summary and preview plan envelopes defensively", () => {
    const rec = {
      summary_uid: "sum_1",
      project_uid: "prj_1",
      kind: "weekly_report",
      generated_at_ms: 1760000000000,
      criteria: {},
      filter_scope: {},
      source_versions: [],
      omissions: [],
      unconfirmed_inferences: [],
      stale_recalculating: true,
      partial_failure_notice: "",
      content: {},
      created_by_uid: "usr_1",
    };
    expect(unwrapSummaryResponse({ summary: rec })?.summary_uid).toBe("sum_1");
    expect(unwrapSummaryResponse({ report: rec })?.summary_uid).toBe("sum_1");
    expect(unwrapSummaryResponse({ analysis: rec })?.summary_uid).toBe("sum_1");
    expect(unwrapSummaryResponse({ summary: null })).toBeNull();

    expect(unwrapPreviewPlanUid({ summary_uid: "sum_1", plan: { plan_uid: "pln_9" }, items: [] })).toBe(
      "pln_9",
    );
    expect(unwrapPreviewPlanUid({})).toBeNull();
  });

  it("formats deterministic per-currency financial totals sorted by currency code", () => {
    const totals = formatFinancialTotals({
      USD: { currency: "USD", income_total: "1200.00", expense_total: "300.00", net_total: "900.00", row_count: 4 },
      CNY: { currency: "CNY", income_total: "500.00", expense_total: "100.00", net_total: "400.00", row_count: 2 },
    });
    expect(totals.map((t) => `${t.currency}:${t.net_total}`)).toEqual(["CNY:400.00", "USD:900.00"]);
  });

  it("extracts read-only risk analysis fields and counts selected 6-resource workspace drafts", () => {
    const risk = extractRiskAnalysis({
      current_manual_health_status: "normal",
      health_status_modified: false,
      suggested_health_advisory: "at_risk",
      risks: [{ risk_key: "rk_1", severity: "high", category: "overdue", title: "Overdue task", reason: "Past due" }],
    });
    expect(risk.currentManualHealth).toBe("normal");
    expect(risk.healthModified).toBe(false);
    expect(risk.risks).toHaveLength(1);

    const plan: FullWorkspacePlanDetail = {
      workspace_plan_uid: "wsp_1",
      plan_uid: "pln_1",
      initiator_uid: "usr_1",
      idempotency_key: "idem_1",
      prompt_text: "Build workspace",
      template_key: "asset_management",
      locale: "zh-CN",
      project_draft: { name: "Demo" },
      modules_draft: [{ item_key: "mod_1", selected: true }],
      lists_draft: [{ item_key: "lst_1", selected: true }],
      tasks_draft: [
        { item_key: "tsk_1", selected: true },
        { item_key: "tsk_2", selected: false },
      ],
      docs_draft: [{ item_key: "doc_1", selected: true }],
      tables_draft: [{ item_key: "tbl_1", selected: true }],
      workbooks_draft: [{ item_key: "wb_1", selected: false }],
      cross_links: [],
      status: "preview",
      active_items_count: 5,
      canceled_items_count: 2,
      broken_dependency_count: 0,
      valid_for_commit: true,
      created_at_ms: 1760000000000,
      updated_at_ms: 1760000000000,
    };
    expect(countWorkspaceDraftResources(plan)).toEqual({
      modules: 1,
      lists: 1,
      tasks: 1,
      docs: 1,
      tables: 1,
      workbooks: 0,
    });
    expect(extractStringLines(["Alpha", { title: "Beta" }])).toEqual(["Alpha", "Beta"]);
    expect(formatInsightTimestamp(1760000000000)).toContain("2025-");
    expect(workspacePlanStatusKey("partial_failed")).toBe("ai.ws_plan.status.partial_failed");
  });
});

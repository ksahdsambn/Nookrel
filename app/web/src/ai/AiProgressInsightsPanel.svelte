<script lang="ts">
  import { apiRequest, type ApiError } from "../api/client";
  import type { MessageParams } from "../i18n/index";
  import {
    extractRiskAnalysis,
    extractStaleFormulas,
    extractStringLines,
    formatFinancialTotals,
    formatInsightTimestamp,
    unwrapPreviewPlanUid,
    unwrapSummaryResponse,
    type AiProjectSummaryRecord,
  } from "./insightsHelpers";

  type Translator = (id: string, params?: MessageParams) => string;

  let {
    t,
    projectUid,
    onNavigate,
    onClose,
  }: {
    t: Translator;
    projectUid: string;
    onNavigate: (path: string) => void;
    onClose?: () => void;
  } = $props();

  let weeklyReport = $state<AiProjectSummaryRecord | null>(null);
  let riskSummary = $state<AiProjectSummaryRecord | null>(null);
  let busyWeekly = $state(false);
  let busyRisk = $state(false);
  let busyFollowup = $state(false);
  let errorMsg = $state<string | null>(null);
  let followupPlanUid = $state<string | null>(null);

  $effect(() => {
    void projectUid;
    weeklyReport = null;
    riskSummary = null;
    followupPlanUid = null;
    errorMsg = null;
  });

  const financialTotals = $derived(formatFinancialTotals(weeklyReport?.content?.financial_totals));
  const staleFormulas = $derived(extractStaleFormulas(weeklyReport?.content));
  const weeklyHighlights = $derived(extractStringLines(weeklyReport?.content?.highlights));
  const riskData = $derived(extractRiskAnalysis(riskSummary?.content));

  async function generateWeeklyReport(): Promise<void> {
    busyWeekly = true;
    errorMsg = null;
    try {
      const res = await apiRequest<unknown>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/ai/progress/weekly-report`,
        {
          method: "POST",
          csrf: true,
          body: {
            table_uids: [],
            include_financial_rollup: true,
            simulate_partial_failure: false,
          },
        },
      );
      weeklyReport = unwrapSummaryResponse(res);
    } catch (err) {
      const apiErr = err as ApiError;
      errorMsg = apiErr.message || t("system.error.internal");
    } finally {
      busyWeekly = false;
    }
  }

  async function generateRiskAnalysis(): Promise<void> {
    busyRisk = true;
    errorMsg = null;
    followupPlanUid = null;
    try {
      const res = await apiRequest<unknown>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/ai/progress/risk-analysis`,
        {
          method: "POST",
          csrf: true,
          body: {},
        },
      );
      riskSummary = unwrapSummaryResponse(res);
    } catch (err) {
      const apiErr = err as ApiError;
      errorMsg = apiErr.message || t("system.error.internal");
    } finally {
      busyRisk = false;
    }
  }

  async function previewRiskFollowupTasks(): Promise<void> {
    if (!riskSummary) return;
    busyFollowup = true;
    errorMsg = null;
    try {
      const res = await apiRequest<unknown>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/ai/progress/risk-analysis/to-tasks/preview`,
        {
          method: "POST",
          csrf: true,
          body: {
            summary_uid: riskSummary.summary_uid,
            risk_keys: [],
          },
        },
      );
      followupPlanUid = unwrapPreviewPlanUid(res);
    } catch (err) {
      const apiErr = err as ApiError;
      errorMsg = apiErr.message || t("system.error.internal");
    } finally {
      busyFollowup = false;
    }
  }

  function openFollowupPlan(): void {
    if (!followupPlanUid) return;
    onNavigate(
      `/projects/${encodeURIComponent(projectUid)}?plan=${encodeURIComponent(followupPlanUid)}`,
    );
  }
</script>

<section
  class="nk-card nk-ai-prog-panel"
  data-testid="ai-progress-insights-panel"
  aria-label={t("ai.insights.progress_title")}
>
  <div class="nk-row nk-ai-prog-header">
    <div>
      <h2 class="nk-ai-prog-title">{t("ai.insights.progress_title")}</h2>
      <p class="nk-muted nk-ai-prog-sub">{t("ai.insights.progress_subtitle")}</p>
    </div>
    {#if onClose}
      <button
        type="button"
        class="nk-button"
        data-testid="ai-progress-close-btn"
        onclick={onClose}
      >
        {t("ai.insights.close")}
      </button>
    {/if}
  </div>

  <div class="nk-row nk-ai-prog-actions">
    <button
      type="button"
      class="nk-button nk-button-primary"
      disabled={busyWeekly}
      data-testid="ai-progress-weekly-btn"
      onclick={() => void generateWeeklyReport()}
    >
      {busyWeekly ? t("ai.insights.generating") : t("ai.insights.weekly_report_btn")}
    </button>
    <button
      type="button"
      class="nk-button"
      disabled={busyRisk}
      data-testid="ai-progress-risk-btn"
      onclick={() => void generateRiskAnalysis()}
    >
      {busyRisk ? t("ai.insights.analyzing") : t("ai.insights.risk_analysis_btn")}
    </button>
  </div>

  {#if errorMsg}
    <p class="nk-error" role="alert" data-testid="ai-progress-error">{errorMsg}</p>
  {/if}

  {#if weeklyReport}
    <div class="nk-ai-prog-section" data-testid="ai-weekly-report-card">
      <h3 class="nk-ai-prog-heading">{t("ai.insights.weekly_report_heading")}</h3>
      <div class="nk-row nk-ai-prog-badges">
        <span class="nk-badge" data-testid="ai-weekly-generated-at">
          {t("ai.insights.generated_at", {
            time: formatInsightTimestamp(weeklyReport.generated_at_ms),
          })}
        </span>
        <span class="nk-badge nk-badge-ok" data-testid="ai-weekly-sources-count">
          {t("ai.insights.sources_pinned", { count: weeklyReport.source_versions.length })}
        </span>
        {#if weeklyReport.stale_recalculating}
          <span
            class="nk-badge nk-badge-warn"
            role="status"
            data-testid="ai-weekly-stale-badge"
          >
            {t("ai.insights.stale_recalculating_badge")}
          </span>
        {/if}
      </div>

      {#if weeklyReport.partial_failure_notice}
        <p class="nk-ai-prog-warn" role="status" data-testid="ai-weekly-partial-notice">
          {weeklyReport.partial_failure_notice}
        </p>
      {/if}

      {#if financialTotals.length > 0}
        <div class="nk-ai-prog-fin-grid" data-testid="ai-weekly-financial-totals">
          {#each financialTotals as ft (ft.currency)}
            <div class="nk-ai-prog-fin-card" data-testid={`ai-weekly-fin-${ft.currency}`}>
              <strong>{ft.currency}</strong>
              <div>
                {t("ai.insights.fin_income", { amount: ft.income_total })} ·
                {t("ai.insights.fin_expense", { amount: ft.expense_total })} ·
                {t("ai.insights.fin_net", { amount: ft.net_total })}
              </div>
            </div>
          {/each}
        </div>
      {/if}

      {#if staleFormulas.length > 0}
        <div class="nk-ai-prog-warn" data-testid="ai-weekly-stale-list">
          <strong>{t("ai.insights.stale_formulas_heading")}</strong>
          <ul class="nk-ai-prog-list">
            {#each staleFormulas as sf, idx (`sf:${sf.record_uid}:${sf.field_uid}:${idx}`)}
              <li>
                {sf.table_name}.{sf.field_name} ({sf.status}) —
                {t("ai.insights.last_valid_value", {
                  value: String(sf.last_valid_value ?? "—"),
                })}
              </li>
            {/each}
          </ul>
        </div>
      {/if}

      {#if weeklyHighlights.length > 0}
        <ul class="nk-ai-prog-list" data-testid="ai-weekly-highlights">
          {#each weeklyHighlights as h, idx (`hl:${idx}`)}
            <li>{h}</li>
          {/each}
        </ul>
      {/if}

      {#if weeklyReport.omissions.length > 0}
        <div data-testid="ai-weekly-omissions">
          <strong>{t("ai.insights.omissions_label")}</strong>
          <ul class="nk-ai-prog-list">
            {#each weeklyReport.omissions as om, idx (`wom:${idx}`)}
              <li class="nk-muted">{om}</li>
            {/each}
          </ul>
        </div>
      {/if}

      {#if weeklyReport.source_versions.length > 0}
        <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
        <div
          class="nk-ai-prog-table-wrap"
          role="region"
          aria-label={t("ai.insights.sources_region")}
          tabindex="0"
        >
          <table class="nk-ai-prog-table" data-testid="ai-weekly-sources-table">
            <thead>
              <tr>
                <th>{t("ai.insights.col_kind")}</th>
                <th>{t("ai.insights.col_title")}</th>
                <th>{t("ai.insights.col_version")}</th>
              </tr>
            </thead>
            <tbody>
              {#each weeklyReport.source_versions as src, idx (`ws:${src.resource_kind}:${src.resource_uid}:${idx}`)}
                <tr>
                  <td>{src.resource_kind}</td>
                  <td>{src.title || src.resource_uid}</td>
                  <td>v{src.version}</td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      {/if}
    </div>
  {/if}

  {#if riskSummary}
    <div class="nk-ai-prog-section" data-testid="ai-risk-analysis-card">
      <h3 class="nk-ai-prog-heading">{t("ai.insights.risk_analysis_heading")}</h3>
      <div class="nk-row nk-ai-prog-badges">
        <span class="nk-badge nk-badge-ok" data-testid="ai-risk-readonly-badge">
          {t("ai.insights.health_untouched_badge", {
            status: riskData.currentManualHealth,
          })}
        </span>
        {#if riskData.suggestedAdvisory}
          <span class="nk-badge nk-badge-warn" data-testid="ai-risk-advisory-badge">
            {t("ai.insights.health_advisory_badge", {
              advisory: riskData.suggestedAdvisory,
            })}
          </span>
        {/if}
      </div>

      {#if riskData.risks.length === 0}
        <p class="nk-muted" data-testid="ai-risk-empty">{t("ai.insights.risk_empty")}</p>
      {:else}
        <ul class="nk-ai-prog-list" data-testid="ai-risk-list">
          {#each riskData.risks as rk (rk.risk_key)}
            <li data-testid={`ai-risk-item-${rk.risk_key}`}>
              <strong>[{rk.severity}] {rk.title}</strong> — {rk.reason}
            </li>
          {/each}
        </ul>
      {/if}

      <div class="nk-row nk-ai-prog-actions">
        <button
          type="button"
          class="nk-button"
          disabled={busyFollowup}
          data-testid="ai-risk-to-tasks-btn"
          onclick={() => void previewRiskFollowupTasks()}
        >
          {busyFollowup ? t("ai.insights.generating") : t("ai.insights.risk_to_tasks_btn")}
        </button>
      </div>

      {#if followupPlanUid}
        <div class="nk-ai-prog-plan-banner" role="status" data-testid="ai-risk-plan-created">
          <span>{t("ai.insights.plan_tasks_created", { planUid: followupPlanUid })}</span>
          <button
            type="button"
            class="nk-button"
            data-testid="ai-risk-open-plan-btn"
            onclick={openFollowupPlan}
          >
            {t("ai.insights.open_plan_drawer_btn")}
          </button>
        </div>
      {/if}
    </div>
  {/if}
</section>

<style>
  .nk-ai-prog-panel {
    margin-bottom: 1rem;
    border: 1px solid var(--nk-border, #d0d7de);
    display: flex;
    flex-direction: column;
    gap: 0.85rem;
  }
  .nk-ai-prog-header {
    justify-content: space-between;
    align-items: flex-start;
    gap: 0.75rem;
    flex-wrap: wrap;
  }
  .nk-ai-prog-title {
    margin: 0;
    font-size: 1.08rem;
  }
  .nk-ai-prog-heading {
    margin: 0 0 0.25rem 0;
    font-size: 0.96rem;
  }
  .nk-ai-prog-sub {
    margin: 0.2rem 0 0 0;
    font-size: 0.85rem;
  }
  .nk-ai-prog-actions,
  .nk-ai-prog-badges {
    gap: 0.5rem;
    flex-wrap: wrap;
    align-items: center;
  }
  .nk-ai-prog-section {
    border-top: 1px solid var(--nk-border, #e5e7eb);
    padding-top: 0.7rem;
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
  }
  .nk-ai-prog-fin-grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(14rem, 1fr));
    gap: 0.5rem;
  }
  .nk-ai-prog-fin-card {
    padding: 0.5rem 0.65rem;
    border: 1px solid var(--nk-border, #e2e8f0);
    border-radius: 0.375rem;
    background: var(--nk-surface-subtle, #f8fafc);
    font-size: 0.84rem;
  }
  .nk-ai-prog-warn {
    padding: 0.5rem 0.65rem;
    border-radius: 0.375rem;
    background: rgba(120, 53, 15, 0.35);
    color: #fde68a;
    border: 1px solid rgba(251, 191, 36, 0.35);
    font-size: 0.84rem;
  }
  :global(html[data-theme="light"]) .nk-ai-prog-warn {
    background: #fef3c7;
    color: #92400e;
    border-color: rgba(146, 64, 14, 0.2);
  }
  .nk-ai-prog-plan-banner {
    display: flex;
    align-items: center;
    justify-content: space-between;
    flex-wrap: wrap;
    gap: 0.5rem;
    padding: 0.45rem 0.65rem;
    border-radius: 0.375rem;
    background: rgba(6, 78, 59, 0.48);
    color: #d1fae5;
    border: 1px solid rgba(16, 185, 129, 0.32);
    font-size: 0.84rem;
  }
  :global(html[data-theme="light"]) .nk-ai-prog-plan-banner {
    background: #ecfdf5;
    color: #065f46;
    border-color: rgba(6, 95, 70, 0.2);
  }
  .nk-ai-prog-list {
    margin: 0.2rem 0 0 1.15rem;
    padding: 0;
    font-size: 0.85rem;
  }
  .nk-badge {
    display: inline-flex;
    align-items: center;
    padding: 0.15rem 0.5rem;
    border-radius: 999px;
    font-size: 0.76rem;
    font-weight: 600;
    background: rgba(30, 41, 59, 0.88);
    color: #f1f5f9;
  }
  :global(html[data-theme="light"]) .nk-badge {
    background: #e2e8f0;
    color: #1e293b;
  }
  .nk-badge-ok {
    background: #dcfce7;
    color: #166534;
  }
  .nk-badge-warn {
    background: #fef3c7;
    color: #92400e;
  }
  .nk-ai-prog-table-wrap {
    overflow-x: auto;
    max-width: 100%;
    border: 1px solid var(--nk-border, #e2e8f0);
    border-radius: 0.375rem;
  }
  .nk-ai-prog-table {
    width: 100%;
    border-collapse: collapse;
    font-size: 0.82rem;
  }
  .nk-ai-prog-table th,
  .nk-ai-prog-table td {
    text-align: left;
    padding: 0.4rem 0.55rem;
    border-bottom: 1px solid var(--nk-border, #e2e8f0);
  }
</style>

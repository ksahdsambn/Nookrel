<script lang="ts">
  import { apiRequest, type ApiError } from "../api/client";
  import type { MessageParams } from "../i18n/index";
  import {
    extractStringLines,
    formatInsightTimestamp,
    unwrapPreviewPlanUid,
    unwrapSummaryResponse,
    type AiProjectSummaryRecord,
  } from "./insightsHelpers";

  type Translator = (id: string, params?: MessageParams) => string;

  let {
    t,
    projectUid,
    canWrite = false,
    onNavigate,
  }: {
    t: Translator;
    projectUid: string;
    canWrite?: boolean;
    onNavigate: (path: string) => void;
  } = $props();

  let summary = $state<AiProjectSummaryRecord | null>(null);
  let loading = $state(true);
  let busy = $state(false);
  let showSources = $state(false);
  let errorMsg = $state<string | null>(null);
  let createdPlanUid = $state<string | null>(null);
  let createdPlanKind = $state<"tasks" | "doc" | null>(null);

  const recentChanges = $derived(extractStringLines(summary?.content?.recent_changes));
  const blockers = $derived(extractStringLines(summary?.content?.blockers));
  const risks = $derived(
    extractStringLines(summary?.content?.risks ?? summary?.content?.overdue_risks),
  );
  const suggestions = $derived(extractStringLines(summary?.content?.suggestions));

  async function loadLatest(): Promise<void> {
    loading = true;
    errorMsg = null;
    try {
      const res = await apiRequest<unknown>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/ai/home-summary`,
      );
      summary = unwrapSummaryResponse(res);
    } catch (err) {
      const apiErr = err as ApiError;
      errorMsg = apiErr.message || t("system.error.internal");
    } finally {
      loading = false;
    }
  }

  async function refreshSummary(): Promise<void> {
    busy = true;
    errorMsg = null;
    try {
      const res = await apiRequest<unknown>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/ai/home-summary/refresh`,
        {
          method: "POST",
          csrf: true,
          body: {},
        },
      );
      summary = unwrapSummaryResponse(res);
    } catch (err) {
      const apiErr = err as ApiError;
      errorMsg = apiErr.message || t("system.error.internal");
    } finally {
      busy = false;
    }
  }

  async function previewToTasks(): Promise<void> {
    if (!summary) return;
    busy = true;
    errorMsg = null;
    try {
      const res = await apiRequest<unknown>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/ai/home-summary/to-tasks/preview`,
        {
          method: "POST",
          csrf: true,
          body: {
            summary_uid: summary.summary_uid,
            suggestion_keys: [],
          },
        },
      );
      createdPlanUid = unwrapPreviewPlanUid(res);
      createdPlanKind = "tasks";
    } catch (err) {
      const apiErr = err as ApiError;
      errorMsg = apiErr.message || t("system.error.internal");
    } finally {
      busy = false;
    }
  }

  async function previewToDoc(): Promise<void> {
    if (!summary) return;
    busy = true;
    errorMsg = null;
    try {
      const res = await apiRequest<unknown>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/ai/home-summary/to-doc/preview`,
        {
          method: "POST",
          csrf: true,
          body: {
            summary_uid: summary.summary_uid,
          },
        },
      );
      createdPlanUid = unwrapPreviewPlanUid(res);
      createdPlanKind = "doc";
    } catch (err) {
      const apiErr = err as ApiError;
      errorMsg = apiErr.message || t("system.error.internal");
    } finally {
      busy = false;
    }
  }

  function openPlanDrawer(): void {
    if (!createdPlanUid) return;
    onNavigate(
      `/projects/${encodeURIComponent(projectUid)}?plan=${encodeURIComponent(createdPlanUid)}`,
    );
  }

  $effect(() => {
    void projectUid;
    summary = null;
    createdPlanUid = null;
    createdPlanKind = null;
    showSources = false;
    errorMsg = null;
    void loadLatest();
  });
</script>

<div class="nk-ai-home-card" data-testid="ai-home-summary-card">
  <div class="nk-row nk-ai-home-actions">
    <button
      type="button"
      class="nk-button nk-button-primary"
      disabled={busy || loading}
      data-testid="ai-home-refresh-btn"
      onclick={() => void refreshSummary()}
    >
      {busy ? t("ai.insights.refreshing") : t("ai.insights.home_refresh_btn")}
    </button>
    {#if summary}
      <button
        type="button"
        class="nk-button"
        aria-expanded={showSources}
        data-testid="ai-home-sources-toggle-btn"
        onclick={() => (showSources = !showSources)}
      >
        {t("ai.insights.sources_btn", { count: summary.source_versions.length })}
      </button>
      {#if canWrite}
        <button
          type="button"
          class="nk-button"
          disabled={busy}
          data-testid="ai-home-to-tasks-btn"
          onclick={() => void previewToTasks()}
        >
          {t("ai.insights.home_to_tasks_btn")}
        </button>
        <button
          type="button"
          class="nk-button"
          disabled={busy}
          data-testid="ai-home-to-doc-btn"
          onclick={() => void previewToDoc()}
        >
          {t("ai.insights.home_to_doc_btn")}
        </button>
      {/if}
    {/if}
  </div>

  {#if errorMsg}
    <p class="nk-error" role="alert" data-testid="ai-home-error">{errorMsg}</p>
  {/if}

  {#if createdPlanUid}
    <div class="nk-ai-home-plan-banner" role="status" aria-live="polite" data-testid="ai-home-plan-created">
      <span>
        {createdPlanKind === "doc"
          ? t("ai.insights.plan_doc_created", { planUid: createdPlanUid })
          : t("ai.insights.plan_tasks_created", { planUid: createdPlanUid })}
      </span>
      <button
        type="button"
        class="nk-button"
        data-testid="ai-home-open-plan-btn"
        onclick={openPlanDrawer}
      >
        {t("ai.insights.open_plan_drawer_btn")}
      </button>
    </div>
  {/if}

  {#if loading}
    <p class="nk-muted">{t("system.status.loading")}</p>
  {:else if !summary}
    <p class="nk-muted" data-testid="ai-home-empty">{t("ai.insights.home_empty")}</p>
  {:else}
    <div class="nk-ai-home-body" data-testid="ai-home-content">
      <div class="nk-row nk-ai-home-meta">
        <span class="nk-badge" data-testid="ai-home-generated-at">
          {t("ai.insights.generated_at", { time: formatInsightTimestamp(summary.generated_at_ms) })}
        </span>
        <span class="nk-badge" data-testid="ai-home-scope-badge">
          {t("ai.insights.scoped_project_badge")}
        </span>
        {#if summary.stale_recalculating}
          <span class="nk-badge nk-badge-warn" data-testid="ai-home-stale-badge">
            {t("ai.insights.stale_recalculating_badge")}
          </span>
        {/if}
      </div>

      {#if recentChanges.length > 0}
        <div class="nk-ai-home-group">
          <strong>{t("ai.insights.section_recent_changes")}</strong>
          <ul class="nk-ai-home-list">
            {#each recentChanges as item, idx (`rc:${idx}`)}
              <li>{item}</li>
            {/each}
          </ul>
        </div>
      {/if}

      {#if blockers.length > 0}
        <div class="nk-ai-home-group">
          <strong>{t("ai.insights.section_blockers")}</strong>
          <ul class="nk-ai-home-list">
            {#each blockers as item, idx (`blk:${idx}`)}
              <li>{item}</li>
            {/each}
          </ul>
        </div>
      {/if}

      {#if risks.length > 0}
        <div class="nk-ai-home-group">
          <strong>{t("ai.insights.section_risks")}</strong>
          <ul class="nk-ai-home-list">
            {#each risks as item, idx (`rsk:${idx}`)}
              <li>{item}</li>
            {/each}
          </ul>
        </div>
      {/if}

      {#if suggestions.length > 0}
        <div class="nk-ai-home-group">
          <strong>{t("ai.insights.section_suggestions")}</strong>
          <ul class="nk-ai-home-list">
            {#each suggestions as item, idx (`sug:${idx}`)}
              <li>{item}</li>
            {/each}
          </ul>
        </div>
      {/if}

      {#if summary.omissions.length > 0}
        <div class="nk-ai-home-group" data-testid="ai-home-omissions">
          <strong>{t("ai.insights.omissions_label")}</strong>
          <ul class="nk-ai-home-list">
            {#each summary.omissions as om, idx (`om:${idx}`)}
              <li class="nk-muted">{om}</li>
            {/each}
          </ul>
        </div>
      {/if}

      {#if summary.unconfirmed_inferences.length > 0}
        <div class="nk-ai-home-group" data-testid="ai-home-inferences">
          <span class="nk-badge nk-badge-warn">{t("ai.insights.unconfirmed_badge")}</span>
          <ul class="nk-ai-home-list">
            {#each summary.unconfirmed_inferences as inf, idx (`inf:${idx}`)}
              <li class="nk-muted">{inf}</li>
            {/each}
          </ul>
        </div>
      {/if}

      {#if showSources}
        <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
        <div
          class="nk-ai-home-table-wrap"
          role="region"
          aria-label={t("ai.insights.sources_region")}
          tabindex="0"
          data-testid="ai-home-sources-panel"
        >
          <table class="nk-ai-home-table">
            <thead>
              <tr>
                <th>{t("ai.insights.col_kind")}</th>
                <th>{t("ai.insights.col_title")}</th>
                <th>{t("ai.insights.col_version")}</th>
              </tr>
            </thead>
            <tbody>
              {#each summary.source_versions as src, idx (`${src.resource_kind}:${src.resource_uid}:${idx}`)}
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
</div>

<style>
  .nk-ai-home-card {
    display: flex;
    flex-direction: column;
    gap: 0.55rem;
  }
  .nk-ai-home-actions,
  .nk-ai-home-meta {
    gap: 0.45rem;
    flex-wrap: wrap;
    align-items: center;
  }
  .nk-ai-home-plan-banner {
    display: flex;
    align-items: center;
    justify-content: space-between;
    flex-wrap: wrap;
    gap: 0.5rem;
    padding: 0.45rem 0.65rem;
    border-radius: 0.375rem;
    background: #ecfdf5;
    color: #065f46;
    font-size: 0.84rem;
  }
  .nk-ai-home-body {
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
  }
  .nk-ai-home-group {
    font-size: 0.86rem;
  }
  .nk-ai-home-list {
    margin: 0.25rem 0 0 1.1rem;
    padding: 0;
  }
  .nk-badge {
    display: inline-flex;
    align-items: center;
    padding: 0.15rem 0.5rem;
    border-radius: 999px;
    font-size: 0.76rem;
    font-weight: 600;
    background: #e2e8f0;
    color: #1e293b;
  }
  .nk-badge-warn {
    background: #fef3c7;
    color: #92400e;
  }
  .nk-ai-home-table-wrap {
    overflow-x: auto;
    max-width: 100%;
    border: 1px solid var(--nk-border, #e2e8f0);
    border-radius: 0.375rem;
  }
  .nk-ai-home-table {
    width: 100%;
    border-collapse: collapse;
    font-size: 0.8rem;
  }
  .nk-ai-home-table th,
  .nk-ai-home-table td {
    text-align: left;
    padding: 0.35rem 0.5rem;
    border-bottom: 1px solid var(--nk-border, #e2e8f0);
  }
</style>

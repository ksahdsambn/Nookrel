<script lang="ts">
  import { onMount, type Component } from "svelte";
  import { apiRequest, type ApiError } from "../api/client";
  import ViewStateBanner from "../ui/ViewStateBanner.svelte";

  type Translator = (id: string, params?: Record<string, string | number | Date>) => string;

  interface ProjectProgressRow {
    project_uid: string;
    name: string;
    timezone: string;
    owner_username: string | null;
    health_status: string;
    auto_risk_reasons: string[];
    manual_progress: number | null;
    manual_progress_note: string;
    total_top_tasks: number;
    done_top_tasks: number;
    open_task_count: number;
    completion_percent: number | null;
    overdue_count: number;
    due_soon_count: number;
    blocked_count: number;
    completed_this_week_count: number;
    subtask_total: number;
    subtask_done: number;
  }

  interface MilestoneRow {
    milestone_uid: string;
    title: string;
    due_date: string | null;
    status: string;
    total_tasks: number;
    done_tasks: number;
  }

  interface WorkloadRow {
    assignee_uid: string;
    display_name: string;
    open_count: number;
    overdue_count: number;
    done_count: number;
  }

  interface DrilldownRow {
    task_uid: string;
    project_uid: string;
    project_name: string;
    title: string;
    status: string;
    assignee_display_name: string | null;
    due_date: string | null;
    overdue: boolean;
    due_soon: boolean;
  }

  interface ProgressReportData {
    scope: "global" | "project";
    computed_at_ms: number;
    stats_timezone: string;
    due_soon_days: number;
    total_top_tasks: number;
    done_top_tasks: number;
    open_task_count: number;
    completion_percent: number | null;
    overdue_count: number;
    due_soon_count: number;
    blocked_count: number;
    completed_this_week_count: number;
    subtask_total: number;
    subtask_done: number;
    projects: ProjectProgressRow[];
    milestones: MilestoneRow[];
    workload: WorkloadRow[];
    drilldown_tasks: DrilldownRow[];
  }

  let {
    t,
    projectUid = null,
    canEditMeta = false,
    onNavigate,
  }: {
    t: Translator;
    projectUid?: string | null;
    canEditMeta?: boolean;
    onNavigate: (path: string) => void;
  } = $props();

  let report = $state<ProgressReportData | null>(null);
  let loading = $state(true);
  let busy = $state(false);
  let errorMsg = $state<string | null>(null);
  let infoMsg = $state<string | null>(null);
  let aiInsightsOpen = $state(false);
  let AiInsightsComp = $state<Component<any> | null>(null);

  function toggleAiInsights(): void {
    aiInsightsOpen = !aiInsightsOpen;
    if (aiInsightsOpen && !AiInsightsComp) {
      void import("../ai/AiProgressInsightsPanel.svelte")
        .then((m) => {
          AiInsightsComp = m.default;
        })
        .catch(() => {});
    }
  }

  // Filters
  let dueSoonDays = $state(7);
  let filterStatus = $state("");
  let filterHealth = $state("");
  let filterTimezone = $state("");

  // Manual meta editor (project scope, project_admin only)
  let editHealth = $state("normal");
  let editManualPct = $state("");
  let editManualNote = $state("");

  function formatErr(err: unknown): string {
    if (err && typeof err === "object" && "message_id" in err) {
      return t((err as ApiError).message_id);
    }
    return t("system.error.internal");
  }

  function formatPct(pct: number | null): string {
    if (pct === null) return t("progress.metric.no_tasks");
    return `${pct}%`;
  }

  async function loadReport(): Promise<void> {
    loading = true;
    errorMsg = null;
    try {
      const params = new URLSearchParams();
      params.set("due_soon_days", String(dueSoonDays));
      if (filterStatus) params.set("status", filterStatus);
      if (filterHealth) params.set("health_status", filterHealth);
      if (filterTimezone) params.set("timezone", filterTimezone);
      const base = projectUid
        ? `/api/v1/projects/${encodeURIComponent(projectUid)}/progress`
        : "/api/v1/progress";
      const data = await apiRequest<ProgressReportData>(`${base}?${params.toString()}`);
      report = data;
      if (projectUid && data.projects.length > 0) {
        const p = data.projects[0]!;
        editHealth = p.health_status;
        editManualPct = p.manual_progress !== null ? String(p.manual_progress) : "";
        editManualNote = p.manual_progress_note;
      }
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      loading = false;
    }
  }

  async function saveProjectMeta(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    if (!projectUid) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      const rawPct = String(editManualPct ?? "").trim();
      const parsedPct = rawPct === "" ? null : Number(rawPct);
      await apiRequest(`/api/v1/projects/${encodeURIComponent(projectUid)}/progress/meta`, {
        method: "POST",
        csrf: true,
        body: {
          health_status: editHealth,
          manual_progress: parsedPct,
          manual_progress_note: editManualNote.trim(),
        },
      });
      await loadReport();
      infoMsg = t("task.item.saved");
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      busy = false;
    }
  }

  onMount(() => {
    void loadReport();
  });
</script>

{#if loading}
  <ViewStateBanner {t} state="loading" />
{:else if !report}
  <ViewStateBanner {t} state="error" detail={errorMsg} onRetry={() => void loadReport()} />
{:else}
  <section data-testid="progress-view">
    {#if errorMsg}
      <div class="nk-alert-error" role="alert">{errorMsg}</div>
    {/if}
    {#if infoMsg}
      <div class="nk-alert-success" role="status" data-testid="progress-info">{infoMsg}</div>
    {/if}

    {#if projectUid}
      <div class="nk-row" style="margin-bottom: 0.75rem; flex-wrap: wrap; gap: 0.5rem;">
        <button
          type="button"
          class="nk-button nk-button-primary"
          aria-expanded={aiInsightsOpen}
          data-testid="progress-ai-insights-open-btn"
          onclick={toggleAiInsights}
        >
          {t("ai.insights.progress_open_btn")}
        </button>
      </div>
      {#if aiInsightsOpen}
        {#if AiInsightsComp}
          <AiInsightsComp
            {t}
            {projectUid}
            {onNavigate}
            onClose={() => (aiInsightsOpen = false)}
          />
        {:else}
          <section class="nk-card" data-testid="ai-progress-insights-panel">
            <p class="nk-muted">{t("system.status.loading")}</p>
          </section>
        {/if}
      {/if}
    {/if}

    <div class="nk-card">
      <div class="nk-row" style="margin-bottom: 0.75rem;" data-testid="progress-filters">
        <label class="nk-row">
          <span>{t("progress.filter.window")}</span>
          <input
            class="nk-input"
            style="max-width: 5rem;"
            type="number"
            min="1"
            max="365"
            data-testid="progress-window-input"
            bind:value={dueSoonDays}
            onchange={() => void loadReport()}
          />
        </label>
        <select
          class="nk-input"
          style="max-width: 9rem;"
          aria-label={t("task.status.todo")}
          data-testid="progress-status-filter"
          bind:value={filterStatus}
          onchange={() => void loadReport()}
        >
          <option value="">{t("task.list.all")}</option>
          <option value="todo">{t("task.status.todo")}</option>
          <option value="in_progress">{t("task.status.in_progress")}</option>
          <option value="blocked">{t("task.status.blocked")}</option>
          <option value="done">{t("task.status.done")}</option>
        </select>
        {#if !projectUid}
          <select
            class="nk-input"
            style="max-width: 9rem;"
            aria-label={t("progress.health.label")}
            data-testid="progress-health-filter"
            bind:value={filterHealth}
            onchange={() => void loadReport()}
          >
            <option value="">{t("progress.health.label")}</option>
            <option value="normal">{t("progress.health.normal")}</option>
            <option value="at_risk">{t("progress.health.at_risk")}</option>
            <option value="blocked">{t("progress.health.blocked")}</option>
            <option value="completed">{t("progress.health.completed")}</option>
          </select>
        {/if}
        <span class="nk-muted" data-testid="progress-tz-meta">{report.stats_timezone}</span>
      </div>

      <div class="nk-row" data-testid="progress-summary-cards">
        <div class="nk-badge" data-testid="metric-completion">
          {t("progress.metric.completion")}: {formatPct(report.completion_percent)} ({report.done_top_tasks}/{report.total_top_tasks})
        </div>
        <div class="nk-badge" data-testid="metric-open">
          {t("progress.metric.open")}: {report.open_task_count}
        </div>
        <div class="nk-badge" data-testid="metric-overdue">
          {t("progress.metric.overdue")}: {report.overdue_count}
        </div>
        <div class="nk-badge" data-testid="metric-due-soon">
          {t("progress.metric.due_soon")}: {report.due_soon_count}
        </div>
        <div class="nk-badge" data-testid="metric-week-done">
          {t("progress.metric.week_done")}: {report.completed_this_week_count}
        </div>
        <div class="nk-badge" data-testid="metric-subtasks">
          {t("progress.metric.subtasks")}: {report.subtask_done}/{report.subtask_total}
        </div>
      </div>
    </div>

    {#if projectUid && canEditMeta}
      <form class="nk-card" onsubmit={saveProjectMeta} data-testid="progress-meta-form">
        <div class="nk-row">
          <select class="nk-input" style="max-width: 10rem;" aria-label={t("progress.health.label")} data-testid="meta-health-select" bind:value={editHealth}>
            <option value="normal">{t("progress.health.normal")}</option>
            <option value="at_risk">{t("progress.health.at_risk")}</option>
            <option value="blocked">{t("progress.health.blocked")}</option>
            <option value="completed">{t("progress.health.completed")}</option>
          </select>
          <input
            class="nk-input"
            style="max-width: 7rem;"
            type="number"
            min="0"
            max="100"
            aria-label={t("progress.metric.manual")}
            placeholder={t("progress.metric.manual")}
            data-testid="meta-manual-pct"
            bind:value={editManualPct}
          />
          <input
            class="nk-input"
            style="max-width: 16rem;"
            type="text"
            aria-label={t("task.item.description")}
            placeholder={t("task.item.description")}
            data-testid="meta-manual-note"
            bind:value={editManualNote}
          />
          <button type="submit" class="nk-button nk-button-primary" disabled={busy} data-testid="meta-save-btn">
            {t("task.item.save")}
          </button>
        </div>
      </form>
    {/if}

    <div class="nk-card" data-testid="progress-projects-list">
      <h2>{t("app.nav.projects")}</h2>
      <ul class="nk-list">
        {#each report.projects as proj (proj.project_uid)}
          <li class="nk-list-item" data-testid={`progress-proj-${proj.project_uid}`}>
            <div>
              <button
                type="button"
                class="nk-link-btn"
                onclick={() => onNavigate(`/projects/${proj.project_uid}/progress`)}
              >
                <strong>{proj.name}</strong>
              </button>
              <div class="nk-row nk-muted">
                <span>{t(`progress.health.${proj.health_status}`)}</span>
                <span>{t("progress.metric.completion")}: {formatPct(proj.completion_percent)}</span>
                <span>{t("progress.metric.open")}: {proj.open_task_count}</span>
                {#if proj.manual_progress !== null}
                  <span data-testid={`manual-pct-${proj.project_uid}`}>
                    {t("progress.metric.manual")}: {proj.manual_progress}% {proj.manual_progress_note}
                  </span>
                {/if}
              </div>
            </div>
          </li>
        {/each}
      </ul>
    </div>

    {#if report.workload.length > 0}
      <div class="nk-card" data-testid="progress-workload">
        <h2>{t("progress.section.workload")}</h2>
        <ul class="nk-list">
          {#each report.workload as w (w.assignee_uid)}
            <li class="nk-list-item">
              <span>{w.display_name}</span>
              <span class="nk-muted">
                {t("progress.metric.open")}: {w.open_count} | {t("progress.metric.overdue")}: {w.overdue_count} | {t("task.status.done")}: {w.done_count}
              </span>
            </li>
          {/each}
        </ul>
      </div>
    {/if}

    {#if report.drilldown_tasks.length > 0}
      <div class="nk-card" data-testid="progress-drilldown">
        <h2>{t("progress.section.drilldown")}</h2>
        <ul class="nk-list">
          {#each report.drilldown_tasks as tk (tk.task_uid)}
            <li class="nk-list-item">
              <button
                type="button"
                class="nk-link-btn"
                onclick={() => onNavigate(`/projects/${tk.project_uid}/tasks`)}
              >
                {tk.title}
              </button>
              <span class="nk-muted">
                {tk.project_name} · {t(`task.status.${tk.status}`)}
                {#if tk.due_date} · {tk.due_date}{/if}
              </span>
            </li>
          {/each}
        </ul>
      </div>
    {/if}
  </section>
{/if}

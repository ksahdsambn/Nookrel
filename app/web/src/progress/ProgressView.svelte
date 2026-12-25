<script lang="ts">
  import { onMount } from "svelte";
  import { apiRequest } from "../api/client";
  import type { ApiError, Translator } from "../contracts/types";
  import Icon from "../ui/Icon.svelte";
  import { liquidGlass, spotlight } from "../ui/liquidGlass";
  import ViewStateBanner from "../ui/ViewStateBanner.svelte";

  type AiInsightsComponent = typeof import("../ai/AiProgressInsightsPanel.svelte").default;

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
  let AiInsightsComp = $state<AiInsightsComponent | null>(null);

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

  function pctValue(pct: number | null): number {
    if (pct === null || !Number.isFinite(pct)) return 0;
    return Math.max(0, Math.min(100, pct));
  }

  function healthChipClass(status: string): string {
    if (status === "at_risk") return "nk-chip-warning";
    if (status === "blocked") return "nk-chip-danger";
    if (status === "completed") return "nk-chip-success";
    return "nk-chip-info";
  }

  function statusChipClass(status: string): string {
    if (status === "blocked") return "nk-chip-danger";
    if (status === "done") return "nk-chip-success";
    if (status === "in_progress") return "nk-chip-info";
    return "nk-chip-neutral";
  }

  function subtaskPct(done: number, total: number): number {
    if (!total || total <= 0) return 0;
    return Math.max(0, Math.min(100, Math.round((done / total) * 100)));
  }

  function workloadPct(done: number, open: number): number {
    const total = done + open;
    if (!total || total <= 0) return 0;
    return Math.max(0, Math.min(100, Math.round((done / total) * 100)));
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
  <section class="nk-progress-view" data-testid="progress-view">
    {#if errorMsg}
      <div class="nk-alert-error" role="alert">{errorMsg}</div>
    {/if}
    {#if infoMsg}
      <div class="nk-alert-success" role="status" data-testid="progress-info">{infoMsg}</div>
    {/if}

    {#if projectUid}
      <div class="nk-progress-action-bar">
        <button
          type="button"
          class="nk-button liquid-glass-ai nk-progress-ai-btn"
          aria-expanded={aiInsightsOpen}
          data-testid="progress-ai-insights-open-btn"
          onclick={toggleAiInsights}
        >
          <Icon name="sparkles" size={16} />
          <span>{t("ai.insights.progress_open_btn")}</span>
        </button>
      </div>
      {#if aiInsightsOpen}
        {#if AiInsightsComp}
          <div class="nk-materialize">
            <AiInsightsComp
              {t}
              {projectUid}
              {onNavigate}
              onClose={() => (aiInsightsOpen = false)}
            />
          </div>
        {:else}
          <section class="liquid-glass nk-progress-panel nk-materialize" use:liquidGlass data-testid="ai-progress-insights-panel">
            <p class="nk-muted" style="margin: 0;">{t("system.status.loading")}</p>
          </section>
        {/if}
      {/if}
    {/if}

    <div class="liquid-glass nk-progress-panel nk-materialize" use:liquidGlass>
      <div class="nk-progress-filters" data-testid="progress-filters">
        <span class="nk-progress-filter-lead" aria-hidden="true">
          <Icon name="filter" size={15} />
        </span>
        <label class="nk-progress-filter-field">
          <span class="nk-muted">{t("progress.filter.window")}</span>
          <input
            class="nk-input nk-progress-input-num"
            type="number"
            min="1"
            max="365"
            data-testid="progress-window-input"
            bind:value={dueSoonDays}
            onchange={() => void loadReport()}
          />
        </label>
        <select
          class="nk-input nk-progress-select"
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
            class="nk-input nk-progress-select"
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
        <span class="liquid-glass-chip nk-progress-tz-chip" data-testid="progress-tz-meta">
          <Icon name="clock" size={13} />
          <span>{report.stats_timezone}</span>
        </span>
      </div>
    </div>

    <div class="nk-progress-kpi-grid" data-testid="progress-summary-cards">
      <div
        class="liquid-glass liquid-glass--hover nk-spotlight nk-stagger nk-progress-kpi nk-progress-kpi--primary"
        style="--stagger-i: 0;"
        use:liquidGlass
        use:spotlight
        data-testid="metric-completion"
      >
        <div class="nk-progress-kpi-top">
          <span class="nk-progress-kpi-label">{t("progress.metric.completion")}</span>
          <span class="nk-kpi-icon nk-kpi-icon--accent" aria-hidden="true">
            <Icon name="progress" size={15} />
          </span>
        </div>
        <div class="nk-progress-kpi-value">{formatPct(report.completion_percent)}</div>
        <div class="nk-progress-kpi-sub">({report.done_top_tasks}/{report.total_top_tasks})</div>
        <div class="nk-progress-track nk-progress-kpi-bar" aria-hidden="true">
          <div class="nk-progress-fill" style={`width: ${pctValue(report.completion_percent)}%;`}></div>
        </div>
      </div>

      <div
        class="liquid-glass liquid-glass--hover nk-spotlight nk-stagger nk-progress-kpi"
        style="--stagger-i: 1;"
        use:spotlight
        data-testid="metric-open"
      >
        <div class="nk-progress-kpi-top">
          <span class="nk-progress-kpi-label">{t("progress.metric.open")}</span>
          <span class="nk-kpi-icon nk-kpi-icon--info" aria-hidden="true">
            <Icon name="check-square" size={15} />
          </span>
        </div>
        <div class="nk-progress-kpi-value">{report.open_task_count}</div>
      </div>

      <div
        class={`liquid-glass liquid-glass--hover nk-spotlight nk-stagger nk-progress-kpi ${report.overdue_count > 0 ? "nk-progress-kpi--danger" : ""}`}
        style="--stagger-i: 2;"
        use:spotlight
        data-testid="metric-overdue"
      >
        <div class="nk-progress-kpi-top">
          <span class="nk-progress-kpi-label">{t("progress.metric.overdue")}</span>
          <span class="nk-kpi-icon nk-kpi-icon--danger" aria-hidden="true">
            <Icon name="alert" size={15} />
          </span>
        </div>
        <div class="nk-progress-kpi-value">{report.overdue_count}</div>
      </div>

      <div
        class={`liquid-glass liquid-glass--hover nk-spotlight nk-stagger nk-progress-kpi ${report.due_soon_count > 0 ? "nk-progress-kpi--warning" : ""}`}
        style="--stagger-i: 3;"
        use:spotlight
        data-testid="metric-due-soon"
      >
        <div class="nk-progress-kpi-top">
          <span class="nk-progress-kpi-label">{t("progress.metric.due_soon")}</span>
          <span class="nk-kpi-icon nk-kpi-icon--warning" aria-hidden="true">
            <Icon name="clock" size={15} />
          </span>
        </div>
        <div class="nk-progress-kpi-value">{report.due_soon_count}</div>
      </div>

      <div
        class="liquid-glass liquid-glass--hover nk-spotlight nk-stagger nk-progress-kpi nk-progress-kpi--success"
        style="--stagger-i: 4;"
        use:spotlight
        data-testid="metric-week-done"
      >
        <div class="nk-progress-kpi-top">
          <span class="nk-progress-kpi-label">{t("progress.metric.week_done")}</span>
          <span class="nk-kpi-icon nk-kpi-icon--success" aria-hidden="true">
            <Icon name="check" size={15} />
          </span>
        </div>
        <div class="nk-progress-kpi-value">{report.completed_this_week_count}</div>
      </div>

      <div
        class="liquid-glass liquid-glass--hover nk-spotlight nk-stagger nk-progress-kpi"
        style="--stagger-i: 5;"
        use:spotlight
        data-testid="metric-subtasks"
      >
        <div class="nk-progress-kpi-top">
          <span class="nk-progress-kpi-label">{t("progress.metric.subtasks")}</span>
          <span class="nk-kpi-icon nk-kpi-icon--neutral" aria-hidden="true">
            <Icon name="layers" size={15} />
          </span>
        </div>
        <div class="nk-progress-kpi-value">{report.subtask_done}/{report.subtask_total}</div>
        <div class="nk-progress-track nk-progress-kpi-bar" aria-hidden="true">
          <div
            class="nk-progress-fill"
            style={`width: ${subtaskPct(report.subtask_done, report.subtask_total)}%;`}
          ></div>
        </div>
      </div>
    </div>

    {#if projectUid && canEditMeta}
      <form
        class="liquid-glass nk-progress-panel nk-materialize"
        use:liquidGlass
        onsubmit={saveProjectMeta}
        data-testid="progress-meta-form"
      >
        <div class="nk-progress-meta-row">
          <select
            class="nk-input nk-progress-select"
            aria-label={t("progress.health.label")}
            data-testid="meta-health-select"
            bind:value={editHealth}
          >
            <option value="normal">{t("progress.health.normal")}</option>
            <option value="at_risk">{t("progress.health.at_risk")}</option>
            <option value="blocked">{t("progress.health.blocked")}</option>
            <option value="completed">{t("progress.health.completed")}</option>
          </select>
          <input
            class="nk-input nk-progress-input-num"
            type="number"
            min="0"
            max="100"
            aria-label={t("progress.metric.manual")}
            placeholder={t("progress.metric.manual")}
            data-testid="meta-manual-pct"
            bind:value={editManualPct}
          />
          <input
            class="nk-input nk-progress-input-note"
            type="text"
            aria-label={t("task.item.description")}
            placeholder={t("task.item.description")}
            data-testid="meta-manual-note"
            bind:value={editManualNote}
          />
          <button
            type="submit"
            class="nk-button liquid-glass-primary"
            disabled={busy}
            data-testid="meta-save-btn"
          >
            <Icon name="check" size={15} />
            <span>{t("task.item.save")}</span>
          </button>
        </div>
      </form>
    {/if}

    <div
      class="liquid-glass nk-progress-panel nk-stagger"
      style="--stagger-i: 2;"
      use:liquidGlass
      data-testid="progress-projects-list"
    >
      <div class="nk-progress-panel-head">
        <Icon name="projects" size={17} />
        <h2>{t("app.nav.projects")}</h2>
        <span class="liquid-glass-chip nk-tabular">{report.projects.length}</span>
      </div>
      <div class="nk-progress-list">
        {#each report.projects as proj (proj.project_uid)}
          <div class="nk-progress-proj-row" data-testid={`progress-proj-${proj.project_uid}`}>
            <div class="nk-progress-proj-main">
              <div class="nk-progress-proj-title-row">
                <button
                  type="button"
                  class="nk-link-btn nk-progress-proj-link"
                  onclick={() => onNavigate(`/projects/${proj.project_uid}/progress`)}
                >
                  <strong>{proj.name}</strong>
                </button>
                <span class={`liquid-glass-chip nk-status-chip ${healthChipClass(proj.health_status)}`}>
                  {t(`progress.health.${proj.health_status}`)}
                </span>
              </div>
              <div class="nk-progress-proj-meta nk-tabular">
                <span>{t("progress.metric.completion")}: {formatPct(proj.completion_percent)}</span>
                <span>{t("progress.metric.open")}: {proj.open_task_count}</span>
                {#if proj.overdue_count > 0}
                  <span class="nk-text-danger">{t("progress.metric.overdue")}: {proj.overdue_count}</span>
                {/if}
                {#if proj.manual_progress !== null}
                  <span
                    class="liquid-glass-chip nk-manual-chip"
                    data-testid={`manual-pct-${proj.project_uid}`}
                  >
                    {t("progress.metric.manual")}: {proj.manual_progress}% {proj.manual_progress_note}
                  </span>
                {/if}
              </div>
            </div>
            <div class="nk-progress-proj-meter">
              <div class="nk-progress-track" aria-hidden="true">
                <div
                  class="nk-progress-fill"
                  style={`width: ${pctValue(proj.completion_percent)}%;`}
                ></div>
              </div>
              <span class="nk-progress-proj-pct nk-tabular">{formatPct(proj.completion_percent)}</span>
            </div>
          </div>
        {/each}
      </div>
    </div>

    {#if report.workload.length > 0}
      <div
        class="liquid-glass nk-progress-panel nk-stagger"
        style="--stagger-i: 3;"
        use:liquidGlass
        data-testid="progress-workload"
      >
        <div class="nk-progress-panel-head">
          <Icon name="user" size={17} />
          <h2>{t("progress.section.workload")}</h2>
          <span class="liquid-glass-chip nk-tabular">{report.workload.length}</span>
        </div>
        <div class="nk-glass-table-wrap">
          <table class="nk-glass-table">
            <thead>
              <tr>
                <th>{t("activity.filter.actor")}</th>
                <th class="nk-num-col">{t("progress.metric.open")}</th>
                <th class="nk-num-col">{t("progress.metric.overdue")}</th>
                <th class="nk-num-col">{t("task.status.done")}</th>
                <th class="nk-meter-col" aria-hidden="true"></th>
              </tr>
            </thead>
            <tbody>
              {#each report.workload as w (w.assignee_uid)}
                <tr>
                  <td class="nk-strong-cell">{w.display_name}</td>
                  <td class="nk-num-col nk-tabular">{w.open_count}</td>
                  <td class={`nk-num-col nk-tabular ${w.overdue_count > 0 ? "nk-text-danger" : "nk-muted"}`}>
                    {w.overdue_count}
                  </td>
                  <td class="nk-num-col nk-tabular nk-text-success">{w.done_count}</td>
                  <td class="nk-meter-col">
                    <div class="nk-progress-track" aria-hidden="true">
                      <div
                        class="nk-progress-fill"
                        style={`width: ${workloadPct(w.done_count, w.open_count)}%;`}
                      ></div>
                    </div>
                  </td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      </div>
    {/if}

    {#if report.drilldown_tasks.length > 0}
      <div
        class="liquid-glass nk-progress-panel nk-stagger"
        style="--stagger-i: 4;"
        use:liquidGlass
        data-testid="progress-drilldown"
      >
        <div class="nk-progress-panel-head">
          <Icon name="check-square" size={17} />
          <h2>{t("progress.section.drilldown")}</h2>
          <span class="liquid-glass-chip nk-tabular">{report.drilldown_tasks.length}</span>
        </div>
        <div class="nk-glass-table-wrap">
          <table class="nk-glass-table">
            <thead>
              <tr>
                <th>{t("project.nav.tasks")}</th>
                <th>{t("app.nav.projects")}</th>
                <th>{t("progress.health.label")}</th>
                <th class="nk-num-col">{t("task.item.due_date")}</th>
              </tr>
            </thead>
            <tbody>
              {#each report.drilldown_tasks as tk (tk.task_uid)}
                <tr>
                  <td>
                    <button
                      type="button"
                      class="nk-link-btn nk-drill-link"
                      onclick={() => onNavigate(`/projects/${tk.project_uid}/tasks`)}
                    >
                      <span>{tk.title}</span>
                      <Icon name="chevron-right" size={14} />
                    </button>
                  </td>
                  <td class="nk-muted">{tk.project_name}</td>
                  <td>
                    <div class="nk-chip-group">
                      <span class={`liquid-glass-chip nk-status-chip ${statusChipClass(tk.status)}`}>
                        {t(`task.status.${tk.status}`)}
                      </span>
                      {#if tk.overdue}
                        <span class="liquid-glass-chip nk-status-chip nk-chip-danger">
                          {t("progress.metric.overdue")}
                        </span>
                      {:else if tk.due_soon}
                        <span class="liquid-glass-chip nk-status-chip nk-chip-warning">
                          {t("progress.metric.due_soon")}
                        </span>
                      {/if}
                    </div>
                  </td>
                  <td class="nk-num-col nk-tabular nk-muted">{tk.due_date ?? "—"}</td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      </div>
    {/if}
  </section>
{/if}

<style>
  .nk-progress-view {
    display: flex;
    flex-direction: column;
    gap: 1rem;
    min-width: 0;
  }

  .nk-progress-action-bar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.5rem;
  }

  .nk-progress-ai-btn {
    display: inline-flex;
    align-items: center;
    gap: 0.4rem;
    font-weight: 600;
  }

  .nk-progress-panel {
    border-radius: 1.25rem;
    padding: 1.15rem 1.25rem;
    min-width: 0;
    max-width: 100%;
  }

  .nk-progress-panel-head {
    display: flex;
    align-items: center;
    gap: 0.5rem;
    margin-bottom: 0.85rem;
    color: var(--nk-text);
  }

  .nk-progress-panel-head h2 {
    margin: 0;
    font-size: 1rem;
    font-weight: 650;
    letter-spacing: -0.01em;
  }

  .nk-progress-filters {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.65rem;
  }

  .nk-progress-filter-lead {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    color: var(--nk-text-muted);
    padding: 0 0.15rem;
  }

  .nk-progress-filter-field {
    display: inline-flex;
    align-items: center;
    gap: 0.45rem;
    font-size: 0.86rem;
    font-weight: 500;
  }

  .nk-progress-input-num {
    width: 5rem;
    font-variant-numeric: tabular-nums;
  }

  .nk-progress-select {
    width: auto;
    min-width: 8.5rem;
    max-width: 100%;
  }

  .nk-progress-input-note {
    flex: 1 1 12rem;
    min-width: 0;
  }

  .nk-progress-tz-chip {
    display: inline-flex;
    align-items: center;
    gap: 0.3rem;
    margin-left: auto;
    font-size: 0.8rem;
    color: var(--nk-text-muted);
    padding: 0.25rem 0.65rem;
    border-radius: 999px;
  }

  .nk-progress-meta-row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.6rem;
  }

  .nk-progress-kpi-grid {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: 0.85rem;
  }

  .nk-progress-kpi {
    border-radius: 1.15rem;
    padding: 1rem 1.05rem;
    display: flex;
    flex-direction: column;
    gap: 0.35rem;
    min-width: 0;
    position: relative;
  }

  .nk-progress-kpi--primary {
    grid-column: span 1;
  }

  .nk-progress-kpi--danger {
    box-shadow: inset 0 0 0 1px rgba(248, 113, 113, 0.28);
  }

  .nk-progress-kpi--warning {
    box-shadow: inset 0 0 0 1px rgba(251, 191, 36, 0.28);
  }

  .nk-progress-kpi--success {
    box-shadow: inset 0 0 0 1px rgba(45, 212, 191, 0.22);
  }

  .nk-progress-kpi-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.4rem;
  }

  .nk-progress-kpi-label {
    font-size: 0.8rem;
    font-weight: 500;
    color: var(--nk-text-muted);
    overflow-wrap: anywhere;
  }

  .nk-kpi-icon {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 1.7rem;
    height: 1.7rem;
    border-radius: 0.55rem;
    flex-shrink: 0;
  }

  .nk-kpi-icon--accent {
    background: rgba(56, 189, 248, 0.16);
    color: #0284c7;
  }

  .nk-kpi-icon--info {
    background: rgba(129, 140, 248, 0.16);
    color: #4f46e5;
  }

  .nk-kpi-icon--danger {
    background: rgba(248, 113, 113, 0.16);
    color: #dc2626;
  }

  .nk-kpi-icon--warning {
    background: rgba(251, 191, 36, 0.18);
    color: #b45309;
  }

  .nk-kpi-icon--success {
    background: rgba(45, 212, 191, 0.16);
    color: #0f766e;
  }

  .nk-kpi-icon--neutral {
    background: rgba(148, 163, 184, 0.16);
    color: var(--nk-text-muted);
  }

  :global(html[data-theme="dark"]) .nk-kpi-icon--accent {
    color: #7dd3fc;
  }
  :global(html[data-theme="dark"]) .nk-kpi-icon--info {
    color: #a5b4fc;
  }
  :global(html[data-theme="dark"]) .nk-kpi-icon--danger {
    color: #fca5a5;
  }
  :global(html[data-theme="dark"]) .nk-kpi-icon--warning {
    color: #fcd34d;
  }
  :global(html[data-theme="dark"]) .nk-kpi-icon--success {
    color: #5eead4;
  }

  .nk-progress-kpi-value {
    font-size: 1.55rem;
    font-weight: 700;
    letter-spacing: -0.025em;
    line-height: 1.15;
    font-variant-numeric: tabular-nums;
    color: var(--nk-text);
  }

  .nk-progress-kpi-sub {
    font-size: 0.78rem;
    color: var(--nk-text-muted);
    font-variant-numeric: tabular-nums;
  }

  .nk-progress-kpi-bar {
    margin-top: 0.25rem;
    height: 0.35rem;
  }

  .nk-progress-list {
    display: flex;
    flex-direction: column;
  }

  .nk-progress-proj-row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 0.75rem 1.25rem;
    padding: 0.85rem 0.6rem;
    border-radius: 0.75rem;
    transition: background-color 160ms ease;
  }

  .nk-progress-proj-row + .nk-progress-proj-row {
    border-top: 1px solid rgba(148, 163, 184, 0.14);
    border-top-left-radius: 0;
    border-top-right-radius: 0;
  }

  .nk-progress-proj-row:hover {
    background: rgba(148, 163, 184, 0.08);
  }

  .nk-progress-proj-main {
    display: flex;
    flex-direction: column;
    gap: 0.35rem;
    min-width: 0;
    flex: 1 1 16rem;
  }

  .nk-progress-proj-title-row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.5rem;
  }

  .nk-progress-proj-link {
    background: transparent;
    border: none;
    padding: 0;
    cursor: pointer;
    color: var(--nk-text);
    font: inherit;
    text-align: left;
  }

  .nk-progress-proj-link:hover strong {
    text-decoration: underline;
    text-underline-offset: 3px;
  }

  .nk-progress-proj-meta {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.5rem 0.9rem;
    font-size: 0.83rem;
    color: var(--nk-text-muted);
  }

  .nk-progress-proj-meter {
    display: flex;
    align-items: center;
    gap: 0.65rem;
    min-width: 10rem;
    flex: 0 1 14rem;
  }

  .nk-progress-proj-meter .nk-progress-track {
    flex: 1 1 auto;
    height: 0.42rem;
  }

  .nk-progress-proj-pct {
    font-size: 0.85rem;
    font-weight: 600;
    color: var(--nk-text);
    min-width: 2.8rem;
    text-align: right;
  }

  .nk-glass-table-wrap {
    width: 100%;
    overflow-x: auto;
    -webkit-overflow-scrolling: touch;
  }

  .nk-glass-table {
    width: 100%;
    border-collapse: collapse;
    font-size: 0.9rem;
    min-width: 26rem;
  }

  .nk-glass-table th {
    text-align: left;
    font-size: 0.78rem;
    font-weight: 600;
    text-transform: uppercase;
    letter-spacing: 0.04em;
    color: var(--nk-text-muted);
    padding: 0.55rem 0.65rem;
    border-bottom: 1px solid rgba(148, 163, 184, 0.2);
    white-space: nowrap;
  }

  .nk-glass-table td {
    padding: 0.7rem 0.65rem;
    border-bottom: 1px solid rgba(148, 163, 184, 0.12);
    vertical-align: middle;
  }

  .nk-glass-table tbody tr {
    background: transparent;
    transition: background-color 150ms ease;
  }

  .nk-glass-table tbody tr:last-child td {
    border-bottom: none;
  }

  .nk-glass-table tbody tr:hover {
    background: rgba(148, 163, 184, 0.08);
  }

  .nk-num-col {
    text-align: right;
    white-space: nowrap;
  }

  .nk-meter-col {
    width: 7.5rem;
    min-width: 5.5rem;
  }

  .nk-strong-cell {
    font-weight: 600;
    color: var(--nk-text);
  }

  .nk-drill-link {
    display: inline-flex;
    align-items: center;
    gap: 0.25rem;
    background: transparent;
    border: none;
    padding: 0;
    color: var(--nk-text);
    font: inherit;
    font-weight: 600;
    cursor: pointer;
    text-align: left;
  }

  .nk-drill-link:hover {
    text-decoration: underline;
    text-underline-offset: 3px;
  }

  .nk-chip-group {
    display: inline-flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.35rem;
  }

  .nk-status-chip {
    display: inline-flex;
    align-items: center;
    padding: 0.14rem 0.55rem;
    border-radius: 999px;
    font-size: 0.76rem;
    font-weight: 600;
    white-space: nowrap;
  }

  .nk-manual-chip {
    font-size: 0.76rem;
    padding: 0.12rem 0.5rem;
    border-radius: 999px;
  }

  .nk-chip-info {
    color: #0369a1;
    background: rgba(56, 189, 248, 0.14);
  }

  .nk-chip-success {
    color: #0f766e;
    background: rgba(45, 212, 191, 0.16);
  }

  .nk-chip-warning {
    color: #92400e;
    background: rgba(251, 191, 36, 0.18);
  }

  .nk-chip-danger {
    color: #b91c1c;
    background: rgba(248, 113, 113, 0.18);
  }

  .nk-chip-neutral {
    color: var(--nk-text-muted);
    background: rgba(148, 163, 184, 0.14);
  }

  :global(html[data-theme="dark"]) .nk-chip-info {
    color: #7dd3fc;
  }
  :global(html[data-theme="dark"]) .nk-chip-success {
    color: #5eead4;
  }
  :global(html[data-theme="dark"]) .nk-chip-warning {
    color: #fcd34d;
  }
  :global(html[data-theme="dark"]) .nk-chip-danger {
    color: #fca5a5;
  }

  .nk-text-danger {
    color: #b91c1c;
    font-weight: 600;
  }

  .nk-text-success {
    color: #0f766e;
    font-weight: 600;
  }

  :global(html[data-theme="dark"]) .nk-text-danger {
    color: #fca5a5;
  }
  :global(html[data-theme="dark"]) .nk-text-success {
    color: #5eead4;
  }

  .nk-tabular {
    font-variant-numeric: tabular-nums;
  }

  @media (max-width: 899px) {
    .nk-progress-kpi-grid {
      grid-template-columns: repeat(2, minmax(0, 1fr));
    }
  }

  @media (max-width: 640px) {
    .nk-progress-kpi-grid {
      gap: 0.65rem;
    }

    .nk-progress-panel {
      padding: 0.95rem 0.95rem;
      border-radius: 1rem;
    }

    .nk-progress-tz-chip {
      margin-left: 0;
    }

    .nk-progress-proj-meter {
      width: 100%;
      flex: 1 1 100%;
    }
  }
</style>

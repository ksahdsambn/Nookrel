<script lang="ts">
  import { onMount } from "svelte";
  import { apiRequest, type ApiError } from "../api/client";
  import { buildRunDeepLink } from "../ai/executionHelpers";
  import ViewStateBanner from "../ui/ViewStateBanner.svelte";

  type Translator = (id: string, params?: Record<string, string | number | Date>) => string;

  interface BatchItem {
    resource_uid: string;
    outcome: string;
    detail: string;
    version: number;
  }

  interface ActivityItem {
    activity_uid: string;
    project_uid: string;
    project_name: string;
    actor_uid: string;
    actor_display_name: string;
    actor_kind: string;
    channel: string;
    action: string;
    resource_type: string;
    resource_uid: string;
    resource_version: number;
    summary: string;
    batch_uid: string | null;
    batch_success_count: number;
    batch_failed_count: number;
    batch_items: BatchItem[];
    created_at_ms: number;
  }

  interface AuditItem {
    id: number;
    request_id: string;
    actor_id: string;
    action: string;
    outcome: string;
    detail: string;
    created_at: string;
  }

  let {
    t,
    projectUid = null,
    isRootAdmin = false,
    onNavigate,
  }: {
    t: Translator;
    projectUid?: string | null;
    isRootAdmin?: boolean;
    onNavigate: (path: string) => void;
  } = $props();

  let activeTab = $state<"feed" | "audit">("feed");
  let activities = $state<ActivityItem[]>([]);
  let auditLogs = $state<AuditItem[]>([]);
  let loading = $state(true);
  let errorMsg = $state<string | null>(null);
  let expandedBatches = $state<string[]>([]);

  // Filters
  let filterAction = $state("");
  let filterActor = $state("");
  let filterFrom = $state("");
  let filterTo = $state("");

  function formatErr(err: unknown): string {
    if (err && typeof err === "object" && "message_id" in err) {
      return t((err as ApiError).message_id);
    }
    return t("system.error.internal");
  }

  function toggleBatch(uid: string): void {
    if (expandedBatches.includes(uid)) {
      expandedBatches = expandedBatches.filter((x) => x !== uid);
    } else {
      expandedBatches = [...expandedBatches, uid];
    }
  }

  async function loadFeed(): Promise<void> {
    loading = true;
    errorMsg = null;
    try {
      const p = new URLSearchParams();
      if (filterAction.trim()) p.set("action", filterAction.trim());
      if (filterActor.trim()) p.set("actor_uid", filterActor.trim());
      if (filterFrom) p.set("date_from", filterFrom);
      if (filterTo) p.set("date_to", filterTo);
      const base = projectUid
        ? `/api/v1/projects/${encodeURIComponent(projectUid)}/activity`
        : "/api/v1/activity";
      const res = await apiRequest<{ activities: ActivityItem[] }>(`${base}?${p.toString()}`);
      activities = res.activities;
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      loading = false;
    }
  }

  async function loadAudit(): Promise<void> {
    if (!isRootAdmin) return;
    loading = true;
    errorMsg = null;
    try {
      const res = await apiRequest<{ audit_logs: AuditItem[] }>("/api/v1/security/audit");
      auditLogs = res.audit_logs;
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      loading = false;
    }
  }

  function switchTab(next: "feed" | "audit"): void {
    activeTab = next;
    if (next === "audit") void loadAudit();
    else void loadFeed();
  }

  onMount(() => {
    void loadFeed();
  });
</script>

<div data-testid="activity-view">
  <div class="nk-row" style="margin-bottom: 0.75rem;">
    <button
      type="button"
      class="nk-button"
      aria-pressed={activeTab === "feed"}
      data-testid="activity-feed-tab"
      onclick={() => switchTab("feed")}
    >
      {t("activity.tab.feed")}
    </button>
    {#if isRootAdmin && !projectUid}
      <button
        type="button"
        class="nk-button"
        aria-pressed={activeTab === "audit"}
        data-testid="security-audit-tab"
        onclick={() => switchTab("audit")}
      >
        {t("activity.tab.audit")}
      </button>
    {/if}
  </div>

  {#if errorMsg}
    <div class="nk-alert-error" role="alert">{errorMsg}</div>
  {/if}

  {#if activeTab === "feed"}
    <div class="nk-row" style="margin-bottom: 0.75rem;" data-testid="activity-filters">
      <input
        class="nk-input"
        style="max-width: 11rem;"
        type="text"
        aria-label={t("activity.filter.action")}
        placeholder={t("activity.filter.action")}
        data-testid="activity-filter-action"
        bind:value={filterAction}
        onchange={() => void loadFeed()}
      />
      <input
        class="nk-input"
        style="max-width: 10rem;"
        type="text"
        aria-label={t("activity.filter.actor")}
        placeholder={t("activity.filter.actor")}
        data-testid="activity-filter-actor"
        bind:value={filterActor}
        onchange={() => void loadFeed()}
      />
      <input
        class="nk-input"
        style="max-width: 9rem;"
        type="date"
        aria-label={t("task.item.start_date")}
        bind:value={filterFrom}
        onchange={() => void loadFeed()}
      />
      <input
        class="nk-input"
        style="max-width: 9rem;"
        type="date"
        aria-label={t("task.item.due_date")}
        bind:value={filterTo}
        onchange={() => void loadFeed()}
      />
    </div>

    {#if loading}
      <ViewStateBanner {t} state="loading" />
    {:else if activities.length === 0}
      <ViewStateBanner {t} state="empty" />
    {:else}
      <ul class="nk-list" data-testid="activity-list">
        {#each activities as item (item.activity_uid)}
          <li class="nk-list-item" data-testid={`activity-row-${item.activity_uid}`}>
            <div>
              <div class="nk-row">
                <strong>{item.actor_display_name}</strong>
                <span class="nk-badge">{item.actor_kind}/{item.channel}</span>
                <span class="nk-badge">{item.action}</span>
                <span class="nk-muted">v{item.resource_version}</span>
                <button
                  type="button"
                  class="nk-link-btn"
                  onclick={() => onNavigate(`/projects/${item.project_uid}/tasks`)}
                >
                  {item.project_name}
                </button>
              </div>
              <p style="margin: 0.2rem 0;">{item.summary}</p>
              {#if item.batch_uid}
                <div class="nk-row">
                  <span class="nk-muted" data-testid={`batch-stats-${item.batch_uid}`}>
                    {t("activity.batch.stats", {
                      ok: item.batch_success_count,
                      fail: item.batch_failed_count,
                    })}
                  </span>
                  <button
                    type="button"
                    class="nk-button"
                    aria-expanded={expandedBatches.includes(item.batch_uid)}
                    data-testid={`batch-expand-${item.batch_uid}`}
                    onclick={() => toggleBatch(item.batch_uid!)}
                  >
                    {t("activity.batch.expand")}
                  </button>
                  {#if item.resource_type === "ai_run" || item.resource_uid.startsWith("run-")}
                    <button
                      type="button"
                      class="nk-button"
                      data-testid={`activity-open-run-${item.resource_uid}`}
                      onclick={() => onNavigate(buildRunDeepLink(item.project_uid, item.resource_uid))}
                    >
                      {t("ai.run.open_from_activity")}
                    </button>
                  {/if}
                </div>
                {#if expandedBatches.includes(item.batch_uid)}
                  <ul class="nk-list" style="margin-top: 0.35rem;" data-testid={`batch-items-${item.batch_uid}`}>
                    {#each item.batch_items as bi (bi.resource_uid)}
                      <li class="nk-list-item nk-muted">
                        <span>{bi.resource_uid}</span>
                        <span>{bi.outcome} ({bi.detail})</span>
                      </li>
                    {/each}
                  </ul>
                {/if}
              {/if}
            </div>
          </li>
        {/each}
      </ul>
    {/if}
  {:else}
    <div data-testid="security-audit-panel">
      {#if loading}
        <ViewStateBanner {t} state="loading" />
      {:else if auditLogs.length === 0}
        <p class="nk-muted">{t("activity.audit.empty")}</p>
      {:else}
        <ul class="nk-list" data-testid="security-audit-list">
          {#each auditLogs as log (log.id)}
            <li class="nk-list-item">
              <span><strong>{log.action}</strong> ({log.outcome}) · {log.actor_id}</span>
              <span class="nk-muted">{log.created_at}</span>
            </li>
          {/each}
        </ul>
      {/if}
    </div>
  {/if}
</div>

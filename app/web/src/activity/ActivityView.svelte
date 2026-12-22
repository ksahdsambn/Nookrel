<script lang="ts">
  import { onMount } from "svelte";
  import { apiRequest, type ApiError } from "../api/client";
  import { buildRunDeepLink } from "../ai/executionHelpers";
  import Icon, { type IconName } from "../ui/Icon.svelte";
  import { liquidGlass } from "../ui/liquidGlass";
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

  function activityIcon(item: ActivityItem): IconName {
    const kind = item.actor_kind.toLowerCase();
    const rtype = item.resource_type.toLowerCase();
    if (kind === "ai" || kind === "agent" || rtype === "ai_run") return "sparkles";
    if (rtype.includes("doc")) return "doc";
    if (rtype.includes("table") || rtype.includes("record")) return "table";
    if (rtype.includes("workbook")) return "workbook";
    if (rtype.includes("file")) return "file";
    if (rtype.includes("task")) return "check-square";
    if (rtype.includes("project")) return "folder";
    return "activity";
  }

  function isAiActor(item: ActivityItem): boolean {
    const kind = item.actor_kind.toLowerCase();
    return kind === "ai" || kind === "agent" || item.resource_type === "ai_run";
  }

  function formatTime(ms: number): string {
    if (!Number.isFinite(ms) || ms <= 0) return "";
    try {
      return new Intl.DateTimeFormat(undefined, {
        month: "short",
        day: "numeric",
        hour: "2-digit",
        minute: "2-digit",
      }).format(new Date(ms));
    } catch {
      return "";
    }
  }

  function outcomeChipClass(outcome: string): string {
    const low = outcome.toLowerCase();
    if (low.includes("fail") || low.includes("err") || low.includes("deny") || low.includes("reject")) {
      return "nk-chip-danger";
    }
    if (low.includes("ok") || low.includes("success") || low.includes("allow") || low.includes("done")) {
      return "nk-chip-success";
    }
    return "nk-chip-neutral";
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

<div class="nk-activity-view" data-testid="activity-view">
  <div class="nk-activity-tab-bar">
    <div
      class={`nk-segmented nk-activity-segmented ${isRootAdmin && !projectUid ? "has-two" : "has-one"}`}
      role="group"
      aria-label={t("activity.tab.feed")}
    >
      {#if isRootAdmin && !projectUid}
        <span
          class="nk-segmented-thumb"
          aria-hidden="true"
          style={`transform: translateX(${activeTab === "audit" ? "100%" : "0%"});`}
        ></span>
      {/if}
      <button
        type="button"
        class={`nk-activity-seg-btn ${activeTab === "feed" ? "is-active" : ""}`}
        aria-pressed={activeTab === "feed"}
        data-testid="activity-feed-tab"
        onclick={() => switchTab("feed")}
      >
        <Icon name="activity" size={15} />
        <span>{t("activity.tab.feed")}</span>
      </button>
      {#if isRootAdmin && !projectUid}
        <button
          type="button"
          class={`nk-activity-seg-btn ${activeTab === "audit" ? "is-active" : ""}`}
          aria-pressed={activeTab === "audit"}
          data-testid="security-audit-tab"
          onclick={() => switchTab("audit")}
        >
          <Icon name="shield" size={15} />
          <span>{t("activity.tab.audit")}</span>
        </button>
      {/if}
    </div>
  </div>

  {#if errorMsg}
    <div class="nk-alert-error" role="alert">{errorMsg}</div>
  {/if}

  {#if activeTab === "feed"}
    <div class="liquid-glass nk-activity-filter-panel nk-materialize" use:liquidGlass data-testid="activity-filters">
      <span class="nk-activity-filter-icon" aria-hidden="true">
        <Icon name="filter" size={15} />
      </span>
      <input
        class="nk-input nk-activity-input"
        type="text"
        aria-label={t("activity.filter.action")}
        placeholder={t("activity.filter.action")}
        data-testid="activity-filter-action"
        bind:value={filterAction}
        onchange={() => void loadFeed()}
      />
      <input
        class="nk-input nk-activity-input"
        type="text"
        aria-label={t("activity.filter.actor")}
        placeholder={t("activity.filter.actor")}
        data-testid="activity-filter-actor"
        bind:value={filterActor}
        onchange={() => void loadFeed()}
      />
      <input
        class="nk-input nk-activity-date"
        type="date"
        aria-label={t("task.item.start_date")}
        bind:value={filterFrom}
        onchange={() => void loadFeed()}
      />
      <input
        class="nk-input nk-activity-date"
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
      <div class="liquid-glass nk-activity-timeline-panel nk-materialize" use:liquidGlass>
        <ul class="nk-timeline" data-testid="activity-list">
          {#each activities as item, idx (item.activity_uid)}
            {@const aiNode = isAiActor(item)}
            {@const timeStr = formatTime(item.created_at_ms)}
            <li
              class="nk-timeline-item nk-stagger"
              style={`--stagger-i: ${Math.min(idx, 10)};`}
              data-testid={`activity-row-${item.activity_uid}`}
            >
              <div class={`nk-timeline-node ${aiNode ? "is-ai" : ""}`} aria-hidden="true">
                <Icon name={activityIcon(item)} size={14} />
              </div>
              <div class="nk-timeline-body">
                <div class="nk-timeline-head">
                  <strong class="nk-timeline-actor">{item.actor_display_name}</strong>
                  <span class={`liquid-glass-chip nk-act-chip ${aiNode ? "nk-act-chip--ai" : ""}`}>
                    {item.actor_kind}/{item.channel}
                  </span>
                  <span class="liquid-glass-chip nk-act-chip nk-act-chip--action">{item.action}</span>
                  <span class="nk-timeline-ver nk-tabular">v{item.resource_version}</span>
                  <button
                    type="button"
                    class="nk-link-btn nk-timeline-proj"
                    onclick={() => onNavigate(`/projects/${item.project_uid}/tasks`)}
                  >
                    <Icon name="folder" size={13} />
                    <span>{item.project_name}</span>
                  </button>
                  {#if timeStr}
                    <span class="nk-timeline-time nk-tabular">{timeStr}</span>
                  {/if}
                </div>
                <p class="nk-timeline-summary">{item.summary}</p>
                {#if item.batch_uid}
                  <div class="nk-timeline-batch-bar">
                    <span
                      class="liquid-glass-chip nk-act-chip nk-tabular"
                      data-testid={`batch-stats-${item.batch_uid}`}
                    >
                      {t("activity.batch.stats", {
                        ok: item.batch_success_count,
                        fail: item.batch_failed_count,
                      })}
                    </span>
                    <button
                      type="button"
                      class="nk-button nk-batch-btn"
                      aria-expanded={expandedBatches.includes(item.batch_uid)}
                      data-testid={`batch-expand-${item.batch_uid}`}
                      onclick={() => toggleBatch(item.batch_uid!)}
                    >
                      <span
                        class={`nk-chevron-rot ${expandedBatches.includes(item.batch_uid) ? "is-open" : ""}`}
                        aria-hidden="true"
                      >
                        <Icon name="chevron-down" size={14} />
                      </span>
                      <span>{t("activity.batch.expand")}</span>
                    </button>
                    {#if item.resource_type === "ai_run" || item.resource_uid.startsWith("run-")}
                      <button
                        type="button"
                        class="nk-button liquid-glass-ai nk-batch-btn"
                        data-testid={`activity-open-run-${item.resource_uid}`}
                        onclick={() => onNavigate(buildRunDeepLink(item.project_uid, item.resource_uid))}
                      >
                        <Icon name="sparkles" size={14} />
                        <span>{t("ai.run.open_from_activity")}</span>
                      </button>
                    {/if}
                  </div>
                  {#if expandedBatches.includes(item.batch_uid)}
                    <ul
                      class="nk-batch-items nk-fade-slide-in"
                      data-testid={`batch-items-${item.batch_uid}`}
                    >
                      {#each item.batch_items as bi (bi.resource_uid)}
                        <li class="nk-batch-item">
                          <code class="nk-batch-uid">{bi.resource_uid}</code>
                          <span class={`liquid-glass-chip nk-act-chip ${outcomeChipClass(bi.outcome)}`}>
                            {bi.outcome}
                          </span>
                          <span class="nk-muted">{bi.detail}</span>
                        </li>
                      {/each}
                    </ul>
                  {/if}
                {/if}
              </div>
            </li>
          {/each}
        </ul>
      </div>
    {/if}
  {:else}
    <div
      class="liquid-glass nk-activity-timeline-panel nk-materialize"
      use:liquidGlass
      data-testid="security-audit-panel"
    >
      {#if loading}
        <ViewStateBanner {t} state="loading" />
      {:else if auditLogs.length === 0}
        <div class="nk-activity-empty">
          <Icon name="shield" size={24} />
          <p class="nk-muted" style="margin: 0;">{t("activity.audit.empty")}</p>
        </div>
      {:else}
        <ul class="nk-timeline" data-testid="security-audit-list">
          {#each auditLogs as log, idx (log.id)}
            <li class="nk-timeline-item nk-stagger" style={`--stagger-i: ${Math.min(idx, 10)};`}>
              <div class="nk-timeline-node is-audit" aria-hidden="true">
                <Icon name="shield" size={14} />
              </div>
              <div class="nk-timeline-body nk-audit-row">
                <div class="nk-timeline-head">
                  <strong>{log.action}</strong>
                  <span class={`liquid-glass-chip nk-act-chip ${outcomeChipClass(log.outcome)}`}>
                    {log.outcome}
                  </span>
                  <span class="nk-muted">{log.actor_id}</span>
                </div>
                <span class="nk-timeline-time nk-tabular">{log.created_at}</span>
              </div>
            </li>
          {/each}
        </ul>
      {/if}
    </div>
  {/if}
</div>

<style>
  .nk-activity-view {
    display: flex;
    flex-direction: column;
    gap: 1rem;
    min-width: 0;
  }

  .nk-activity-tab-bar {
    display: flex;
    align-items: center;
  }

  .nk-activity-segmented {
    position: relative;
    display: inline-grid;
    padding: 0.25rem;
    border-radius: 999px;
    gap: 0;
    max-width: 100%;
  }

  .nk-activity-segmented.has-two {
    grid-template-columns: repeat(2, minmax(7.5rem, 1fr));
  }

  .nk-activity-segmented.has-one {
    grid-template-columns: minmax(7.5rem, auto);
  }

  .nk-activity-segmented .nk-segmented-thumb {
    position: absolute;
    top: 0.25rem;
    bottom: 0.25rem;
    left: 0.25rem;
    width: calc(50% - 0.25rem);
    border-radius: 999px;
    transition: transform 280ms var(--ease-spring, cubic-bezier(0.22, 1, 0.36, 1));
    pointer-events: none;
  }

  .nk-activity-seg-btn {
    position: relative;
    z-index: 1;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 0.4rem;
    padding: 0.42rem 1rem;
    border: none;
    background: transparent;
    color: var(--nk-text-muted);
    font: inherit;
    font-size: 0.88rem;
    font-weight: 600;
    border-radius: 999px;
    cursor: pointer;
    white-space: nowrap;
    transition: color 180ms ease;
  }

  .nk-activity-seg-btn.is-active {
    color: var(--nk-text);
  }

  .nk-activity-filter-panel {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.6rem;
    padding: 0.8rem 1rem;
    border-radius: 1.15rem;
    min-width: 0;
  }

  .nk-activity-filter-icon {
    display: inline-flex;
    align-items: center;
    color: var(--nk-text-muted);
  }

  .nk-activity-input {
    flex: 1 1 9.5rem;
    min-width: 0;
  }

  .nk-activity-date {
    flex: 0 1 9.5rem;
    min-width: 8rem;
  }

  .nk-activity-timeline-panel {
    border-radius: 1.25rem;
    padding: 1.2rem 1.25rem;
    min-width: 0;
  }

  .nk-timeline {
    list-style: none;
    margin: 0;
    padding: 0;
    position: relative;
    display: flex;
    flex-direction: column;
  }

  .nk-timeline::before {
    content: "";
    position: absolute;
    left: 0.95rem;
    top: 1.1rem;
    bottom: 1.1rem;
    width: 2px;
    border-radius: 999px;
    background: linear-gradient(
      to bottom,
      rgba(56, 189, 248, 0.55),
      rgba(129, 140, 248, 0.35),
      rgba(148, 163, 184, 0.1)
    );
  }

  .nk-timeline-item {
    position: relative;
    display: flex;
    align-items: flex-start;
    gap: 0.9rem;
    padding: 0.7rem 0.4rem 0.7rem 0;
    min-width: 0;
    border-radius: 0.75rem;
    transition: background-color 150ms ease;
  }

  .nk-timeline-item + .nk-timeline-item .nk-timeline-body {
    border-top: 1px solid rgba(148, 163, 184, 0.12);
    padding-top: 0.7rem;
  }

  .nk-timeline-item + .nk-timeline-item {
    padding-top: 0;
  }

  .nk-timeline-item:hover {
    background: rgba(148, 163, 184, 0.06);
  }

  .nk-timeline-node {
    position: relative;
    z-index: 1;
    width: 1.95rem;
    height: 1.95rem;
    border-radius: 999px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex-shrink: 0;
    margin-top: 0.05rem;
    color: #0284c7;
    background: rgba(240, 249, 255, 0.9);
    box-shadow:
      0 0 0 1px rgba(56, 189, 248, 0.45),
      0 0 12px rgba(56, 189, 248, 0.25);
  }

  :global(html[data-theme="dark"]) .nk-timeline-node {
    color: #7dd3fc;
    background: rgba(15, 23, 42, 0.88);
  }

  .nk-timeline-node.is-ai {
    color: #4f46e5;
    box-shadow:
      0 0 0 1px rgba(129, 140, 248, 0.55),
      0 0 14px rgba(129, 140, 248, 0.35);
  }

  :global(html[data-theme="dark"]) .nk-timeline-node.is-ai {
    color: #c4b5fd;
  }

  .nk-timeline-node.is-audit {
    color: #0f766e;
    box-shadow:
      0 0 0 1px rgba(45, 212, 191, 0.5),
      0 0 12px rgba(45, 212, 191, 0.25);
  }

  :global(html[data-theme="dark"]) .nk-timeline-node.is-audit {
    color: #5eead4;
  }

  .nk-timeline-body {
    flex: 1 1 auto;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 0.3rem;
  }

  .nk-timeline-head {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.4rem 0.55rem;
    min-width: 0;
  }

  .nk-timeline-actor {
    color: var(--nk-text);
    font-size: 0.92rem;
  }

  .nk-timeline-ver {
    font-family: var(--nk-font-mono);
    font-size: 0.76rem;
    color: var(--nk-text-muted);
  }

  .nk-timeline-proj {
    display: inline-flex;
    align-items: center;
    gap: 0.25rem;
    background: transparent;
    border: none;
    padding: 0;
    font: inherit;
    font-size: 0.84rem;
    font-weight: 500;
    color: #0369a1;
    cursor: pointer;
  }

  :global(html[data-theme="dark"]) .nk-timeline-proj {
    color: #7dd3fc;
  }

  .nk-timeline-proj:hover {
    text-decoration: underline;
    text-underline-offset: 2px;
  }

  .nk-timeline-time {
    margin-left: auto;
    font-size: 0.78rem;
    color: var(--nk-text-muted);
    white-space: nowrap;
  }

  .nk-timeline-summary {
    margin: 0;
    font-size: 0.92rem;
    color: var(--nk-text);
    line-height: 1.5;
    overflow-wrap: anywhere;
  }

  .nk-timeline-batch-bar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.45rem;
    margin-top: 0.2rem;
  }

  .nk-batch-btn {
    display: inline-flex;
    align-items: center;
    gap: 0.35rem;
    padding: 0.3rem 0.7rem;
    font-size: 0.82rem;
  }

  .nk-chevron-rot {
    display: inline-flex;
    transition: transform 200ms var(--ease-spring, cubic-bezier(0.22, 1, 0.36, 1));
  }

  .nk-chevron-rot.is-open {
    transform: rotate(180deg);
  }

  .nk-batch-items {
    list-style: none;
    margin: 0.35rem 0 0 0;
    padding: 0.25rem 0 0 0.75rem;
    border-left: 2px solid rgba(56, 189, 248, 0.28);
    display: flex;
    flex-direction: column;
    gap: 0.35rem;
  }

  .nk-batch-item {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.45rem;
    font-size: 0.84rem;
    padding: 0.25rem 0;
  }

  .nk-batch-item + .nk-batch-item {
    border-top: 1px solid rgba(148, 163, 184, 0.1);
  }

  .nk-batch-uid {
    font-family: var(--nk-font-mono);
    font-size: 0.78rem;
    color: var(--nk-text);
  }

  .nk-audit-row {
    flex-direction: row;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 0.45rem;
  }

  .nk-activity-empty {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 0.6rem;
    padding: 2rem 1rem;
    color: var(--nk-text-muted);
  }

  .nk-act-chip {
    display: inline-flex;
    align-items: center;
    padding: 0.1rem 0.5rem;
    border-radius: 999px;
    font-size: 0.74rem;
    font-weight: 600;
    white-space: nowrap;
  }

  .nk-act-chip--ai {
    color: #4f46e5;
    background: rgba(129, 140, 248, 0.16);
  }

  .nk-act-chip--action {
    color: #0369a1;
    background: rgba(56, 189, 248, 0.14);
  }

  .nk-chip-success {
    color: #0f766e;
    background: rgba(45, 212, 191, 0.16);
  }

  .nk-chip-danger {
    color: #b91c1c;
    background: rgba(248, 113, 113, 0.18);
  }

  .nk-chip-neutral {
    color: var(--nk-text-muted);
    background: rgba(148, 163, 184, 0.14);
  }

  :global(html[data-theme="dark"]) .nk-act-chip--ai {
    color: #c4b5fd;
  }
  :global(html[data-theme="dark"]) .nk-act-chip--action {
    color: #7dd3fc;
  }
  :global(html[data-theme="dark"]) .nk-chip-success {
    color: #5eead4;
  }
  :global(html[data-theme="dark"]) .nk-chip-danger {
    color: #fca5a5;
  }

  .nk-tabular {
    font-variant-numeric: tabular-nums;
  }

  @media (max-width: 640px) {
    .nk-activity-timeline-panel {
      padding: 0.95rem 0.85rem;
      border-radius: 1rem;
    }

    .nk-activity-filter-panel {
      padding: 0.7rem 0.8rem;
      border-radius: 1rem;
    }

    .nk-timeline-time {
      margin-left: 0;
    }
  }
</style>

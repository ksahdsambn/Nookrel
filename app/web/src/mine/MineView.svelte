<script lang="ts">
  import { onMount } from "svelte";
  import { apiRequest } from "../api/client";
  import { buildPlanDeepLink, formatApprovalError } from "../ai/approvalHelpers";
  import { buildRunDeepLink, runStatusLabel, type AiRunDetail } from "../ai/executionHelpers";
  import type { Locale } from "../i18n/index";
  import Icon, { type IconName } from "../ui/Icon.svelte";
  import { liquidGlass, spotlight } from "../ui/liquidGlass";

  type Translator = (id: string, params?: Record<string, string | number | Date>) => string;

  interface MineTaskItem {
    task_uid: string;
    project_uid: string;
    project_name: string;
    title: string;
    status: string;
    priority: string;
    due_date: string | null;
    version: number;
    is_subtask: boolean;
    parent_task_uid: string | null;
    parent_title: string | null;
  }

  interface MineFavoriteItem {
    project_uid: string;
    project_name: string;
    accessible: boolean;
    invalid_reason: string | null;
  }

  interface MineRecentItem {
    project_uid: string;
    project_name: string;
    last_visited_at_ms: number;
  }

  interface MineMentionItem {
    comment_uid: string;
    project_uid: string;
    project_name: string;
    resource_type: string;
    resource_uid: string;
    author_name: string;
    body_excerpt: string;
    created_at_ms: number;
  }

  interface MinePendingApprovalItem {
    approval_uid: string;
    plan_uid: string;
    project_uid: string;
    project_name: string;
    plan_title: string;
    channel: string;
    initiator_uid: string;
    executor_uid: string;
    bound_plan_hash: string;
    active_items_count: number;
    total_amount: number | string;
    expires_at_ms: number;
    is_expired: boolean;
    has_conflicts: boolean;
    created_at_ms: number;
  }

  interface DeliverableLinkItem {
    resource_type: string;
    resource_uid: string;
    label: string;
    version?: number | null;
  }

  interface MinePendingAgentDelivery {
    delivery_uid: string;
    dispatch_uid: string;
    task_uid: string;
    task_title: string;
    project_uid: string;
    project_name: string;
    agent_uid: string;
    agent_name: string;
    revision_no: number;
    channel: string;
    change_summary: string;
    deliverable_links: DeliverableLinkItem[];
    verification_passed: boolean;
    reviewer_takeover: boolean;
    assigner_user_uid: string;
    created_at_ms: number;
  }

  interface MineCounts {
    today: number;
    overdue: number;
    due_soon: number;
    assigned_to_me: number;
    my_subtasks: number;
    created_by_me: number;
    completed_by_me: number;
    favorites_accessible: number;
    favorites_invalid: number;
    recent_visits: number;
    mentions: number;
    pending_approvals?: number;
  }

  interface MineWorkspace {
    default_home: "projects" | "mine";
    due_soon_days: number;
    counts: MineCounts;
    today: MineTaskItem[];
    overdue: MineTaskItem[];
    due_soon: MineTaskItem[];
    assigned_to_me: MineTaskItem[];
    my_subtasks: MineTaskItem[];
    created_by_me: MineTaskItem[];
    completed_by_me: MineTaskItem[];
    favorites: MineFavoriteItem[];
    recent_visits: MineRecentItem[];
    mentions: MineMentionItem[];
    pending_approvals?: MinePendingApprovalItem[];
    pending_agent_deliveries?: MinePendingAgentDelivery[];
  }

  interface MineAiSessionItem {
    session_uid: string;
    project_uid: string;
    title: string;
    model_uid: string | null;
    purpose: string;
    draft_text: string;
    updated_at_ms: number;
  }

  let {
    t,
    locale = "zh-CN",
    onSetDefaultHome,
    onNavigate,
    onResumeAiSession,
  }: {
    t: Translator;
    locale?: Locale;
    onSetDefaultHome: (home: "projects" | "mine") => Promise<void>;
    onNavigate: (path: string) => void;
    onResumeAiSession?: (sessionUid: string) => void;
  } = $props();

  let data = $state<MineWorkspace | null>(null);
  let aiSessions = $state<MineAiSessionItem[]>([]);
  let recentAiRuns = $state<AiRunDetail[]>([]);
  let loading = $state(true);
  let errMsg = $state<string | null>(null);
  let approvalBusyUid = $state<string | null>(null);
  let approvalErrMsg = $state<string | null>(null);
  let approvalNotice = $state<string | null>(null);
  let deliveryBusyUid = $state<string | null>(null);
  let deliveryErrMsg = $state<string | null>(null);
  let deliveryNotice = $state<string | null>(null);
  let deliveryFeedbackDrafts = $state<Record<string, string>>({});
  let activeTab = $state<
    "today" | "overdue" | "due_soon" | "assigned" | "subtasks" | "created" | "done"
  >("assigned");

  async function loadMine(): Promise<void> {
    loading = true;
    errMsg = null;
    try {
      data = await apiRequest<MineWorkspace>("/api/v1/mine");
    } catch (e) {
      errMsg = e instanceof Error ? e.message : String(e);
    } finally {
      loading = false;
    }
    try {
      const res = await apiRequest<{ sessions: MineAiSessionItem[] }>("/api/v1/ai/sessions");
      aiSessions = res.sessions ?? [];
    } catch {
      aiSessions = [];
    }
    const candidateProjectUids = Array.from(
      new Set([
        ...(data?.recent_visits ?? []).slice(0, 3).map((r) => r.project_uid),
        ...aiSessions.slice(0, 2).map((s) => s.project_uid),
      ]),
    ).slice(0, 3);
    if (candidateProjectUids.length > 0) {
      const lists = await Promise.all(
        candidateProjectUids.map((puid) =>
          apiRequest<{ runs: AiRunDetail[] }>(
            `/api/v1/projects/${encodeURIComponent(puid)}/ai/runs`,
          )
            .then((r) => r.runs ?? [])
            .catch(() => [] as AiRunDetail[]),
        ),
      );
      recentAiRuns = lists
        .flat()
        .sort((a, b) => b.created_at_ms - a.created_at_ms)
        .slice(0, 6);
    } else {
      recentAiRuns = [];
    }
  }

  function handleResumeAiSession(sessionUid: string): void {
    onResumeAiSession?.(sessionUid);
  }

  async function completeInPlace(task: MineTaskItem): Promise<void> {
    try {
      await apiRequest(`/api/v1/projects/${task.project_uid}/tasks/${task.task_uid}/status`, {
        method: "POST",
        csrf: true,
        body: { status: "done" },
      });
      await loadMine();
    } catch (e) {
      errMsg = e instanceof Error ? e.message : String(e);
    }
  }

  async function changeDefaultHome(home: "projects" | "mine"): Promise<void> {
    await onSetDefaultHome(home);
    await loadMine();
  }

  function formatApprovalExpiry(ms: number): string {
    if (!Number.isFinite(ms) || ms <= 0) return t("ai.plan.none");
    try {
      return new Intl.DateTimeFormat(locale, {
        dateStyle: "medium",
        timeStyle: "short",
      }).format(new Date(ms));
    } catch {
      return new Date(ms).toISOString();
    }
  }

  function openPendingApproval(item: MinePendingApprovalItem): void {
    onNavigate(buildPlanDeepLink(item.project_uid, item.plan_uid));
  }

  async function approvePendingItem(item: MinePendingApprovalItem): Promise<void> {
    if (approvalBusyUid) return;
    approvalBusyUid = item.approval_uid;
    approvalErrMsg = null;
    approvalNotice = null;
    try {
      await apiRequest(
        `/api/v1/projects/${encodeURIComponent(item.project_uid)}/ai/approvals/${encodeURIComponent(item.approval_uid)}/approve`,
        {
          method: "POST",
          csrf: true,
          body: { expected_plan_hash: item.bound_plan_hash },
        },
      );
      approvalNotice = t("mine.pending_approvals.approved_notice");
      await loadMine();
    } catch (e) {
      approvalErrMsg = formatApprovalError(t, e);
      await loadMine();
    } finally {
      approvalBusyUid = null;
    }
  }

  async function rejectPendingItem(item: MinePendingApprovalItem): Promise<void> {
    if (approvalBusyUid) return;
    approvalBusyUid = item.approval_uid;
    approvalErrMsg = null;
    approvalNotice = null;
    try {
      await apiRequest(
        `/api/v1/projects/${encodeURIComponent(item.project_uid)}/ai/approvals/${encodeURIComponent(item.approval_uid)}/reject`,
        {
          method: "POST",
          csrf: true,
          body: {},
        },
      );
      approvalNotice = t("mine.pending_approvals.rejected_notice");
      await loadMine();
    } catch (e) {
      approvalErrMsg = formatApprovalError(t, e);
      await loadMine();
    } finally {
      approvalBusyUid = null;
    }
  }

  const pendingApprovals = $derived(data?.pending_approvals ?? []);
  const pendingApprovalsCount = $derived(
    data?.counts?.pending_approvals ?? pendingApprovals.length,
  );
  const pendingDeliveries = $derived(data?.pending_agent_deliveries ?? []);

  function buildDeliverablePath(projectUid: string, link: DeliverableLinkItem): string {
    const puid = encodeURIComponent(projectUid);
    const ruid = encodeURIComponent(link.resource_uid);
    if (link.resource_type === "doc") return `/projects/${puid}/docs/${ruid}`;
    if (link.resource_type === "table") return `/projects/${puid}/tables/${ruid}`;
    if (link.resource_type === "workbook") return `/projects/${puid}/tables?workbook=${ruid}`;
    if (link.resource_type === "file") return `/projects/${puid}/files`;
    if (link.resource_type === "task") return `/projects/${puid}/tasks/${ruid}`;
    return `/projects/${puid}`;
  }

  function resourceIcon(resourceType: string): IconName {
    if (resourceType === "doc") return "doc";
    if (resourceType === "table") return "table";
    if (resourceType === "workbook") return "workbook";
    if (resourceType === "file") return "file";
    if (resourceType === "task") return "check-square";
    return "external";
  }

  function priorityChipClass(priority: string): string {
    const p = priority.toLowerCase();
    if (p === "urgent" || p === "high" || p === "p0" || p === "p1") return "nk-mine-chip--danger";
    if (p === "medium" || p === "p2") return "nk-mine-chip--warning";
    return "nk-mine-chip--neutral";
  }

  async function decideAgentDelivery(
    item: MinePendingAgentDelivery,
    approve: boolean,
  ): Promise<void> {
    if (deliveryBusyUid) return;
    const feedback = (deliveryFeedbackDrafts[item.delivery_uid] ?? "").trim();
    if (!approve && !feedback) {
      deliveryErrMsg = t("mine.deliveries.feedback_required");
      return;
    }
    deliveryBusyUid = item.delivery_uid;
    deliveryErrMsg = null;
    deliveryNotice = null;
    try {
      const action = approve ? "approve" : "return";
      await apiRequest(
        `/api/v1/projects/${encodeURIComponent(item.project_uid)}/agent-dispatches/${encodeURIComponent(item.task_uid)}/deliveries/${encodeURIComponent(item.delivery_uid)}/${action}`,
        {
          method: "POST",
          csrf: true,
          body: { feedback },
        },
      );
      deliveryFeedbackDrafts = { ...deliveryFeedbackDrafts, [item.delivery_uid]: "" };
      deliveryNotice = approve
        ? t("mine.deliveries.approved_notice")
        : t("mine.deliveries.returned_notice");
      await loadMine();
    } catch (e) {
      deliveryErrMsg = formatApprovalError(t, e);
      await loadMine();
    } finally {
      deliveryBusyUid = null;
    }
  }

  const currentList = $derived.by((): MineTaskItem[] => {
    if (!data) return [];
    switch (activeTab) {
      case "today":
        return data.today;
      case "overdue":
        return data.overdue;
      case "due_soon":
        return data.due_soon;
      case "assigned":
        return data.assigned_to_me;
      case "subtasks":
        return data.my_subtasks;
      case "created":
        return data.created_by_me;
      case "done":
        return data.completed_by_me;
    }
  });

  onMount(() => {
    void loadMine();
  });
</script>

<div class="nk-mine-root" data-testid="mine-workspace">
  {#if loading && !data}
    <div class="liquid-glass nk-mine-panel" use:liquidGlass>
      <p class="nk-muted" style="margin: 0;">{t("system.status.loading")}</p>
    </div>
  {:else if errMsg}
    <div class="nk-alert-error nk-mine-err-bar" role="alert">
      <span>{errMsg}</span>
      <button type="button" class="nk-button" onclick={() => void loadMine()}>
        <Icon name="refresh" size={14} />
        <span>{t("ui.state.retry")}</span>
      </button>
    </div>
  {:else if data}
    <div class="liquid-glass nk-mine-home-bar nk-materialize" use:liquidGlass>
      <span class="nk-muted nk-mine-home-label">
        <Icon name="mine" size={15} />
        <span>{t("app.tools.default_home_label")}:</span>
      </span>
      <div class="nk-mine-home-pills">
        <button
          type="button"
          class={`nk-button nk-mine-pill-btn ${data.default_home === "projects" ? "liquid-glass-primary" : ""}`}
          aria-pressed={data.default_home === "projects"}
          data-testid="mine-home-projects"
          onclick={() => void changeDefaultHome("projects")}
        >
          <Icon name="projects" size={14} />
          <span>{t("app.tools.default_home_projects")}</span>
        </button>
        <button
          type="button"
          class={`nk-button nk-mine-pill-btn ${data.default_home === "mine" ? "liquid-glass-primary" : ""}`}
          aria-pressed={data.default_home === "mine"}
          data-testid="mine-home-mine"
          onclick={() => void changeDefaultHome("mine")}
        >
          <Icon name="mine" size={14} />
          <span>{t("app.tools.default_home_mine")}</span>
        </button>
      </div>
    </div>

    <div class="nk-mine-kpi-strip" role="tablist">
      <button
        type="button"
        role="tab"
        class={`liquid-glass-chip nk-spotlight nk-mine-kpi-tab ${activeTab === "today" ? "is-active" : ""}`}
        aria-selected={activeTab === "today"}
        data-testid="mine-tab-today"
        use:spotlight
        onclick={() => (activeTab = "today")}
      >
        <span class="nk-mine-kpi-top">
          <Icon name="clock" size={14} />
          <span class="nk-mine-kpi-num nk-tabular">{data.counts.today}</span>
        </span>
        <span class="nk-mine-kpi-label">{t("mine.tab.today")}<span class="nk-sr-only"> ({data.counts.today})</span></span>
      </button>

      <button
        type="button"
        role="tab"
        class={`liquid-glass-chip nk-spotlight nk-mine-kpi-tab ${data.counts.overdue > 0 ? "is-danger" : ""} ${activeTab === "overdue" ? "is-active" : ""}`}
        aria-selected={activeTab === "overdue"}
        data-testid="mine-tab-overdue"
        use:spotlight
        onclick={() => (activeTab = "overdue")}
      >
        <span class="nk-mine-kpi-top">
          <Icon name="alert" size={14} />
          <span class="nk-mine-kpi-num nk-tabular">{data.counts.overdue}</span>
        </span>
        <span class="nk-mine-kpi-label">{t("progress.metric.overdue")}<span class="nk-sr-only"> ({data.counts.overdue})</span></span>
      </button>

      <button
        type="button"
        role="tab"
        class={`liquid-glass-chip nk-spotlight nk-mine-kpi-tab ${data.counts.due_soon > 0 ? "is-warning" : ""} ${activeTab === "due_soon" ? "is-active" : ""}`}
        aria-selected={activeTab === "due_soon"}
        data-testid="mine-tab-due-soon"
        use:spotlight
        onclick={() => (activeTab = "due_soon")}
      >
        <span class="nk-mine-kpi-top">
          <Icon name="clock" size={14} />
          <span class="nk-mine-kpi-num nk-tabular">{data.counts.due_soon}</span>
        </span>
        <span class="nk-mine-kpi-label">{t("progress.metric.due_soon")}<span class="nk-sr-only"> ({data.counts.due_soon})</span></span>
      </button>

      <button
        type="button"
        role="tab"
        class={`liquid-glass-chip nk-spotlight nk-mine-kpi-tab ${activeTab === "assigned" ? "is-active" : ""}`}
        aria-selected={activeTab === "assigned"}
        data-testid="mine-tab-assigned"
        use:spotlight
        onclick={() => (activeTab = "assigned")}
      >
        <span class="nk-mine-kpi-top">
          <Icon name="check-square" size={14} />
          <span class="nk-mine-kpi-num nk-tabular">{data.counts.assigned_to_me}</span>
        </span>
        <span class="nk-mine-kpi-label">{t("mine.tab.assigned")}<span class="nk-sr-only"> ({data.counts.assigned_to_me})</span></span>
      </button>

      <button
        type="button"
        role="tab"
        class={`liquid-glass-chip nk-spotlight nk-mine-kpi-tab ${activeTab === "subtasks" ? "is-active" : ""}`}
        aria-selected={activeTab === "subtasks"}
        data-testid="mine-tab-subtasks"
        use:spotlight
        onclick={() => (activeTab = "subtasks")}
      >
        <span class="nk-mine-kpi-top">
          <Icon name="layers" size={14} />
          <span class="nk-mine-kpi-num nk-tabular">{data.counts.my_subtasks}</span>
        </span>
        <span class="nk-mine-kpi-label">{t("mine.tab.subtasks")}<span class="nk-sr-only"> ({data.counts.my_subtasks})</span></span>
      </button>

      <button
        type="button"
        role="tab"
        class={`liquid-glass-chip nk-spotlight nk-mine-kpi-tab ${activeTab === "created" ? "is-active" : ""}`}
        aria-selected={activeTab === "created"}
        data-testid="mine-tab-created"
        use:spotlight
        onclick={() => (activeTab = "created")}
      >
        <span class="nk-mine-kpi-top">
          <Icon name="edit" size={14} />
          <span class="nk-mine-kpi-num nk-tabular">{data.counts.created_by_me}</span>
        </span>
        <span class="nk-mine-kpi-label">{t("mine.tab.created")}<span class="nk-sr-only"> ({data.counts.created_by_me})</span></span>
      </button>

      <button
        type="button"
        role="tab"
        class={`liquid-glass-chip nk-spotlight nk-mine-kpi-tab ${activeTab === "done" ? "is-active" : ""}`}
        aria-selected={activeTab === "done"}
        data-testid="mine-tab-done"
        use:spotlight
        onclick={() => (activeTab = "done")}
      >
        <span class="nk-mine-kpi-top">
          <Icon name="check" size={14} />
          <span class="nk-mine-kpi-num nk-tabular">{data.counts.completed_by_me}</span>
        </span>
        <span class="nk-mine-kpi-label">{t("mine.tab.done")}<span class="nk-sr-only"> ({data.counts.completed_by_me})</span></span>
      </button>
    </div>

    <div class="liquid-glass nk-mine-panel nk-materialize" use:liquidGlass data-testid="mine-task-list">
      {#if currentList.length === 0}
        <p class="nk-muted nk-mine-empty">{t("app.page.mine_empty")}</p>
      {:else}
        <ul class="nk-mine-list">
          {#each currentList as item (item.task_uid)}
            <li class="nk-mine-item" data-testid={`mine-task-${item.task_uid}`}>
              <div class="nk-mine-item-main">
                <div class="nk-mine-item-title-row">
                  <strong class="nk-mine-item-title">{item.title}</strong>
                  {#if item.parent_title}
                    <span class="nk-muted nk-mine-parent">({item.parent_title})</span>
                  {/if}
                  {#if item.priority}
                    <span class={`liquid-glass-chip nk-mine-chip ${priorityChipClass(item.priority)}`}>
                      {item.priority}
                    </span>
                  {/if}
                </div>
                <div class="nk-mine-item-meta nk-tabular">
                  <span class="nk-mine-meta-piece">
                    <Icon name="folder" size={13} />
                    <span>{item.project_name}</span>
                  </span>
                  {#if item.due_date}
                    <span class="nk-mine-meta-piece">
                      <Icon name="clock" size={13} />
                      <span>{item.due_date}</span>
                    </span>
                  {/if}
                </div>
              </div>
              <div class="nk-mine-item-actions">
                {#if item.status !== "done"}
                  <button
                    type="button"
                    class="nk-button nk-mine-action-btn"
                    data-testid={`mine-complete-${item.task_uid}`}
                    onclick={() => void completeInPlace(item)}
                  >
                    <Icon name="check" size={14} />
                    <span>{t("task.status.done")}</span>
                  </button>
                {/if}
                <button
                  type="button"
                  class="nk-button nk-mine-action-btn"
                  onclick={() => onNavigate(`/projects/${item.project_uid}/tasks`)}
                >
                  <span>{t("project.tab.tasks")}</span>
                  <Icon name="chevron-right" size={14} />
                </button>
              </div>
            </li>
          {/each}
        </ul>
      {/if}
    </div>

    <section class="liquid-glass nk-mine-panel nk-stagger" style="--stagger-i: 1;" use:liquidGlass data-testid="mine-pending-approvals">
      <div class="nk-mine-panel-head">
        <Icon name="shield" size={17} />
        <h2>
          {t("mine.pending_approvals.title")}
          (<span data-testid="mine-pending-approvals-count" class="nk-tabular">{pendingApprovalsCount}</span>)
        </h2>
      </div>
      {#if approvalErrMsg}
        <p class="nk-alert-error" role="alert" data-testid="mine-approval-error">{approvalErrMsg}</p>
      {/if}
      {#if approvalNotice}
        <p class="nk-alert-success" role="status" data-testid="mine-approval-notice">{approvalNotice}</p>
      {/if}
      {#if pendingApprovals.length === 0}
        <p class="nk-muted nk-mine-empty" data-testid="mine-pending-approvals-empty">
          {t("mine.pending_approvals.empty")}
        </p>
      {:else}
        <ul class="nk-mine-list">
          {#each pendingApprovals as item (item.approval_uid)}
            <li class="nk-mine-item" data-testid={`mine-approval-${item.approval_uid}`}>
              <div class="nk-mine-item-main">
                <div class="nk-mine-item-title-row">
                  <strong class="nk-mine-item-title">{item.plan_title}</strong>
                  {#if item.has_conflicts}
                    <span
                      class="liquid-glass-chip nk-mine-chip nk-mine-chip--danger"
                      data-testid={`mine-approval-conflict-${item.approval_uid}`}
                    >
                      {t("mine.pending_approvals.badge_conflict")}
                    </span>
                  {/if}
                  {#if item.is_expired}
                    <span
                      class="liquid-glass-chip nk-mine-chip nk-mine-chip--warning"
                      data-testid={`mine-approval-expired-${item.approval_uid}`}
                    >
                      {t("mine.pending_approvals.badge_expired")}
                    </span>
                  {/if}
                </div>
                <div class="nk-mine-item-meta nk-tabular">
                  {item.project_name} · {t("mine.pending_approvals.items_count", { count: item.active_items_count })} · {t("mine.pending_approvals.total_amount", { amount: String(item.total_amount) })} · {t("mine.pending_approvals.expires_at", { time: formatApprovalExpiry(item.expires_at_ms) })}
                </div>
              </div>
              <div class="nk-mine-item-actions">
                <button
                  type="button"
                  class="nk-button nk-mine-action-btn"
                  data-testid={`mine-approval-open-${item.approval_uid}`}
                  onclick={() => openPendingApproval(item)}
                >
                  <Icon name="external" size={14} />
                  <span>{t("mine.pending_approvals.open_btn")}</span>
                </button>
                <button
                  type="button"
                  class="nk-button liquid-glass-primary nk-mine-action-btn"
                  disabled={approvalBusyUid === item.approval_uid}
                  data-testid={`mine-approval-approve-${item.approval_uid}`}
                  onclick={() => void approvePendingItem(item)}
                >
                  <Icon name="check" size={14} />
                  <span>{t("mine.pending_approvals.approve_btn")}</span>
                </button>
                <button
                  type="button"
                  class="nk-button nk-button-danger nk-mine-action-btn"
                  disabled={approvalBusyUid === item.approval_uid}
                  data-testid={`mine-approval-reject-${item.approval_uid}`}
                  onclick={() => void rejectPendingItem(item)}
                >
                  <Icon name="close" size={14} />
                  <span>{t("mine.pending_approvals.reject_btn")}</span>
                </button>
              </div>
            </li>
          {/each}
        </ul>
      {/if}
    </section>

    <section class="liquid-glass nk-mine-panel nk-stagger" style="--stagger-i: 2;" use:liquidGlass data-testid="mine-agent-deliveries">
      <div class="nk-mine-panel-head">
        <Icon name="sparkles" size={17} />
        <h2>
          {t("mine.deliveries.title")}
          (<span data-testid="mine-agent-deliveries-count" class="nk-tabular">{pendingDeliveries.length}</span>)
        </h2>
      </div>
      {#if deliveryErrMsg}
        <p class="nk-alert-error" role="alert" data-testid="mine-delivery-error">{deliveryErrMsg}</p>
      {/if}
      {#if deliveryNotice}
        <p class="nk-alert-success" role="status" data-testid="mine-delivery-notice">{deliveryNotice}</p>
      {/if}
      {#if pendingDeliveries.length === 0}
        <p class="nk-muted nk-mine-empty" data-testid="mine-agent-deliveries-empty">
          {t("mine.deliveries.empty")}
        </p>
      {:else}
        <ul class="nk-mine-list">
          {#each pendingDeliveries as d (d.delivery_uid)}
            <li class="nk-mine-delivery-item" data-testid={`mine-delivery-${d.delivery_uid}`}>
              <div class="nk-mine-delivery-head">
                <div class="nk-mine-item-title-row">
                  <strong class="nk-mine-item-title">{d.task_title}</strong>
                  <span class="nk-muted nk-mine-meta-inline nk-tabular">
                    · {d.project_name} · {d.agent_name} ({d.channel}) · {`v${d.revision_no}`}
                  </span>
                </div>
                <div class="nk-mine-item-title-row">
                  <span
                    class={`liquid-glass-chip nk-mine-chip ${d.verification_passed ? "nk-mine-chip--success" : "nk-mine-chip--danger"}`}
                    data-testid={`mine-delivery-verified-${d.delivery_uid}`}
                    data-verified={d.verification_passed ? "true" : "false"}
                  >
                    {d.verification_passed
                      ? t("mine.deliveries.verified_badge")
                      : t("mine.deliveries.unverified_badge")}
                  </span>
                  {#if d.reviewer_takeover}
                    <span
                      class="liquid-glass-chip nk-mine-chip nk-mine-chip--warning"
                      data-testid={`mine-delivery-takeover-${d.delivery_uid}`}
                    >
                      {t("mine.deliveries.takeover_badge")}
                    </span>
                  {/if}
                </div>
              </div>

              <div class="nk-muted nk-mine-delivery-summary">{d.change_summary}</div>

              {#if d.deliverable_links.length > 0}
                <div class="nk-mine-links-row">
                  <span class="nk-muted nk-mine-links-label">
                    {t("mine.deliveries.links_label")}:
                  </span>
                  {#each d.deliverable_links as lnk (lnk.resource_uid)}
                    <button
                      type="button"
                      class="liquid-glass-chip nk-mine-link-pill"
                      data-testid={`mine-delivery-link-${d.delivery_uid}-${lnk.resource_uid}`}
                      onclick={() => onNavigate(buildDeliverablePath(d.project_uid, lnk))}
                    >
                      <Icon name={resourceIcon(lnk.resource_type)} size={13} />
                      <span>{lnk.label || lnk.resource_uid} ({lnk.resource_type})</span>
                    </button>
                  {/each}
                </div>
              {/if}

              <div class="nk-mine-delivery-actions">
                <label class="nk-sr-only" for={`mine-del-fb-${d.delivery_uid}`}>
                  {t("mine.deliveries.feedback_label")}
                </label>
                <input
                  id={`mine-del-fb-${d.delivery_uid}`}
                  class="nk-input nk-mine-feedback-input"
                  type="text"
                  placeholder={t("mine.deliveries.feedback_placeholder")}
                  data-testid={`mine-delivery-feedback-${d.delivery_uid}`}
                  bind:value={deliveryFeedbackDrafts[d.delivery_uid]}
                />
                <button
                  type="button"
                  class="nk-button liquid-glass-primary nk-mine-action-btn"
                  disabled={deliveryBusyUid === d.delivery_uid}
                  data-testid={`mine-delivery-approve-${d.delivery_uid}`}
                  onclick={() => void decideAgentDelivery(d, true)}
                >
                  <Icon name="check" size={14} />
                  <span>{t("mine.deliveries.approve_btn")}</span>
                </button>
                <button
                  type="button"
                  class="nk-button nk-button-danger nk-mine-action-btn"
                  disabled={deliveryBusyUid === d.delivery_uid}
                  data-testid={`mine-delivery-return-${d.delivery_uid}`}
                  onclick={() => void decideAgentDelivery(d, false)}
                >
                  <Icon name="refresh" size={14} />
                  <span>{t("mine.deliveries.return_btn")}</span>
                </button>
              </div>
            </li>
          {/each}
        </ul>
      {/if}
    </section>

    <div class="nk-mine-secondary-grid">
      <section class="liquid-glass liquid-glass--hover nk-spotlight nk-mine-panel" use:spotlight data-testid="mine-favorites">
        <div class="nk-mine-panel-head">
          <Icon name="star" size={16} />
          <h2>{t("mine.tab.favorites")} ({data.counts.favorites_accessible + data.counts.favorites_invalid})</h2>
        </div>
        {#if data.favorites.length === 0}
          <p class="nk-muted nk-mine-empty">{t("app.page.mine_empty")}</p>
        {:else}
          <ul class="nk-mine-compact-list">
            {#each data.favorites as fav (fav.project_uid)}
              <li data-testid={`mine-fav-${fav.project_uid}`}>
                {#if fav.accessible}
                  <button
                    type="button"
                    class="nk-mine-compact-btn"
                    onclick={() => onNavigate(`/projects/${fav.project_uid}`)}
                  >
                    <Icon name="star" size={14} filled={true} />
                    <span>{fav.project_name}</span>
                    <Icon name="chevron-right" size={14} class="nk-mine-push-right" />
                  </button>
                {:else}
                  <button
                    type="button"
                    class="nk-mine-compact-btn is-disabled"
                    disabled
                    aria-disabled="true"
                    data-testid={`mine-fav-invalid-${fav.project_uid}`}
                  >
                    <Icon name="alert" size={14} />
                    <span>{t("mine.fav.invalid")}</span>
                  </button>
                {/if}
              </li>
            {/each}
          </ul>
        {/if}
      </section>

      <section class="liquid-glass liquid-glass--hover nk-spotlight nk-mine-panel" use:spotlight data-testid="mine-recent">
        <div class="nk-mine-panel-head">
          <Icon name="clock" size={16} />
          <h2>{t("mine.tab.recent")} ({data.counts.recent_visits})</h2>
        </div>
        {#if data.recent_visits.length === 0}
          <p class="nk-muted nk-mine-empty">{t("app.page.mine_empty")}</p>
        {:else}
          <ul class="nk-mine-compact-list">
            {#each data.recent_visits as rec (rec.project_uid)}
              <li>
                <button
                  type="button"
                  class="nk-mine-compact-btn"
                  onclick={() => onNavigate(`/projects/${rec.project_uid}`)}
                >
                  <Icon name="folder" size={14} />
                  <span>{rec.project_name}</span>
                  <Icon name="chevron-right" size={14} class="nk-mine-push-right" />
                </button>
              </li>
            {/each}
          </ul>
        {/if}
      </section>

      <section class="liquid-glass liquid-glass--hover nk-spotlight nk-mine-panel" use:spotlight data-testid="mine-mentions">
        <div class="nk-mine-panel-head">
          <Icon name="bell" size={16} />
          <h2>{t("notif.kind.mention")} ({data.counts.mentions})</h2>
        </div>
        {#if data.mentions.length === 0}
          <p class="nk-muted nk-mine-empty">{t("app.page.mine_empty")}</p>
        {:else}
          <ul class="nk-mine-compact-list">
            {#each data.mentions as m (m.comment_uid)}
              <li class="nk-mine-mention-row">
                <strong>{m.author_name}</strong>
                <span class="nk-muted"> ({m.project_name}):</span>
                <span> {m.body_excerpt}</span>
              </li>
            {/each}
          </ul>
        {/if}
      </section>

      <section class="liquid-glass liquid-glass--hover nk-spotlight nk-mine-panel" use:spotlight data-testid="mine-ai-sessions">
        <div class="nk-mine-panel-head">
          <Icon name="sparkles" size={16} />
          <h2>{t("ai.mine.title")} ({aiSessions.length})</h2>
        </div>
        {#if aiSessions.length === 0}
          <p class="nk-muted nk-mine-empty">{t("ai.mine.empty")}</p>
        {:else}
          <ul class="nk-mine-compact-list">
            {#each aiSessions as s (s.session_uid)}
              <li class="nk-mine-row-split" data-testid={`mine-ai-session-${s.session_uid}`}>
                <div class="nk-mine-item-main">
                  <strong>{s.title.trim() || t("ai.sidebar.session_untitled")}</strong>
                  {#if s.draft_text.trim()}
                    <div class="nk-muted nk-mine-draft">{s.draft_text}</div>
                  {/if}
                </div>
                <button
                  type="button"
                  class="nk-button liquid-glass-ai nk-mine-action-btn"
                  data-testid={`mine-ai-resume-${s.session_uid}`}
                  onclick={() => handleResumeAiSession(s.session_uid)}
                >
                  <Icon name="sparkles" size={13} />
                  <span>{t("ai.mine.resume")}</span>
                </button>
              </li>
            {/each}
          </ul>
        {/if}
      </section>

      <section class="liquid-glass liquid-glass--hover nk-spotlight nk-mine-panel" use:spotlight data-testid="mine-ai-runs">
        <div class="nk-mine-panel-head">
          <Icon name="cpu" size={16} />
          <h2>{t("mine.ai_runs.title")} ({recentAiRuns.length})</h2>
        </div>
        {#if recentAiRuns.length === 0}
          <p class="nk-muted nk-mine-empty">{t("mine.ai_runs.empty")}</p>
        {:else}
          <ul class="nk-mine-compact-list">
            {#each recentAiRuns as r (r.run_uid)}
              <li class="nk-mine-row-split" data-testid={`mine-ai-run-${r.run_uid}`}>
                <div class="nk-mine-item-main">
                  <strong class="nk-mine-mono-sm">{r.run_uid}</strong>
                  <div class="nk-muted nk-mine-draft">
                    {runStatusLabel(t, r.status)} · {r.channel}
                  </div>
                </div>
                <button
                  type="button"
                  class="nk-button nk-mine-action-btn"
                  data-testid={`mine-ai-run-open-${r.run_uid}`}
                  onclick={() => onNavigate(buildRunDeepLink(r.project_uid, r.run_uid))}
                >
                  <span>{t("mine.ai_runs.open_btn")}</span>
                  <Icon name="external" size={13} />
                </button>
              </li>
            {/each}
          </ul>
        {/if}
      </section>
    </div>
  {/if}
</div>

<style>
  .nk-mine-root {
    display: flex;
    flex-direction: column;
    gap: 1rem;
    min-width: 0;
  }

  .nk-mine-err-bar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 0.75rem;
  }

  .nk-mine-home-bar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 0.65rem 1rem;
    padding: 0.7rem 1.05rem;
    border-radius: 1.15rem;
  }

  .nk-mine-home-label {
    display: inline-flex;
    align-items: center;
    gap: 0.4rem;
    font-size: 0.88rem;
  }

  .nk-mine-home-pills {
    display: inline-flex;
    flex-wrap: wrap;
    gap: 0.45rem;
  }

  .nk-mine-pill-btn {
    display: inline-flex;
    align-items: center;
    gap: 0.35rem;
    padding: 0.35rem 0.8rem;
    border-radius: 999px;
    font-size: 0.86rem;
  }

  .nk-mine-kpi-strip {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(7.6rem, 1fr));
    gap: 0.6rem;
  }

  .nk-mine-kpi-tab {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 0.28rem;
    padding: 0.72rem 0.85rem;
    border-radius: 1rem;
    cursor: pointer;
    text-align: left;
    color: var(--nk-text);
    font: inherit;
    min-width: 0;
    transition:
      transform 180ms var(--ease-spring, cubic-bezier(0.22, 1, 0.36, 1)),
      box-shadow 180ms ease;
  }

  .nk-mine-kpi-tab:hover {
    transform: translateY(-2px);
  }

  .nk-mine-kpi-tab.is-active {
    box-shadow:
      inset 0 0 0 1.5px rgba(56, 189, 248, 0.7),
      0 6px 18px rgba(56, 189, 248, 0.16);
    background: linear-gradient(135deg, rgba(56, 189, 248, 0.16), rgba(45, 212, 191, 0.1));
  }

  .nk-mine-kpi-tab.is-danger .nk-mine-kpi-num,
  .nk-mine-kpi-tab.is-danger .nk-mine-kpi-top {
    color: #b91c1c;
  }

  :global(html[data-theme="dark"]) .nk-mine-kpi-tab.is-danger .nk-mine-kpi-num,
  :global(html[data-theme="dark"]) .nk-mine-kpi-tab.is-danger .nk-mine-kpi-top {
    color: #fca5a5;
  }

  .nk-mine-kpi-tab.is-warning .nk-mine-kpi-num,
  .nk-mine-kpi-tab.is-warning .nk-mine-kpi-top {
    color: #92400e;
  }

  :global(html[data-theme="dark"]) .nk-mine-kpi-tab.is-warning .nk-mine-kpi-num,
  :global(html[data-theme="dark"]) .nk-mine-kpi-tab.is-warning .nk-mine-kpi-top {
    color: #fcd34d;
  }

  .nk-mine-kpi-top {
    display: flex;
    width: 100%;
    align-items: center;
    justify-content: space-between;
    gap: 0.35rem;
    color: var(--nk-text-muted);
  }

  .nk-mine-kpi-num {
    font-size: 1.25rem;
    font-weight: 700;
    line-height: 1.1;
    color: var(--nk-text);
  }

  .nk-mine-kpi-label {
    font-size: 0.78rem;
    font-weight: 500;
    color: var(--nk-text-muted);
    line-height: 1.25;
    overflow-wrap: anywhere;
  }

  .nk-mine-panel {
    border-radius: 1.25rem;
    padding: 1.15rem 1.25rem;
    min-width: 0;
  }

  .nk-mine-panel-head {
    display: flex;
    align-items: center;
    gap: 0.5rem;
    margin-bottom: 0.75rem;
    color: var(--nk-text);
  }

  .nk-mine-panel-head h2 {
    margin: 0;
    font-size: 1rem;
    font-weight: 650;
    letter-spacing: -0.01em;
  }

  .nk-mine-empty {
    margin: 0;
    padding: 0.5rem 0;
  }

  .nk-mine-list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
  }

  .nk-mine-item {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 0.65rem 1rem;
    padding: 0.78rem 0.55rem;
    border-radius: 0.75rem;
    transition: background-color 150ms ease;
  }

  .nk-mine-item + .nk-mine-item {
    border-top: 1px solid rgba(148, 163, 184, 0.14);
    border-top-left-radius: 0;
    border-top-right-radius: 0;
  }

  .nk-mine-item:hover {
    background: rgba(148, 163, 184, 0.08);
  }

  .nk-mine-delivery-item {
    display: flex;
    flex-direction: column;
    gap: 0.55rem;
    padding: 0.85rem 0.55rem;
    border-radius: 0.75rem;
    transition: background-color 150ms ease;
  }

  .nk-mine-delivery-item + .nk-mine-delivery-item {
    border-top: 1px solid rgba(148, 163, 184, 0.14);
    border-top-left-radius: 0;
    border-top-right-radius: 0;
  }

  .nk-mine-delivery-item:hover {
    background: rgba(148, 163, 184, 0.06);
  }

  .nk-mine-delivery-head {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 0.5rem;
  }

  .nk-mine-item-main {
    flex: 1 1 12rem;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 0.25rem;
  }

  .nk-mine-item-title-row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.4rem;
  }

  .nk-mine-item-title {
    color: var(--nk-text);
    overflow-wrap: anywhere;
  }

  .nk-mine-parent,
  .nk-mine-meta-inline {
    font-size: 0.84rem;
  }

  .nk-mine-item-meta {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.4rem 0.85rem;
    font-size: 0.83rem;
    color: var(--nk-text-muted);
  }

  .nk-mine-meta-piece {
    display: inline-flex;
    align-items: center;
    gap: 0.28rem;
  }

  .nk-mine-item-actions {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.45rem;
  }

  .nk-mine-action-btn {
    display: inline-flex;
    align-items: center;
    gap: 0.32rem;
    padding: 0.35rem 0.72rem;
    font-size: 0.84rem;
  }

  .nk-mine-delivery-summary {
    font-size: 0.89rem;
    line-height: 1.5;
    overflow-wrap: anywhere;
  }

  .nk-mine-links-row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.45rem;
  }

  .nk-mine-links-label {
    font-size: 0.82rem;
  }

  .nk-mine-link-pill {
    display: inline-flex;
    align-items: center;
    gap: 0.3rem;
    padding: 0.22rem 0.65rem;
    border-radius: 999px;
    font-size: 0.8rem;
    font-weight: 500;
    color: var(--nk-text);
    cursor: pointer;
    font-family: inherit;
  }

  .nk-mine-delivery-actions {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.5rem;
  }

  .nk-mine-feedback-input {
    flex: 1 1 12rem;
    min-width: 0;
  }

  .nk-mine-secondary-grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(16.5rem, 1fr));
    gap: 1rem;
  }

  .nk-mine-compact-list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 0.2rem;
  }

  .nk-mine-compact-btn {
    width: 100%;
    display: flex;
    align-items: center;
    gap: 0.45rem;
    padding: 0.48rem 0.55rem;
    border: none;
    border-radius: 0.65rem;
    background: transparent;
    color: var(--nk-text);
    font: inherit;
    font-size: 0.9rem;
    font-weight: 500;
    text-align: left;
    cursor: pointer;
    transition: background-color 150ms ease;
  }

  .nk-mine-compact-btn:hover:not(:disabled) {
    background: rgba(148, 163, 184, 0.1);
  }

  .nk-mine-compact-btn.is-disabled {
    opacity: 0.6;
    cursor: not-allowed;
  }

  .nk-mine-compact-btn :global(.nk-mine-push-right) {
    margin-left: auto;
    color: var(--nk-text-muted);
  }

  .nk-mine-mention-row {
    padding: 0.5rem 0.35rem;
    font-size: 0.88rem;
    overflow-wrap: anywhere;
  }

  .nk-mine-mention-row + .nk-mine-mention-row {
    border-top: 1px solid rgba(148, 163, 184, 0.12);
  }

  .nk-mine-row-split {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 0.5rem;
    padding: 0.48rem 0.35rem;
  }

  .nk-mine-row-split + .nk-mine-row-split {
    border-top: 1px solid rgba(148, 163, 184, 0.12);
  }

  .nk-mine-draft {
    font-size: 0.82rem;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .nk-mine-mono-sm {
    font-family: var(--nk-font-mono);
    font-size: 0.82rem;
    word-break: break-all;
  }

  .nk-mine-chip {
    display: inline-flex;
    align-items: center;
    padding: 0.1rem 0.5rem;
    border-radius: 999px;
    font-size: 0.74rem;
    font-weight: 600;
    white-space: nowrap;
  }

  .nk-mine-chip--success {
    color: #0f766e;
    background: rgba(45, 212, 191, 0.16);
  }

  .nk-mine-chip--warning {
    color: #92400e;
    background: rgba(251, 191, 36, 0.2);
  }

  .nk-mine-chip--danger {
    color: #b91c1c;
    background: rgba(248, 113, 113, 0.18);
  }

  .nk-mine-chip--neutral {
    color: var(--nk-text-muted);
    background: rgba(148, 163, 184, 0.14);
  }

  :global(html[data-theme="dark"]) .nk-mine-chip--success {
    color: #5eead4;
  }
  :global(html[data-theme="dark"]) .nk-mine-chip--warning {
    color: #fcd34d;
  }
  :global(html[data-theme="dark"]) .nk-mine-chip--danger {
    color: #fca5a5;
  }

  .nk-tabular {
    font-variant-numeric: tabular-nums;
  }

  .nk-sr-only {
    position: absolute;
    width: 1px;
    height: 1px;
    padding: 0;
    margin: -1px;
    overflow: hidden;
    clip: rect(0, 0, 0, 0);
    white-space: nowrap;
    border: 0;
  }

  @media (max-width: 640px) {
    .nk-mine-kpi-strip {
      grid-template-columns: repeat(2, minmax(0, 1fr));
      gap: 0.5rem;
    }

    .nk-mine-panel {
      padding: 0.95rem 0.95rem;
      border-radius: 1rem;
    }
  }
</style>

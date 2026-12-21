<script lang="ts">
  import { onMount } from "svelte";
  import { apiRequest } from "../api/client";
  import { buildPlanDeepLink, formatApprovalError } from "../ai/approvalHelpers";
  import { buildRunDeepLink, runStatusLabel, type AiRunDetail } from "../ai/executionHelpers";
  import type { Locale } from "../i18n/index";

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
    <p class="nk-muted">{t("system.status.loading")}</p>
  {:else if errMsg}
    <div class="nk-error" role="alert">
      {errMsg}
      <button type="button" class="nk-button" onclick={() => void loadMine()}>
        {t("ui.state.retry")}
      </button>
    </div>
  {:else if data}
    <div class="nk-row" style="gap: 0.5rem; flex-wrap: wrap; margin-bottom: 1rem;">
      <span class="nk-muted">{t("app.tools.default_home_label")}:</span>
      <button
        type="button"
        class="nk-button"
        aria-pressed={data.default_home === "projects"}
        data-testid="mine-home-projects"
        onclick={() => void changeDefaultHome("projects")}
      >
        {t("app.tools.default_home_projects")}
      </button>
      <button
        type="button"
        class="nk-button"
        aria-pressed={data.default_home === "mine"}
        data-testid="mine-home-mine"
        onclick={() => void changeDefaultHome("mine")}
      >
        {t("app.tools.default_home_mine")}
      </button>
    </div>

    <div class="nk-row" style="gap: 0.5rem; flex-wrap: wrap; margin-bottom: 1rem;" role="tablist">
      <button type="button" role="tab" class="nk-button" aria-selected={activeTab === "today"} data-testid="mine-tab-today" onclick={() => (activeTab = "today")}>
        {t("mine.tab.today")} ({data.counts.today})
      </button>
      <button type="button" role="tab" class="nk-button" aria-selected={activeTab === "overdue"} data-testid="mine-tab-overdue" onclick={() => (activeTab = "overdue")}>
        {t("progress.metric.overdue")} ({data.counts.overdue})
      </button>
      <button type="button" role="tab" class="nk-button" aria-selected={activeTab === "due_soon"} data-testid="mine-tab-due-soon" onclick={() => (activeTab = "due_soon")}>
        {t("progress.metric.due_soon")} ({data.counts.due_soon})
      </button>
      <button type="button" role="tab" class="nk-button" aria-selected={activeTab === "assigned"} data-testid="mine-tab-assigned" onclick={() => (activeTab = "assigned")}>
        {t("mine.tab.assigned")} ({data.counts.assigned_to_me})
      </button>
      <button type="button" role="tab" class="nk-button" aria-selected={activeTab === "subtasks"} data-testid="mine-tab-subtasks" onclick={() => (activeTab = "subtasks")}>
        {t("mine.tab.subtasks")} ({data.counts.my_subtasks})
      </button>
      <button type="button" role="tab" class="nk-button" aria-selected={activeTab === "created"} data-testid="mine-tab-created" onclick={() => (activeTab = "created")}>
        {t("mine.tab.created")} ({data.counts.created_by_me})
      </button>
      <button type="button" role="tab" class="nk-button" aria-selected={activeTab === "done"} data-testid="mine-tab-done" onclick={() => (activeTab = "done")}>
        {t("mine.tab.done")} ({data.counts.completed_by_me})
      </button>
    </div>

    <div class="nk-card" style="margin-bottom: 1rem;" data-testid="mine-task-list">
      {#if currentList.length === 0}
        <p class="nk-muted">{t("app.page.mine_empty")}</p>
      {:else}
        <ul style="list-style: none; padding: 0; margin: 0; display: grid; gap: 0.5rem;">
          {#each currentList as item (item.task_uid)}
            <li
              class="nk-row"
              style="justify-content: space-between; align-items: center; padding: 0.5rem; border: 1px solid var(--nk-border, #d1d5db); border-radius: 6px;"
              data-testid={`mine-task-${item.task_uid}`}
            >
              <div>
                <strong>{item.title}</strong>
                {#if item.parent_title}
                  <span class="nk-muted"> ({item.parent_title})</span>
                {/if}
                <div class="nk-muted" style="font-size: 0.85rem;">
                  {item.project_name}{item.due_date ? ` · ${item.due_date}` : ""}
                </div>
              </div>
              <div class="nk-row" style="gap: 0.5rem;">
                {#if item.status !== "done"}
                  <button
                    type="button"
                    class="nk-button"
                    data-testid={`mine-complete-${item.task_uid}`}
                    onclick={() => void completeInPlace(item)}
                  >
                    {t("task.status.done")}
                  </button>
                {/if}
                <button
                  type="button"
                  class="nk-button"
                  onclick={() => onNavigate(`/projects/${item.project_uid}/tasks`)}
                >
                  {t("project.tab.tasks")}
                </button>
              </div>
            </li>
          {/each}
        </ul>
      {/if}
    </div>

    <section class="nk-card" style="margin-bottom: 1rem;" data-testid="mine-pending-approvals">
      <h2>
        {t("mine.pending_approvals.title")}
        (<span data-testid="mine-pending-approvals-count">{pendingApprovalsCount}</span>)
      </h2>
      {#if approvalErrMsg}
        <p class="nk-alert-error" role="alert" data-testid="mine-approval-error">{approvalErrMsg}</p>
      {/if}
      {#if approvalNotice}
        <p class="nk-alert-success" role="status" data-testid="mine-approval-notice">{approvalNotice}</p>
      {/if}
      {#if pendingApprovals.length === 0}
        <p class="nk-muted" data-testid="mine-pending-approvals-empty">
          {t("mine.pending_approvals.empty")}
        </p>
      {:else}
        <ul style="list-style: none; padding: 0; margin: 0; display: grid; gap: 0.6rem;">
          {#each pendingApprovals as item (item.approval_uid)}
            <li
              class="nk-row"
              style="justify-content: space-between; align-items: center; padding: 0.6rem; border: 1px solid var(--nk-border, #cbd5e1); border-radius: 6px; gap: 0.6rem;"
              data-testid={`mine-approval-${item.approval_uid}`}
            >
              <div style="min-width: 12rem; flex: 1 1 auto;">
                <div class="nk-row" style="gap: 0.4rem; align-items: center;">
                  <strong>{item.plan_title}</strong>
                  {#if item.has_conflicts}
                    <span
                      style="display: inline-block; padding: 0.1rem 0.45rem; border-radius: 999px; font-size: 0.78rem; font-weight: 600; background: #fef2f2; color: #b91c1c; border: 1px solid #fecaca;"
                      data-testid={`mine-approval-conflict-${item.approval_uid}`}
                    >
                      {t("mine.pending_approvals.badge_conflict")}
                    </span>
                  {/if}
                  {#if item.is_expired}
                    <span
                      style="display: inline-block; padding: 0.1rem 0.45rem; border-radius: 999px; font-size: 0.78rem; font-weight: 600; background: #fffbeb; color: #92400e; border: 1px solid #f59e0b;"
                      data-testid={`mine-approval-expired-${item.approval_uid}`}
                    >
                      {t("mine.pending_approvals.badge_expired")}
                    </span>
                  {/if}
                </div>
                <div class="nk-muted" style="font-size: 0.85rem;">
                  {item.project_name} · {t("mine.pending_approvals.items_count", { count: item.active_items_count })} · {t("mine.pending_approvals.total_amount", { amount: String(item.total_amount) })} · {t("mine.pending_approvals.expires_at", { time: formatApprovalExpiry(item.expires_at_ms) })}
                </div>
              </div>
              <div class="nk-row" style="gap: 0.45rem;">
                <button
                  type="button"
                  class="nk-button"
                  data-testid={`mine-approval-open-${item.approval_uid}`}
                  onclick={() => openPendingApproval(item)}
                >
                  {t("mine.pending_approvals.open_btn")}
                </button>
                <button
                  type="button"
                  class="nk-button nk-button-primary"
                  disabled={approvalBusyUid === item.approval_uid}
                  data-testid={`mine-approval-approve-${item.approval_uid}`}
                  onclick={() => void approvePendingItem(item)}
                >
                  {t("mine.pending_approvals.approve_btn")}
                </button>
                <button
                  type="button"
                  class="nk-button nk-button-danger"
                  disabled={approvalBusyUid === item.approval_uid}
                  data-testid={`mine-approval-reject-${item.approval_uid}`}
                  onclick={() => void rejectPendingItem(item)}
                >
                  {t("mine.pending_approvals.reject_btn")}
                </button>
              </div>
            </li>
          {/each}
        </ul>
      {/if}
    </section>

    <section class="nk-card" style="margin-bottom: 1rem;" data-testid="mine-agent-deliveries">
      <h2>
        {t("mine.deliveries.title")}
        (<span data-testid="mine-agent-deliveries-count">{pendingDeliveries.length}</span>)
      </h2>
      {#if deliveryErrMsg}
        <p class="nk-alert-error" role="alert" data-testid="mine-delivery-error">{deliveryErrMsg}</p>
      {/if}
      {#if deliveryNotice}
        <p class="nk-alert-success" role="status" data-testid="mine-delivery-notice">{deliveryNotice}</p>
      {/if}
      {#if pendingDeliveries.length === 0}
        <p class="nk-muted" data-testid="mine-agent-deliveries-empty">
          {t("mine.deliveries.empty")}
        </p>
      {:else}
        <ul style="list-style: none; padding: 0; margin: 0; display: grid; gap: 0.65rem;">
          {#each pendingDeliveries as d (d.delivery_uid)}
            <li
              style="padding: 0.7rem; border: 1px solid var(--nk-border, #cbd5e1); border-radius: 6px; display: flex; flex-direction: column; gap: 0.5rem;"
              data-testid={`mine-delivery-${d.delivery_uid}`}
            >
              <div class="nk-row" style="justify-content: space-between; align-items: center;">
                <div class="nk-row" style="gap: 0.4rem;">
                  <strong>{d.task_title}</strong>
                  <span class="nk-muted">
                    · {d.project_name} · {d.agent_name} ({d.channel}) · {`v${d.revision_no}`}
                  </span>
                </div>
                <div class="nk-row" style="gap: 0.35rem;">
                  <span
                    style={d.verification_passed
                      ? "display: inline-block; padding: 0.12rem 0.5rem; border-radius: 999px; font-size: 0.8rem; font-weight: 600; background: var(--nk-success-bg); color: var(--nk-success); border: 1px solid #bbf7d0;"
                      : "display: inline-block; padding: 0.12rem 0.5rem; border-radius: 999px; font-size: 0.8rem; font-weight: 600; background: var(--nk-danger-bg); color: var(--nk-danger); border: 1px solid #fecaca;"}
                    data-testid={`mine-delivery-verified-${d.delivery_uid}`}
                    data-verified={d.verification_passed ? "true" : "false"}
                  >
                    {d.verification_passed
                      ? t("mine.deliveries.verified_badge")
                      : t("mine.deliveries.unverified_badge")}
                  </span>
                  {#if d.reviewer_takeover}
                    <span
                      style="display: inline-block; padding: 0.12rem 0.5rem; border-radius: 999px; font-size: 0.8rem; font-weight: 600; background: #fffbeb; color: #92400e; border: 1px solid #f59e0b;"
                      data-testid={`mine-delivery-takeover-${d.delivery_uid}`}
                    >
                      {t("mine.deliveries.takeover_badge")}
                    </span>
                  {/if}
                </div>
              </div>

              <div class="nk-muted" style="font-size: 0.9rem;">{d.change_summary}</div>

              {#if d.deliverable_links.length > 0}
                <div class="nk-row" style="gap: 0.5rem;">
                  <span class="nk-muted" style="font-size: 0.85rem;">
                    {t("mine.deliveries.links_label")}:
                  </span>
                  {#each d.deliverable_links as lnk (lnk.resource_uid)}
                    <button
                      type="button"
                      class="nk-button-link"
                      data-testid={`mine-delivery-link-${d.delivery_uid}-${lnk.resource_uid}`}
                      onclick={() => onNavigate(buildDeliverablePath(d.project_uid, lnk))}
                    >
                      {lnk.label || lnk.resource_uid} ({lnk.resource_type})
                    </button>
                  {/each}
                </div>
              {/if}

              <div class="nk-row" style="gap: 0.5rem; align-items: center;">
                <label class="nk-sr-only" for={`mine-del-fb-${d.delivery_uid}`}>
                  {t("mine.deliveries.feedback_label")}
                </label>
                <input
                  id={`mine-del-fb-${d.delivery_uid}`}
                  class="nk-input"
                  style="flex: 1; min-width: 12rem;"
                  type="text"
                  placeholder={t("mine.deliveries.feedback_placeholder")}
                  data-testid={`mine-delivery-feedback-${d.delivery_uid}`}
                  bind:value={deliveryFeedbackDrafts[d.delivery_uid]}
                />
                <button
                  type="button"
                  class="nk-button nk-button-primary"
                  disabled={deliveryBusyUid === d.delivery_uid}
                  data-testid={`mine-delivery-approve-${d.delivery_uid}`}
                  onclick={() => void decideAgentDelivery(d, true)}
                >
                  {t("mine.deliveries.approve_btn")}
                </button>
                <button
                  type="button"
                  class="nk-button nk-button-danger"
                  disabled={deliveryBusyUid === d.delivery_uid}
                  data-testid={`mine-delivery-return-${d.delivery_uid}`}
                  onclick={() => void decideAgentDelivery(d, false)}
                >
                  {t("mine.deliveries.return_btn")}
                </button>
              </div>
            </li>
          {/each}
        </ul>
      {/if}
    </section>

    <div style="display: grid; grid-template-columns: repeat(auto-fit, minmax(16rem, 1fr)); gap: 1rem;">
      <section class="nk-card" data-testid="mine-favorites">
        <h2>{t("mine.tab.favorites")} ({data.counts.favorites_accessible + data.counts.favorites_invalid})</h2>
        {#if data.favorites.length === 0}
          <p class="nk-muted">{t("app.page.mine_empty")}</p>
        {:else}
          <ul style="list-style: none; padding: 0; margin: 0; display: grid; gap: 0.5rem;">
            {#each data.favorites as fav (fav.project_uid)}
              <li data-testid={`mine-fav-${fav.project_uid}`}>
                {#if fav.accessible}
                  <button
                    type="button"
                    class="nk-button"
                    onclick={() => onNavigate(`/projects/${fav.project_uid}`)}
                  >
                    {fav.project_name}
                  </button>
                {:else}
                  <button
                    type="button"
                    class="nk-button"
                    disabled
                    aria-disabled="true"
                    data-testid={`mine-fav-invalid-${fav.project_uid}`}
                  >
                    {t("mine.fav.invalid")}
                  </button>
                {/if}
              </li>
            {/each}
          </ul>
        {/if}
      </section>

      <section class="nk-card" data-testid="mine-recent">
        <h2>{t("mine.tab.recent")} ({data.counts.recent_visits})</h2>
        {#if data.recent_visits.length === 0}
          <p class="nk-muted">{t("app.page.mine_empty")}</p>
        {:else}
          <ul style="list-style: none; padding: 0; margin: 0; display: grid; gap: 0.5rem;">
            {#each data.recent_visits as rec (rec.project_uid)}
              <li>
                <button
                  type="button"
                  class="nk-button"
                  onclick={() => onNavigate(`/projects/${rec.project_uid}`)}
                >
                  {rec.project_name}
                </button>
              </li>
            {/each}
          </ul>
        {/if}
      </section>

      <section class="nk-card" data-testid="mine-mentions">
        <h2>{t("notif.kind.mention")} ({data.counts.mentions})</h2>
        {#if data.mentions.length === 0}
          <p class="nk-muted">{t("app.page.mine_empty")}</p>
        {:else}
          <ul style="list-style: none; padding: 0; margin: 0; display: grid; gap: 0.5rem;">
            {#each data.mentions as m (m.comment_uid)}
              <li>
                <strong>{m.author_name}</strong> ({m.project_name}): {m.body_excerpt}
              </li>
            {/each}
          </ul>
        {/if}
      </section>

      <section class="nk-card" data-testid="mine-ai-sessions">
        <h2>{t("ai.mine.title")} ({aiSessions.length})</h2>
        {#if aiSessions.length === 0}
          <p class="nk-muted">{t("ai.mine.empty")}</p>
        {:else}
          <ul style="list-style: none; padding: 0; margin: 0; display: grid; gap: 0.5rem;">
            {#each aiSessions as s (s.session_uid)}
              <li
                class="nk-row"
                style="justify-content: space-between; align-items: center; gap: 0.5rem;"
                data-testid={`mine-ai-session-${s.session_uid}`}
              >
                <div>
                  <strong>{s.title.trim() || t("ai.sidebar.session_untitled")}</strong>
                  {#if s.draft_text.trim()}
                    <div class="nk-muted" style="font-size: 0.85rem;">{s.draft_text}</div>
                  {/if}
                </div>
                <button
                  type="button"
                  class="nk-button"
                  data-testid={`mine-ai-resume-${s.session_uid}`}
                  onclick={() => handleResumeAiSession(s.session_uid)}
                >
                  {t("ai.mine.resume")}
                </button>
              </li>
            {/each}
          </ul>
        {/if}
      </section>
      <section class="nk-card" data-testid="mine-ai-runs">
        <h2>{t("mine.ai_runs.title")} ({recentAiRuns.length})</h2>
        {#if recentAiRuns.length === 0}
          <p class="nk-muted">{t("mine.ai_runs.empty")}</p>
        {:else}
          <ul style="list-style: none; padding: 0; margin: 0; display: grid; gap: 0.5rem;">
            {#each recentAiRuns as r (r.run_uid)}
              <li
                class="nk-row"
                style="justify-content: space-between; align-items: center; gap: 0.5rem;"
                data-testid={`mine-ai-run-${r.run_uid}`}
              >
                <div>
                  <strong>{r.run_uid}</strong>
                  <div class="nk-muted" style="font-size: 0.85rem;">
                    {runStatusLabel(t, r.status)} · {r.channel}
                  </div>
                </div>
                <button
                  type="button"
                  class="nk-button"
                  data-testid={`mine-ai-run-open-${r.run_uid}`}
                  onclick={() => onNavigate(buildRunDeepLink(r.project_uid, r.run_uid))}
                >
                  {t("mine.ai_runs.open_btn")}
                </button>
              </li>
            {/each}
          </ul>
        {/if}
      </section>
    </div>
  {/if}
</div>

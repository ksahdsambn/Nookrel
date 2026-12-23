<script lang="ts">
  import { onMount } from "svelte";
  import { apiRequest, type ApiError } from "../api/client";
  import type { Locale } from "../i18n/index";
  import Icon from "../ui/Icon.svelte";
  import { uiText } from "./types";

  type Translator = (id: string, params?: Record<string, string | number | Date>) => string;

  interface AssignableAgent {
    subject_uid: string;
    subject_kind: "human" | "agent";
    display_name: string;
    role: string;
  }

  interface DuplicateTaskCandidate {
    task_uid: string;
    title: string;
    status: string;
    execution_state?: string | null;
  }

  interface DispatchPreflightReport {
    has_min_permissions: boolean;
    missing_categories: string[];
    recently_connected: boolean;
    last_connected_at_ms: number | null;
    offline_warning: boolean;
    duplicate_tasks: DuplicateTaskCandidate[];
  }

  interface DeliverableLink {
    resource_type: string;
    resource_uid: string;
    label: string;
    version?: number | null;
  }

  interface AgentDeliveryRecord {
    delivery_uid: string;
    dispatch_uid: string;
    task_uid: string;
    project_uid: string;
    agent_uid: string;
    revision_no: number;
    channel: string;
    deliverable_links: DeliverableLink[];
    change_summary: string;
    verification_passed: boolean;
    status: string;
    effective_reviewer_uid?: string | null;
    reviewer_takeover: boolean;
    decided_by_uid?: string | null;
    review_feedback: string;
    reviewed_at_ms?: number | null;
    created_at_ms: number;
  }

  interface AgentDispatchDetail {
    dispatch_uid: string;
    task_uid: string;
    project_uid: string;
    title: string;
    agent_uid: string;
    agent_name: string;
    assigner_user_uid: string;
    goal: string;
    due_at_ms: number | null;
    allowed_resources: string[];
    required_categories: string[];
    delivery_requirements: string;
    dedupe_key: string | null;
    task_status: string;
    is_cancelled: boolean;
    execution_state: string;
    lease_generation: number;
    lease_channel: string | null;
    lease_holder_id: string | null;
    lease_expires_at_ms: number | null;
    remind_count: number;
    last_reminded_at_ms: number | null;
    progress_percent?: number;
    last_progress_summary?: string;
    last_progress_at_ms?: number | null;
    blocked_reason?: string;
    blocked_next_step?: string;
    failure_code?: string;
    pending_approval_uid?: string | null;
    approval_paused_at_ms?: number | null;
    allow_auto_complete?: boolean;
    latest_delivery_uid?: string | null;
    latest_delivery?: AgentDeliveryRecord | null;
    deliveries_count?: number;
    created_at_ms: number;
    updated_at_ms: number;
  }

  const REQUIRED_CATEGORIES = ["tasks", "docs", "tables", "workbooks", "files"] as const;

  let {
    t,
    locale = "zh-CN",
    projectUid,
    canWrite = true,
    assignables = [],
    onDispatched,
  }: {
    t: Translator;
    locale?: Locale;
    projectUid: string;
    canWrite?: boolean;
    assignables?: AssignableAgent[];
    onDispatched?: () => void;
  } = $props();

  let fetchedMembers = $state<AssignableAgent[]>([]);
  let dispatches = $state<AgentDispatchDetail[]>([]);
  let reassignDrafts = $state<Record<string, string>>({});

  // Form fields
  let selectedAgentUid = $state("");
  let title = $state("");
  let goal = $state("");
  let dueDate = $state("");
  let allowedResourcesInput = $state("");
  let requiredCategories = $state<string[]>(["tasks"]);
  let deliveryRequirements = $state("");
  let dedupeKey = $state("");
  let allowAutoComplete = $state(false);
  let confirmDuplicate = $state(false);
  let showAdvanced = $state(false);
  let deliveryFeedbackDrafts = $state<Record<string, string>>({});
  let deliveryHistories = $state<Record<string, AgentDeliveryRecord[]>>({});
  let openHistoryTasks = $state<Record<string, boolean>>({});

  // Preflight & feedback state
  let preflight = $state<DispatchPreflightReport | null>(null);
  let submitMissingPerms = $state<string[]>([]);
  let submitDuplicates = $state<DuplicateTaskCandidate[]>([]);
  let busy = $state(false);
  let errorMsg = $state<string | null>(null);
  let infoMsg = $state<string | null>(null);

  const allAssignables = $derived.by(() => {
    return assignables.length > 0 ? assignables : fetchedMembers;
  });

  const agentOptions = $derived.by(() => {
    return allAssignables.filter((a) => a.subject_kind === "agent");
  });

  const activeMissingPerms = $derived.by(() => {
    if (submitMissingPerms.length > 0) return submitMissingPerms;
    if (preflight && !preflight.has_min_permissions) return preflight.missing_categories;
    return [];
  });

  const activeDuplicates = $derived.by(() => {
    if (submitDuplicates.length > 0) return submitDuplicates;
    if (preflight && preflight.duplicate_tasks.length > 0) return preflight.duplicate_tasks;
    return [];
  });

  $effect(() => {
    const first = agentOptions[0];
    if (!selectedAgentUid && first) {
      selectedAgentUid = first.subject_uid;
    }
  });

  $effect(() => {
    if (dispatches.length === 0 || allAssignables.length === 0) return;
    let changed = false;
    const next = { ...reassignDrafts };
    for (const d of dispatches) {
      if (!next[d.task_uid]) {
        const candidate =
          allAssignables.find((a) => a.subject_uid !== d.agent_uid) ?? allAssignables[0];
        if (candidate) {
          next[d.task_uid] = candidate.subject_uid;
          changed = true;
        }
      }
    }
    if (changed) {
      reassignDrafts = next;
    }
  });

  function formatErr(err: unknown): string {
    if (err && typeof err === "object" && "code" in err) {
      const apiErr = err as ApiError;
      if (apiErr.code === "AGENT_MISSING_PERMISSIONS") {
        return t("tasks.dispatch.err_missing_perms");
      }
      if (apiErr.code === "DUPLICATE_AGENT_TASK") {
        return t("tasks.dispatch.err_duplicate");
      }
      const translated = t(apiErr.message_id);
      if (translated && translated !== apiErr.message_id) {
        return translated;
      }
      if (apiErr.message) {
        return apiErr.message;
      }
    }
    return t("system.error.internal");
  }

  function formatTs(ms: number | null | undefined): string {
    if (!ms) return t("tasks.dispatch.never_connected");
    try {
      return new Intl.DateTimeFormat(locale, {
        dateStyle: "short",
        timeStyle: "short",
      }).format(new Date(ms));
    } catch {
      return new Date(ms).toISOString();
    }
  }

  function baseStatusLabel(st: string): string {
    const key = `tasks.dispatch.base_${st}`;
    const translated = t(key);
    return translated === key ? st : translated;
  }

  function execStatusLabel(st: string): string {
    const key = `tasks.dispatch.exec_${st}`;
    const translated = t(key);
    return translated === key ? st : translated;
  }

  function execBadgeClass(st: string): string {
    if (st === "completed") return "nk-badge--success";
    if (st === "blocked" || st === "cancelled") return "nk-badge--danger";
    if (st === "waiting_approval" || st === "pending_review") return "nk-badge--warn";
    if (st === "running" || st === "claimed") return "nk-badge--accent";
    return "nk-badge--muted";
  }

  function deliveryStatusLabel(st: string): string {
    const key = `tasks.dispatch.delivery_status_${st}`;
    const translated = t(key);
    return translated === key ? st : translated;
  }

  function categoryLabel(cat: string): string {
    const key = `tasks.dispatch.cat_${cat}`;
    const translated = t(key);
    return translated === key ? cat : translated;
  }

  function parseAllowedResources(raw: string): string[] {
    return raw
      .split(/[\n,]+/)
      .map((s) => s.trim())
      .filter((s) => s.length > 0);
  }

  function parseDueAtMs(isoDate: string): number | null {
    const trimmed = isoDate.trim();
    if (!trimmed) return null;
    const ms = Date.parse(`${trimmed}T23:59:59Z`);
    return Number.isFinite(ms) ? ms : null;
  }

  function toggleCategory(cat: string): void {
    if (requiredCategories.includes(cat)) {
      requiredCategories = requiredCategories.filter((c) => c !== cat);
    } else {
      requiredCategories = [...requiredCategories, cat];
    }
    submitMissingPerms = [];
  }

  function buildPayload(includeConfirm: boolean): Record<string, unknown> {
    const payload: Record<string, unknown> = {
      agent_uid: selectedAgentUid,
      title: title.trim() || goal.trim().slice(0, 80),
      goal: goal.trim(),
      due_at_ms: parseDueAtMs(dueDate),
      allowed_resources: parseAllowedResources(allowedResourcesInput),
      required_categories: requiredCategories.length > 0 ? requiredCategories : ["tasks"],
      delivery_requirements: deliveryRequirements.trim(),
      dedupe_key: dedupeKey.trim() || null,
    };
    if (includeConfirm) {
      payload.confirm_duplicate = confirmDuplicate;
      payload.allow_auto_complete = allowAutoComplete;
    }
    return payload;
  }

  function extractDetailField<T>(err: ApiError, field: string): T | null {
    const root = err.details;
    if (!root || typeof root !== "object") return null;
    if (field in root && root[field] !== undefined) {
      return root[field] as T;
    }
    const nested = root.details;
    if (nested && typeof nested === "object" && field in nested) {
      return (nested as Record<string, unknown>)[field] as T;
    }
    return null;
  }

  async function loadDispatches(): Promise<void> {
    errorMsg = null;
    try {
      const res = await apiRequest<{ dispatches: AgentDispatchDetail[] }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/agent-dispatches`,
      );
      dispatches = res.dispatches;
    } catch (e) {
      errorMsg = formatErr(e);
    }
  }

  async function loadFallbackAgents(): Promise<void> {
    if (assignables.length > 0) return;
    try {
      const res = await apiRequest<{
        members: Array<{
          subject_uid: string;
          subject_kind: string;
          display_name?: string;
          username?: string;
          role: string;
        }>;
      }>(`/api/v1/projects/${encodeURIComponent(projectUid)}/members`);
      fetchedMembers = res.members.map((m) => ({
        subject_uid: m.subject_uid,
        subject_kind: m.subject_kind === "agent" ? ("agent" as const) : ("human" as const),
        display_name: m.display_name || m.username || m.subject_uid,
        role: m.role,
      }));
    } catch {
      // Ignore if caller lacks member list permission; assignables prop covers standard members
    }
  }

  async function runPreflight(): Promise<void> {
    if (!selectedAgentUid) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    submitMissingPerms = [];
    submitDuplicates = [];
    try {
      preflight = await apiRequest<DispatchPreflightReport>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/agent-dispatches/preflight`,
        {
          method: "POST",
          csrf: true,
          body: buildPayload(false),
        },
      );
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleSubmit(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    if (!selectedAgentUid || !goal.trim()) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    submitMissingPerms = [];
    submitDuplicates = [];
    try {
      await apiRequest<AgentDispatchDetail>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/agent-dispatches`,
        {
          method: "POST",
          csrf: true,
          body: buildPayload(true),
        },
      );
      infoMsg = t("tasks.dispatch.created_ok");
      preflight = null;
      confirmDuplicate = false;
      title = "";
      goal = "";
      dueDate = "";
      allowedResourcesInput = "";
      deliveryRequirements = "";
      dedupeKey = "";
      allowAutoComplete = false;
      await loadDispatches();
      onDispatched?.();
    } catch (e) {
      errorMsg = formatErr(e);
      if (e && typeof e === "object" && "code" in e) {
        const apiErr = e as ApiError;
        if (apiErr.code === "AGENT_MISSING_PERMISSIONS") {
          const missing = extractDetailField<string[]>(apiErr, "missing_categories");
          submitMissingPerms =
            Array.isArray(missing) && missing.length > 0 ? missing : [...requiredCategories];
        } else if (apiErr.code === "DUPLICATE_AGENT_TASK") {
          const dups = extractDetailField<DuplicateTaskCandidate[]>(apiErr, "duplicate_tasks");
          submitDuplicates =
            Array.isArray(dups) && dups.length > 0
              ? dups
              : [
                  {
                    task_uid: "",
                    title: title.trim() || goal.trim(),
                    status: "todo",
                    execution_state: "waiting_pickup",
                  },
                ];
        }
      }
    } finally {
      busy = false;
    }
  }

  async function handleRemind(taskUid: string): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      const updated = await apiRequest<AgentDispatchDetail>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/agent-dispatches/${encodeURIComponent(taskUid)}/remind`,
        { method: "POST", csrf: true, body: {} },
      );
      dispatches = dispatches.map((d) => (d.task_uid === updated.task_uid ? updated : d));
      infoMsg = t("tasks.dispatch.reminded_ok");
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleApprovalOutcome(
    taskUid: string,
    approvalUid: string,
    approved: boolean,
  ): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      const updated = await apiRequest<AgentDispatchDetail>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/agent-dispatches/${encodeURIComponent(taskUid)}/approval-outcome`,
        {
          method: "POST",
          csrf: true,
          body: {
            approval_uid: approvalUid,
            approved,
            reason: approved ? "" : t("tasks.dispatch.reject_default_reason"),
          },
        },
      );
      dispatches = dispatches.map((d) => (d.task_uid === updated.task_uid ? updated : d));
      infoMsg = t("tasks.dispatch.approval_resolved_ok");
      onDispatched?.();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleReassign(taskUid: string): Promise<void> {
    const targetUid = reassignDrafts[taskUid];
    if (!targetUid) return;
    const target = allAssignables.find((a) => a.subject_uid === targetUid);
    if (!target) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      const updated = await apiRequest<AgentDispatchDetail>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/agent-dispatches/${encodeURIComponent(taskUid)}/reassign`,
        {
          method: "POST",
          csrf: true,
          body: {
            new_assignee_uid: target.subject_uid,
            new_assignee_kind: target.subject_kind,
            reason: "",
          },
        },
      );
      dispatches = dispatches.map((d) => (d.task_uid === updated.task_uid ? updated : d));
      infoMsg = t("tasks.dispatch.reassigned_ok");
      onDispatched?.();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleCancelDispatch(taskUid: string): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      const updated = await apiRequest<AgentDispatchDetail>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/agent-dispatches/${encodeURIComponent(taskUid)}/cancel`,
        { method: "POST", csrf: true, body: { reason: "" } },
      );
      dispatches = dispatches.map((d) => (d.task_uid === updated.task_uid ? updated : d));
      infoMsg = t("tasks.dispatch.cancelled_ok");
      onDispatched?.();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function toggleDeliveryHistory(taskUid: string): Promise<void> {
    const nextOpen = !openHistoryTasks[taskUid];
    openHistoryTasks = { ...openHistoryTasks, [taskUid]: nextOpen };
    if (!nextOpen) return;
    try {
      const res = await apiRequest<{ deliveries: AgentDeliveryRecord[] }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/agent-dispatches/${encodeURIComponent(taskUid)}/deliveries`,
      );
      deliveryHistories = { ...deliveryHistories, [taskUid]: res.deliveries };
    } catch (e) {
      errorMsg = formatErr(e);
    }
  }

  async function handleDecideDelivery(
    taskUid: string,
    deliveryUid: string,
    approve: boolean,
  ): Promise<void> {
    const feedback = (deliveryFeedbackDrafts[taskUid] ?? "").trim();
    if (!approve && !feedback) {
      errorMsg = t("mine.deliveries.feedback_required");
      return;
    }
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      const action = approve ? "approve" : "return";
      const res = await apiRequest<{ dispatch: AgentDispatchDetail; delivery: AgentDeliveryRecord }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/agent-dispatches/${encodeURIComponent(taskUid)}/deliveries/${encodeURIComponent(deliveryUid)}/${action}`,
        { method: "POST", csrf: true, body: { feedback } },
      );
      dispatches = dispatches.map((d) => (d.task_uid === res.dispatch.task_uid ? res.dispatch : d));
      deliveryFeedbackDrafts = { ...deliveryFeedbackDrafts, [taskUid]: "" };
      infoMsg = approve
        ? t("mine.deliveries.approved_notice")
        : t("mine.deliveries.returned_notice");
      if (openHistoryTasks[taskUid]) {
        const hist = await apiRequest<{ deliveries: AgentDeliveryRecord[] }>(
          `/api/v1/projects/${encodeURIComponent(projectUid)}/agent-dispatches/${encodeURIComponent(taskUid)}/deliveries`,
        );
        deliveryHistories = { ...deliveryHistories, [taskUid]: hist.deliveries };
      }
      onDispatched?.();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  onMount(() => {
    void loadFallbackAgents();
    void loadDispatches();
  });
</script>

<section class="adp-root" data-testid="agent-dispatch-panel">
  <div class="adp-intro">
    <p class="nk-muted" style="margin: 0;">{t("tasks.dispatch.subtitle")}</p>
    <button
      type="button"
      class="nk-icon-btn nk-icon-btn--sm"
      disabled={busy}
      aria-label={t("tasks.dispatch.refresh_btn")}
      title={t("tasks.dispatch.refresh_btn")}
      data-testid="dispatch-refresh-btn"
      onclick={() => void loadDispatches()}
    >
      <Icon name="refresh" size={15} />
    </button>
  </div>

  {#if errorMsg}
    <div class="nk-alert-error" role="alert" data-testid="dispatch-error">{errorMsg}</div>
  {/if}
  {#if infoMsg}
    <div class="nk-alert-success" role="status" data-testid="dispatch-info">{infoMsg}</div>
  {/if}

  {#if canWrite}
    <div class="adp-form-card">
      <h3 class="adp-section-title">{t("tasks.dispatch.form_title")}</h3>
      {#if agentOptions.length === 0}
        <p class="nk-muted" style="margin: 0;">{t("tasks.dispatch.no_agents")}</p>
      {:else}
        <form onsubmit={(e) => void handleSubmit(e)} class="adp-form" data-testid="agent-dispatch-form">
          <div class="adp-grid-2">
            <div class="nk-field adp-field-compact">
              <label for="nk-disp-agent">{t("tasks.dispatch.agent_label")}</label>
              <select
                id="nk-disp-agent"
                class="nk-input"
                required
                data-testid="dispatch-agent-select"
                bind:value={selectedAgentUid}
                onchange={() => {
                  preflight = null;
                  submitMissingPerms = [];
                  submitDuplicates = [];
                }}
              >
                {#each agentOptions as ag (ag.subject_uid)}
                  <option value={ag.subject_uid}>{ag.display_name}</option>
                {/each}
              </select>
            </div>
            <div class="nk-field adp-field-compact">
              <label for="nk-disp-due">{t("tasks.dispatch.due_label")}</label>
              <input
                id="nk-disp-due"
                class="nk-input"
                type="date"
                data-testid="dispatch-due-input"
                bind:value={dueDate}
              />
            </div>
          </div>

          <div class="nk-field adp-field-compact">
            <label for="nk-disp-title">{t("tasks.dispatch.title_label")}</label>
            <input
              id="nk-disp-title"
              class="nk-input"
              type="text"
              required
              placeholder={uiText(locale, "简明描述需要完成的任务", "Brief task title")}
              data-testid="dispatch-title-input"
              bind:value={title}
            />
          </div>

          <div class="nk-field adp-field-compact">
            <label for="nk-disp-goal">{t("tasks.dispatch.goal_label")}</label>
            <textarea
              id="nk-disp-goal"
              class="nk-input"
              rows="2"
              required
              placeholder={uiText(locale, "说明期望目标与验收标准", "Describe expected outcome and criteria")}
              data-testid="dispatch-goal-input"
              bind:value={goal}
            ></textarea>
          </div>

          <!-- Progressive Disclosure for Technical Dispatch Settings -->
          <div class="adp-adv-wrap">
            <button
              type="button"
              class="adp-adv-toggle"
              aria-expanded={showAdvanced}
              data-testid="dispatch-advanced-toggle"
              onclick={() => (showAdvanced = !showAdvanced)}
            >
              <Icon name={showAdvanced ? "chevron-down" : "chevron-right"} size={14} />
              <span>{uiText(locale, "高级设置（权限、资源范围、交付与防重）", "Advanced options (permissions, resources, dedupe)")}</span>
            </button>

            {#if showAdvanced}
              <div class="adp-adv-body">
                <div class="nk-field adp-field-compact">
                  <span class="adp-sub-label">{t("tasks.dispatch.categories_label")}</span>
                  <div class="adp-cat-row">
                    {#each REQUIRED_CATEGORIES as cat (cat)}
                      <label class="adp-cat-chip">
                        <input
                          type="checkbox"
                          checked={requiredCategories.includes(cat)}
                          data-testid={`dispatch-cat-${cat}`}
                          onchange={() => toggleCategory(cat)}
                        />
                        <span>{categoryLabel(cat)}</span>
                      </label>
                    {/each}
                  </div>
                </div>

                <div class="nk-field adp-field-compact">
                  <label for="nk-disp-resources">{t("tasks.dispatch.resources_label")}</label>
                  <input
                    id="nk-disp-resources"
                    class="nk-input"
                    type="text"
                    data-testid="dispatch-resources-input"
                    bind:value={allowedResourcesInput}
                  />
                </div>

                <div class="nk-field adp-field-compact">
                  <label for="nk-disp-delivery">{t("tasks.dispatch.delivery_label")}</label>
                  <input
                    id="nk-disp-delivery"
                    class="nk-input"
                    type="text"
                    data-testid="dispatch-delivery-input"
                    bind:value={deliveryRequirements}
                  />
                </div>

                <div class="nk-field adp-field-compact">
                  <label for="nk-disp-dedupe">{t("tasks.dispatch.dedupe_label")}</label>
                  <input
                    id="nk-disp-dedupe"
                    class="nk-input"
                    type="text"
                    data-testid="dispatch-dedupe-input"
                    bind:value={dedupeKey}
                  />
                </div>

                <label class="adp-check-row">
                  <input
                    type="checkbox"
                    data-testid="dispatch-allow-auto-complete"
                    bind:checked={allowAutoComplete}
                  />
                  <span>{t("tasks.dispatch.delivery_auto_complete")}</span>
                </label>
              </div>
            {/if}
          </div>

          {#if preflight || activeMissingPerms.length > 0 || activeDuplicates.length > 0}
            <div class="adp-preflight-box" data-testid="dispatch-preflight-result">
              <strong class="adp-sub-label">{t("tasks.dispatch.preflight_title")}</strong>

              {#if activeMissingPerms.length > 0}
                <div class="nk-alert-error adp-mini-alert" role="status" data-testid="dispatch-missing-perms">
                  <strong>{t("tasks.dispatch.perms_missing")}</strong>
                  <span> {activeMissingPerms.join(", ")}</span>
                </div>
              {:else if preflight}
                <div class="nk-alert-success adp-mini-alert" role="status">
                  {t("tasks.dispatch.perms_ok")}
                </div>
              {/if}

              {#if preflight}
                <div
                  class={`${preflight.offline_warning ? "nk-alert-error" : "nk-alert-success"} adp-mini-alert`}
                  role="status"
                  data-testid="dispatch-online-status"
                >
                  {#if preflight.offline_warning}
                    <span>{t("tasks.dispatch.offline_warning")}</span>
                  {:else}
                    <span>
                      {t("tasks.dispatch.online_ok")} · {t("tasks.dispatch.last_connected")}: {formatTs(
                        preflight.last_connected_at_ms,
                      )}
                    </span>
                  {/if}
                </div>
              {/if}

              {#if activeDuplicates.length > 0}
                <div class="nk-alert-error adp-mini-alert" role="status" data-testid="dispatch-duplicate-warning">
                  <strong>{t("tasks.dispatch.duplicate_title")}</strong>
                  <ul class="adp-dup-list">
                    {#each activeDuplicates as dup, idx (`${dup.task_uid}-${idx}`)}
                      <li>
                        {dup.title}
                        · {baseStatusLabel(dup.status)}
                        {#if dup.execution_state}
                          · {execStatusLabel(dup.execution_state)}
                        {/if}
                      </li>
                    {/each}
                  </ul>
                  <label class="adp-check-row">
                    <input
                      type="checkbox"
                      data-testid="dispatch-confirm-duplicate"
                      bind:checked={confirmDuplicate}
                    />
                    <span>{t("tasks.dispatch.confirm_duplicate")}</span>
                  </label>
                </div>
              {/if}
            </div>
          {/if}

          <div class="adp-form-actions">
            <button
              type="button"
              class="nk-btn-ghost"
              disabled={busy || !selectedAgentUid}
              data-testid="dispatch-preflight-btn"
              onclick={() => void runPreflight()}
            >
              {t("tasks.dispatch.preflight_btn")}
            </button>
            <button
              type="submit"
              class="nk-button nk-button-primary"
              disabled={busy || !selectedAgentUid || !goal.trim()}
              data-testid="dispatch-submit-btn"
            >
              <Icon name="send" size={14} />
              {t("tasks.dispatch.submit_btn")}
            </button>
          </div>
        </form>
      {/if}
    </div>
  {/if}

  <div class="adp-list-section">
    <h3 class="adp-section-title">
      {t("tasks.dispatch.list_title")}
      {#if dispatches.length > 0}
        <span class="nk-badge nk-badge--muted">{dispatches.length}</span>
      {/if}
    </h3>

    {#if dispatches.length === 0}
      <div class="nk-empty-state" style="padding: 1.75rem 1rem;">
        <Icon name="cpu" size={22} />
        <p class="nk-empty-state-desc">{t("tasks.dispatch.list_empty")}</p>
      </div>
    {:else}
      <ul class="nk-list" data-testid="agent-dispatch-list">
        {#each dispatches as d (d.task_uid)}
          <li class="nk-list-item adp-dispatch-card" data-testid={`dispatch-row-${d.task_uid}`}>
            <div class="adp-card-head">
              <div class="adp-card-title-wrap">
                <strong>{d.title}</strong>
                <span class="nk-muted adp-agent-tag">
                  <Icon name="cpu" size={12} />
                  {d.agent_name}
                </span>
              </div>
              <div class="adp-badges">
                <span
                  class="nk-badge nk-badge--muted"
                  data-testid={`dispatch-base-status-${d.task_uid}`}
                  data-base-status={d.task_status}
                >
                  {baseStatusLabel(d.task_status)}
                </span>
                <span
                  class={`nk-badge ${execBadgeClass(d.execution_state)}`}
                  data-testid={`dispatch-exec-status-${d.task_uid}`}
                  data-exec-status={d.execution_state}
                >
                  {execStatusLabel(d.execution_state)}
                </span>
              </div>
            </div>

            <div class="adp-card-meta">
              <div class="adp-goal-text">{d.goal}</div>

              <div class="adp-progress-row" data-testid={`dispatch-progress-${d.task_uid}`}>
                <span class="nk-muted">{t("tasks.dispatch.progress_label")} {d.progress_percent ?? 0}%</span>
                <progress
                  class="adp-progress-bar"
                  max="100"
                  value={d.progress_percent ?? 0}
                  aria-label={t("tasks.dispatch.progress_label")}
                ></progress>
              </div>

              {#if d.last_progress_summary}
                <div class="nk-muted" data-testid={`dispatch-summary-${d.task_uid}`}>
                  {t("tasks.dispatch.summary_label")}: {d.last_progress_summary}
                </div>
              {/if}

              {#if d.remind_count > 0 || d.lease_generation > 0}
                <div class="adp-subtle-tech">
                  <span>
                    {t("tasks.dispatch.remind_count_label")}:
                    <strong data-testid={`dispatch-remind-count-${d.task_uid}`}>{d.remind_count}</strong>
                  </span>
                  {#if d.lease_generation > 0}
                    <span>· {t("tasks.dispatch.lease_label")} #{d.lease_generation}</span>
                  {/if}
                  {#if d.lease_expires_at_ms}
                    <span>· {formatTs(d.lease_expires_at_ms)}</span>
                  {/if}
                </div>
              {:else}
                <span class="nk-sr-only" data-testid={`dispatch-remind-count-${d.task_uid}`}>{d.remind_count}</span>
              {/if}
            </div>

            {#if d.execution_state === "blocked"}
              <div
                class="nk-alert-error adp-mini-alert"
                role="status"
                data-testid={`dispatch-blocked-reason-${d.task_uid}`}
              >
                <div>
                  <strong>{t("tasks.dispatch.blocked_reason_label")}:</strong>
                  <span> {d.blocked_reason || d.failure_code}</span>
                </div>
                {#if d.blocked_next_step}
                  <div>
                    <strong>{t("tasks.dispatch.blocked_next_label")}:</strong>
                    <span> {d.blocked_next_step}</span>
                  </div>
                {/if}
              </div>
            {/if}

            {#if d.execution_state === "waiting_approval"}
              <div class="adp-subbox">
                <span class="adp-sub-label" data-testid={`dispatch-approval-badge-${d.task_uid}`}>
                  {t("tasks.dispatch.waiting_approval_label")}
                </span>
                {#if canWrite && d.pending_approval_uid}
                  <div class="nk-row">
                    <button
                      type="button"
                      class="nk-button nk-button-primary adp-sm-btn"
                      disabled={busy}
                      data-testid={`dispatch-approve-write-${d.task_uid}`}
                      onclick={() =>
                        d.pending_approval_uid &&
                        void handleApprovalOutcome(d.task_uid, d.pending_approval_uid, true)}
                    >
                      {t("tasks.dispatch.approve_write_btn")}
                    </button>
                    <button
                      type="button"
                      class="nk-button nk-button-danger adp-sm-btn"
                      disabled={busy}
                      data-testid={`dispatch-reject-write-${d.task_uid}`}
                      onclick={() =>
                        d.pending_approval_uid &&
                        void handleApprovalOutcome(d.task_uid, d.pending_approval_uid, false)}
                    >
                      {t("tasks.dispatch.reject_write_btn")}
                    </button>
                  </div>
                {/if}
              </div>
            {/if}

            {#if d.latest_delivery}
              {@const ld = d.latest_delivery}
              <div class="adp-subbox adp-delivery-box" data-testid={`dispatch-latest-delivery-${d.task_uid}`}>
                <div class="adp-card-head">
                  <div>
                    <strong>{t("tasks.dispatch.delivery_latest_title")}</strong>
                    <span class="nk-muted"> · v{ld.revision_no} · {deliveryStatusLabel(ld.status)}</span>
                  </div>
                  <div class="adp-badges">
                    <span class={`nk-badge ${ld.verification_passed ? "nk-badge--success" : "nk-badge--danger"}`}>
                      {ld.verification_passed
                        ? t("mine.deliveries.verified_badge")
                        : t("mine.deliveries.unverified_badge")}
                    </span>
                    {#if ld.reviewer_takeover}
                      <span class="nk-badge nk-badge--warn">
                        {t("mine.deliveries.takeover_badge")}
                      </span>
                    {/if}
                  </div>
                </div>
                <div class="nk-muted">{ld.change_summary}</div>
                {#if ld.deliverable_links.length > 0}
                  <div class="nk-muted" style="font-size: 0.8rem;">
                    {t("mine.deliveries.links_label")}:
                    {ld.deliverable_links.map((x) => `${x.label || x.resource_uid} (${x.resource_type})`).join(", ")}
                  </div>
                {/if}
                {#if ld.review_feedback}
                  <div class="nk-muted" style="font-size: 0.82rem;">
                    <strong>{t("tasks.dispatch.delivery_feedback_label")}:</strong>
                    <span> {ld.review_feedback}</span>
                  </div>
                {/if}
                {#if canWrite && d.execution_state === "pending_review" && ld.status === "pending_review"}
                  <div class="nk-row" style="gap: 0.4rem;">
                    <label class="nk-sr-only" for={`disp-del-fb-${d.task_uid}`}>
                      {t("mine.deliveries.feedback_label")}
                    </label>
                    <input
                      id={`disp-del-fb-${d.task_uid}`}
                      class="nk-input"
                      style="flex: 1; min-width: 9rem;"
                      type="text"
                      placeholder={t("mine.deliveries.feedback_placeholder")}
                      data-testid={`dispatch-delivery-feedback-${d.task_uid}`}
                      bind:value={deliveryFeedbackDrafts[d.task_uid]}
                    />
                    <button
                      type="button"
                      class="nk-button nk-button-primary adp-sm-btn"
                      disabled={busy}
                      data-testid={`dispatch-delivery-approve-${d.task_uid}`}
                      onclick={() => void handleDecideDelivery(d.task_uid, ld.delivery_uid, true)}
                    >
                      {t("mine.deliveries.approve_btn")}
                    </button>
                    <button
                      type="button"
                      class="nk-button nk-button-danger adp-sm-btn"
                      disabled={busy}
                      data-testid={`dispatch-delivery-return-${d.task_uid}`}
                      onclick={() => void handleDecideDelivery(d.task_uid, ld.delivery_uid, false)}
                    >
                      {t("mine.deliveries.return_btn")}
                    </button>
                  </div>
                {/if}
              </div>
            {/if}

            {#if (d.deliveries_count ?? 0) > 0 || d.latest_delivery}
              <div>
                <button
                  type="button"
                  class="nk-btn-ghost adp-sm-btn"
                  data-testid={`dispatch-delivery-history-btn-${d.task_uid}`}
                  onclick={() => void toggleDeliveryHistory(d.task_uid)}
                >
                  <Icon name="history" size={13} />
                  {openHistoryTasks[d.task_uid]
                    ? t("tasks.dispatch.delivery_history_hide")
                    : t("tasks.dispatch.delivery_history_btn")}
                  {#if d.deliveries_count}
                    ({d.deliveries_count})
                  {/if}
                </button>
                {#if openHistoryTasks[d.task_uid]}
                  {@const hist = deliveryHistories[d.task_uid] ?? []}
                  <div style="margin-top: 0.4rem;" data-testid={`dispatch-delivery-history-${d.task_uid}`}>
                    {#if hist.length === 0}
                      <p class="nk-muted">{t("tasks.dispatch.delivery_history_empty")}</p>
                    {:else}
                      <ul class="nk-list">
                        {#each hist as rev (rev.delivery_uid)}
                          <li
                            class="nk-list-item adp-rev-item"
                            data-testid={`dispatch-delivery-rev-${rev.delivery_uid}`}
                          >
                            <div>
                              <strong>v{rev.revision_no}</strong>
                              <span class="nk-muted">
                                · {rev.channel} · {deliveryStatusLabel(rev.status)} ·
                                {rev.verification_passed
                                  ? t("mine.deliveries.verified_badge")
                                  : t("mine.deliveries.unverified_badge")}
                              </span>
                            </div>
                            <div class="nk-muted" style="font-size: 0.82rem;">{rev.change_summary}</div>
                            {#if rev.review_feedback}
                              <div class="nk-muted" style="font-size: 0.8rem;">
                                <strong>{t("tasks.dispatch.delivery_feedback_label")}:</strong>
                                <span> {rev.review_feedback}</span>
                              </div>
                            {/if}
                          </li>
                        {/each}
                      </ul>
                    {/if}
                  </div>
                {/if}
              </div>
            {/if}

            {#if canWrite && !d.is_cancelled && !["completed", "cancelled", "reassigned"].includes(d.execution_state)}
              <div class="adp-card-actions">
                {#if d.execution_state === "waiting_pickup"}
                  <button
                    type="button"
                    class="nk-button adp-sm-btn"
                    disabled={busy}
                    data-testid={`dispatch-remind-${d.task_uid}`}
                    onclick={() => void handleRemind(d.task_uid)}
                  >
                    {t("tasks.dispatch.remind_btn")}
                  </button>
                {/if}
                {#if allAssignables.length > 0}
                  <label class="nk-sr-only" for={`reassign-${d.task_uid}`}>
                    {t("tasks.dispatch.reassign_label")}
                  </label>
                  <select
                    id={`reassign-${d.task_uid}`}
                    class="nk-input adp-reassign-select"
                    data-testid={`dispatch-reassign-select-${d.task_uid}`}
                    bind:value={reassignDrafts[d.task_uid]}
                  >
                    {#each allAssignables as cand (cand.subject_uid)}
                      <option value={cand.subject_uid}>{cand.display_name}</option>
                    {/each}
                  </select>
                  <button
                    type="button"
                    class="nk-button adp-sm-btn"
                    disabled={busy || !reassignDrafts[d.task_uid]}
                    data-testid={`dispatch-reassign-btn-${d.task_uid}`}
                    onclick={() => void handleReassign(d.task_uid)}
                  >
                    {t("tasks.dispatch.reassign_btn")}
                  </button>
                {/if}
                <button
                  type="button"
                  class="nk-btn-ghost adp-sm-btn adp-danger-ghost"
                  disabled={busy}
                  data-testid={`dispatch-cancel-btn-${d.task_uid}`}
                  onclick={() => void handleCancelDispatch(d.task_uid)}
                >
                  {t("tasks.dispatch.cancel_btn")}
                </button>
              </div>
            {/if}
          </li>
        {/each}
      </ul>
    {/if}
  </div>
</section>

<style>
  .adp-root {
    display: flex;
    flex-direction: column;
    gap: 1rem;
  }

  .adp-intro {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 0.75rem;
  }

  .adp-form-card {
    padding: 0.9rem;
    border-radius: var(--nk-radius);
    background: var(--nk-surface-subtle);
    border: 1px solid var(--nk-hairline);
    display: flex;
    flex-direction: column;
    gap: 0.7rem;
  }

  .adp-section-title {
    margin: 0;
    font-size: 0.88rem;
    font-weight: 600;
    color: var(--nk-text);
    display: inline-flex;
    align-items: center;
    gap: 0.4rem;
  }

  .adp-form {
    display: flex;
    flex-direction: column;
    gap: 0.65rem;
  }

  .adp-grid-2 {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 0.55rem;
  }

  .adp-field-compact {
    margin-bottom: 0;
  }

  .adp-adv-wrap {
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
  }

  .adp-adv-toggle {
    display: inline-flex;
    align-items: center;
    gap: 0.3rem;
    align-self: flex-start;
    border: none;
    background: transparent;
    color: var(--nk-text-muted);
    font: inherit;
    font-size: 0.8rem;
    font-weight: 500;
    padding: 0.2rem 0.35rem;
    border-radius: var(--nk-radius-sm);
    cursor: pointer;
  }

  .adp-adv-toggle:hover {
    background: var(--nk-surface-hover);
    color: var(--nk-text);
  }

  .adp-adv-body {
    display: flex;
    flex-direction: column;
    gap: 0.55rem;
    padding: 0.7rem;
    border-radius: var(--nk-radius);
    background: transparent;
    border: 1px solid var(--nk-hairline);
  }

  .adp-sub-label {
    font-size: 0.8rem;
    font-weight: 600;
    color: var(--nk-text);
  }

  .adp-cat-row {
    display: flex;
    flex-wrap: wrap;
    gap: 0.4rem;
  }

  .adp-cat-chip {
    display: inline-flex;
    align-items: center;
    gap: 0.3rem;
    padding: 0.2rem 0.5rem;
    border-radius: var(--nk-radius-pill);
    background: var(--nk-surface-subtle);
    font-size: 0.78rem;
    cursor: pointer;
  }

  .adp-check-row {
    display: inline-flex;
    align-items: center;
    gap: 0.4rem;
    font-size: 0.82rem;
    cursor: pointer;
  }

  .adp-preflight-box {
    display: flex;
    flex-direction: column;
    gap: 0.45rem;
    padding: 0.7rem;
    border-radius: var(--nk-radius);
    background: transparent;
    border: 1px solid var(--nk-hairline);
  }

  .adp-mini-alert {
    margin-bottom: 0;
    padding: 0.48rem 0.68rem;
    font-size: 0.82rem;
  }

  .adp-dup-list {
    margin: 0.3rem 0 0.45rem 1.1rem;
    padding: 0;
  }

  .adp-form-actions {
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: 0.45rem;
    padding-top: 0.25rem;
  }

  .adp-list-section {
    display: flex;
    flex-direction: column;
    gap: 0.65rem;
  }

  .adp-dispatch-card {
    flex-direction: column;
    align-items: stretch;
    gap: 0.5rem;
  }

  .adp-card-head {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 0.4rem;
  }

  .adp-card-title-wrap {
    display: inline-flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 0.4rem;
    min-width: 0;
  }

  .adp-agent-tag {
    display: inline-flex;
    align-items: center;
    gap: 0.22rem;
    font-size: 0.78rem;
  }

  .adp-badges {
    display: inline-flex;
    flex-wrap: wrap;
    gap: 0.3rem;
  }

  .adp-card-meta {
    display: flex;
    flex-direction: column;
    gap: 0.3rem;
    font-size: 0.84rem;
  }

  .adp-goal-text {
    color: var(--nk-text-muted);
    line-height: 1.45;
  }

  .adp-progress-row {
    display: flex;
    align-items: center;
    gap: 0.5rem;
    font-size: 0.8rem;
  }

  .adp-progress-bar {
    width: 8rem;
    height: 0.45rem;
    accent-color: var(--nk-accent);
  }

  .adp-subtle-tech {
    display: flex;
    flex-wrap: wrap;
    gap: 0.35rem;
    font-size: 0.76rem;
    color: var(--nk-text-muted);
  }

  .adp-subbox {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 0.45rem;
    padding: 0.55rem 0.7rem;
    border-radius: var(--nk-radius);
    background: var(--nk-surface-subtle);
    border: 1px solid var(--nk-hairline);
  }

  .adp-delivery-box {
    flex-direction: column;
    align-items: stretch;
  }

  .adp-rev-item {
    flex-direction: column;
    align-items: stretch;
    gap: 0.2rem;
  }

  .adp-card-actions {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.4rem;
    padding-top: 0.3rem;
    border-top: 1px solid var(--nk-hairline);
  }

  .adp-reassign-select {
    width: auto;
    padding: 0.26rem 0.55rem;
    font-size: 0.8rem;
  }

  .adp-sm-btn {
    padding: 0.28rem 0.6rem;
    font-size: 0.79rem;
  }

  .adp-danger-ghost {
    color: var(--nk-danger);
    margin-left: auto;
  }

  @media (max-width: 480px) {
    .adp-grid-2 {
      grid-template-columns: 1fr;
    }
  }
</style>

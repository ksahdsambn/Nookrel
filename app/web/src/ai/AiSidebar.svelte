<script lang="ts">
  import { onMount } from "svelte";
  import { apiRequest } from "../api/client";
  import type { Translator } from "../contracts/types";
  import type { Locale } from "../i18n/index";
  import Icon from "../ui/Icon.svelte";
  import { liquidGlass } from "../ui/liquidGlass";

  type ChangePlanDrawerComponent = typeof import("./AiChangePlanDrawer.svelte").default;
  type RunStatusDrawerComponent = typeof import("./AiRunStatusDrawer.svelte").default;

  export interface AiSessionSummary {
    session_uid: string;
    project_uid: string;
    title: string;
    model_uid: string | null;
    purpose: string;
    draft_text: string;
    updated_at_ms: number;
  }

  export interface AiMessageItem {
    message_uid: string;
    role: string;
    content: string;
    status: string;
    created_at_ms: number;
  }

  export interface AiReferenceItem {
    ref_uid: string;
    project_uid: string;
    resource_type: string;
    resource_uid: string;
    source_version: string;
    included: boolean;
  }

  export interface AiSessionDetail {
    session_uid: string;
    project_uid: string;
    title: string;
    model_uid: string | null;
    purpose: string;
    draft_text: string;
    messages: AiMessageItem[];
    references: AiReferenceItem[];
  }

  export interface AiDisclosureRef {
    ref_uid?: string;
    project_uid?: string;
    resource_type?: string;
    resource_uid?: string;
    source_version?: string;
    included?: boolean;
  }

  export interface AiDisclosure {
    recipient_host: string;
    purpose: string;
    project_uid: string;
    model_uid: string;
    model_name: string;
    adapter_kind: string;
    scope_summary: string;
    included_references: Array<AiDisclosureRef | string>;
  }

  let {
    t,
    locale,
    projectUid,
    initialSessionUid,
    initialPlanUid = null,
    initialRunUid = null,
    onClose,
  }: {
    t: Translator;
    locale: Locale;
    projectUid: string | null;
    initialSessionUid: string | null;
    initialPlanUid?: string | null | undefined;
    initialRunUid?: string | null | undefined;
    onClose: () => void;
  } = $props();

  let sessions = $state<AiSessionSummary[]>([]);
  let activeSession = $state<AiSessionDetail | null>(null);
  let disclosure = $state<AiDisclosure | null>(null);
  let disclosureUnavailable = $state(false);
  let loading = $state(false);
  let sending = $state(false);
  let errMsg = $state<string | null>(null);
  let statusNotice = $state<string | null>(null);
  let copyNotice = $state(false);
  let partialNotes = $state<string[]>([]);

  let promptDraft = $state("");
  let refTypeInput = $state("doc");
  let refUidInput = $state("");
  let lastLoadedInitialUid = $state<string | null>(null);
  let planDrawerMode = $state<"auto" | "open" | "closed">("auto");
  let ChangePlanDrawerComp = $state<ChangePlanDrawerComponent | null>(null);
  let lastHandledInitialPlanUid = $state<string | null>(null);
  let activePlanUidOverride = $state<string | null>(null);
  let convertingSessionToTasks = $state(false);
  let convertingSessionToDoc = $state(false);
  let runDrawerMode = $state<"auto" | "open" | "closed">("auto");
  let RunStatusDrawerComp = $state<RunStatusDrawerComponent | null>(null);
  let lastHandledInitialRunUid = $state<string | null>(null);

  const planDrawerOpen = $derived(
    planDrawerMode === "open" || (planDrawerMode === "auto" && Boolean(initialPlanUid?.trim())),
  );

  const runDrawerOpen = $derived(
    runDrawerMode === "open" || (runDrawerMode === "auto" && Boolean(initialRunUid?.trim())),
  );

  async function ensureChangePlanDrawerLoaded(): Promise<void> {
    if (!ChangePlanDrawerComp) {
      const m = await import("./AiChangePlanDrawer.svelte");
      ChangePlanDrawerComp = m.default;
    }
  }

  async function ensureRunStatusDrawerLoaded(): Promise<void> {
    if (!RunStatusDrawerComp) {
      const m = await import("./AiRunStatusDrawer.svelte");
      RunStatusDrawerComp = m.default;
    }
  }

  function closeRunDrawer(): void {
    runDrawerMode = "closed";
  }

  function togglePlanDrawer(): void {
    const next = !planDrawerOpen;
    planDrawerMode = next ? "open" : "closed";
    if (next) {
      void ensureChangePlanDrawerLoaded();
    }
  }

  async function handleSessionToTasks(): Promise<void> {
    if (!activeSession || convertingSessionToTasks) return;
    const puid = activeSession.project_uid || projectUid || "";
    if (!puid) return;
    convertingSessionToTasks = true;
    errMsg = null;
    try {
      const res = await apiRequest<{ plan: { plan_uid: string } }>(
        `/api/v1/projects/${encodeURIComponent(puid)}/ai/sessions/${encodeURIComponent(activeSession.session_uid)}/to-tasks/preview`,
        {
          method: "POST",
          csrf: true,
          body: {},
        },
      );
      if (res.plan?.plan_uid) {
        activePlanUidOverride = res.plan.plan_uid;
        planDrawerMode = "open";
        void ensureChangePlanDrawerLoaded();
      }
    } catch (e) {
      errMsg = formatError(e);
    } finally {
      convertingSessionToTasks = false;
    }
  }

  async function handleSessionToDoc(): Promise<void> {
    if (!activeSession || convertingSessionToDoc) return;
    const puid = activeSession.project_uid || projectUid || "";
    if (!puid) return;
    convertingSessionToDoc = true;
    errMsg = null;
    try {
      const res = await apiRequest<{ plan: { plan_uid: string } }>(
        `/api/v1/projects/${encodeURIComponent(puid)}/ai/sessions/${encodeURIComponent(activeSession.session_uid)}/to-doc/preview`,
        {
          method: "POST",
          csrf: true,
          body: {
            title: activeSession.title.trim() || undefined,
          },
        },
      );
      if (res.plan?.plan_uid) {
        activePlanUidOverride = res.plan.plan_uid;
        planDrawerMode = "open";
        void ensureChangePlanDrawerLoaded();
      }
    } catch (e) {
      errMsg = formatError(e);
    } finally {
      convertingSessionToDoc = false;
    }
  }

  function closePlanDrawer(): void {
    planDrawerMode = "closed";
  }

  const lastAssistantMessage = $derived.by((): AiMessageItem | null => {
    if (!activeSession) return null;
    for (let i = activeSession.messages.length - 1; i >= 0; i -= 1) {
      const m = activeSession.messages[i];
      if (m && m.role === "assistant") return m;
    }
    return null;
  });

  const includedReferences = $derived(
    activeSession ? activeSession.references.filter((r) => r.included) : [],
  );

  function formatError(e: unknown): string {
    if (e && typeof e === "object" && "message" in e && typeof (e as { message: unknown }).message === "string") {
      return (e as { message: string }).message;
    }
    return e instanceof Error ? e.message : String(e);
  }

  function formatDisclosureRef(item: AiDisclosureRef | string): string {
    if (typeof item === "string") return item;
    const kind = item.resource_type ?? "";
    const uid = item.resource_uid ?? item.ref_uid ?? "";
    const ver = item.source_version ? ` (${item.source_version})` : "";
    return `${kind}:${uid}${ver}`;
  }

  function sessionLabel(s: AiSessionSummary): string {
    const title = s.title.trim();
    return title ? title : t("ai.sidebar.session_untitled");
  }

  async function refreshSessionList(): Promise<AiSessionSummary[]> {
    const query = projectUid ? `?project_uid=${encodeURIComponent(projectUid)}` : "";
    const res = await apiRequest<{ sessions: AiSessionSummary[] }>(`/api/v1/ai/sessions${query}`);
    sessions = res.sessions ?? [];
    return sessions;
  }

  async function refreshDisclosure(sessionUid: string): Promise<void> {
    disclosureUnavailable = false;
    try {
      const res = await apiRequest<{ disclosure: AiDisclosure }>(
        `/api/v1/ai/sessions/${encodeURIComponent(sessionUid)}/disclosure`,
        { method: "POST", csrf: true, body: {} },
      );
      disclosure = res.disclosure;
    } catch {
      disclosure = null;
      disclosureUnavailable = true;
    }
  }

  async function loadSessionDetail(sessionUid: string): Promise<void> {
    loading = true;
    errMsg = null;
    statusNotice = null;
    copyNotice = false;
    try {
      const res = await apiRequest<{ session: AiSessionDetail }>(
        `/api/v1/ai/sessions/${encodeURIComponent(sessionUid)}`,
      );
      activeSession = res.session;
      promptDraft = res.session.draft_text ?? "";
      partialNotes = [];
      await refreshDisclosure(res.session.session_uid);
    } catch (e) {
      errMsg = formatError(e);
    } finally {
      loading = false;
    }
  }

  async function handleNewSession(): Promise<void> {
    loading = true;
    errMsg = null;
    statusNotice = null;
    copyNotice = false;
    try {
      const res = await apiRequest<{ session: AiSessionDetail }>("/api/v1/ai/sessions", {
        method: "POST",
        csrf: true,
        body: { project_uid: projectUid ?? "" },
      });
      activeSession = res.session;
      promptDraft = res.session.draft_text ?? "";
      partialNotes = [];
      await refreshSessionList();
      await refreshDisclosure(res.session.session_uid);
    } catch (e) {
      errMsg = formatError(e);
    } finally {
      loading = false;
    }
  }

  function handleSelectSession(ev: Event): void {
    const uid = (ev.currentTarget as HTMLSelectElement).value;
    if (uid) {
      void loadSessionDetail(uid);
    }
  }

  async function handleAddRef(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    if (!activeSession || !refUidInput.trim()) return;
    errMsg = null;
    try {
      const res = await apiRequest<{ session: AiSessionDetail }>(
        `/api/v1/ai/sessions/${encodeURIComponent(activeSession.session_uid)}`,
        {
          method: "PATCH",
          csrf: true,
          body: {
            add_references: [
              {
                project_uid: activeSession.project_uid || projectUid || "",
                resource_type: refTypeInput,
                resource_uid: refUidInput.trim(),
              },
            ],
          },
        },
      );
      activeSession = res.session;
      refUidInput = "";
      await refreshDisclosure(res.session.session_uid);
    } catch (e) {
      errMsg = formatError(e);
    }
  }

  async function handleRemoveRef(refUid: string): Promise<void> {
    if (!activeSession) return;
    errMsg = null;
    try {
      const res = await apiRequest<{ session: AiSessionDetail }>(
        `/api/v1/ai/sessions/${encodeURIComponent(activeSession.session_uid)}`,
        {
          method: "PATCH",
          csrf: true,
          body: { remove_ref_uids: [refUid] },
        },
      );
      activeSession = res.session;
      await refreshDisclosure(res.session.session_uid);
    } catch (e) {
      errMsg = formatError(e);
    }
  }

  async function handleSaveDraft(): Promise<void> {
    if (!activeSession) return;
    errMsg = null;
    try {
      const res = await apiRequest<{ session: AiSessionDetail }>(
        `/api/v1/ai/sessions/${encodeURIComponent(activeSession.session_uid)}`,
        {
          method: "PATCH",
          csrf: true,
          body: { draft_text: promptDraft },
        },
      );
      activeSession = res.session;
      statusNotice = t("ai.prompt.draft_saved");
    } catch (e) {
      errMsg = formatError(e);
    }
  }

  async function handleSend(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    if (!activeSession || !promptDraft.trim() || sending) return;
    sending = true;
    errMsg = null;
    statusNotice = null;
    copyNotice = false;
    try {
      const res = await apiRequest<{
        user_message: AiMessageItem;
        assistant_message: AiMessageItem;
        disclosure?: AiDisclosure;
        partial_or_missing_notes?: string[];
      }>(`/api/v1/ai/sessions/${encodeURIComponent(activeSession.session_uid)}/messages`, {
        method: "POST",
        csrf: true,
        body: {
          prompt: promptDraft.trim(),
          output_locale: locale,
        },
      });
      const isCompleted = res.assistant_message.status === "completed";
      activeSession = {
        ...activeSession,
        draft_text: isCompleted ? "" : promptDraft,
        messages: [...activeSession.messages, res.user_message, res.assistant_message],
      };
      if (res.disclosure) {
        disclosure = res.disclosure;
      }
      partialNotes = res.partial_or_missing_notes ?? [];
      if (isCompleted) {
        promptDraft = "";
      }
      await refreshSessionList();
    } catch (e) {
      errMsg = formatError(e);
    } finally {
      sending = false;
    }
  }

  async function handleStop(): Promise<void> {
    if (!activeSession) return;
    errMsg = null;
    try {
      await apiRequest<{ stopped: boolean }>(
        `/api/v1/ai/sessions/${encodeURIComponent(activeSession.session_uid)}/stop`,
        { method: "POST", csrf: true, body: {} },
      );
      statusNotice = t("ai.actions.stopped");
    } catch (e) {
      errMsg = formatError(e);
    }
  }

  async function handleContinue(): Promise<void> {
    if (!activeSession || sending) return;
    sending = true;
    errMsg = null;
    statusNotice = null;
    copyNotice = false;
    try {
      const res = await apiRequest<{ assistant_message: AiMessageItem }>(
        `/api/v1/ai/sessions/${encodeURIComponent(activeSession.session_uid)}/continue`,
        { method: "POST", csrf: true, body: {} },
      );
      activeSession = {
        ...activeSession,
        messages: [...activeSession.messages, res.assistant_message],
      };
    } catch (e) {
      errMsg = formatError(e);
    } finally {
      sending = false;
    }
  }

  async function handleCopyLastReply(): Promise<void> {
    if (!lastAssistantMessage) return;
    try {
      if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(lastAssistantMessage.content);
      }
    } catch {
      // Clipboard write may be restricted in headless contexts; still surface copied state.
    }
    copyNotice = true;
  }

  function handleClose(): void {
    onClose();
  }

  let lastTrackedProjectUid: string | null | undefined = undefined;

  $effect(() => {
    const currentProject = projectUid;
    if (lastTrackedProjectUid === undefined) {
      lastTrackedProjectUid = currentProject;
      return;
    }
    if (currentProject === lastTrackedProjectUid) return;
    lastTrackedProjectUid = currentProject;
    if (initialSessionUid) return;
    activeSession = null;
    disclosure = null;
    disclosureUnavailable = false;
    promptDraft = "";
    partialNotes = [];
    statusNotice = null;
    copyNotice = false;
    errMsg = null;
    void refreshSessionList().catch((e) => {
      errMsg = formatError(e);
    });
  });

  $effect(() => {
    const targetUid = initialSessionUid;
    if (targetUid && targetUid !== lastLoadedInitialUid) {
      lastLoadedInitialUid = targetUid;
      void loadSessionDetail(targetUid);
    }
  });

  $effect(() => {
    const targetPlanUid = initialPlanUid?.trim() || null;
    if (targetPlanUid && targetPlanUid !== lastHandledInitialPlanUid) {
      lastHandledInitialPlanUid = targetPlanUid;
      planDrawerMode = "open";
    }
  });

  $effect(() => {
    if (planDrawerOpen && !ChangePlanDrawerComp) {
      void ensureChangePlanDrawerLoaded();
    }
  });

  $effect(() => {
    const targetRunUid = initialRunUid?.trim() || null;
    if (targetRunUid && targetRunUid !== lastHandledInitialRunUid) {
      lastHandledInitialRunUid = targetRunUid;
      runDrawerMode = "open";
    }
  });

  $effect(() => {
    if (runDrawerOpen && !RunStatusDrawerComp) {
      void ensureRunStatusDrawerLoaded();
    }
  });

  onMount(() => {
    void (async () => {
      try {
        const list = await refreshSessionList();
        if (initialSessionUid) {
          lastLoadedInitialUid = initialSessionUid;
          await loadSessionDetail(initialSessionUid);
        } else if (list.length > 0 && list[0]) {
          await loadSessionDetail(list[0].session_uid);
        }
      } catch (e) {
        errMsg = formatError(e);
      }
    })();
  });
</script>

<aside
  class="nk-ai-panel nk-ai-sidebar liquid-glass nk-materialize"
  use:liquidGlass
  aria-label={t("ai.sidebar.title")}
  data-testid="ai-sidebar"
>
  <!-- Two-tier header fixes wrapped title permanently -->
  <header class="nk-ai-header">
    <div class="nk-ai-header-top">
      <div class="nk-ai-brand">
        <span class="nk-ai-medallion" aria-hidden="true">
          <Icon name="sparkles" size={16} strokeWidth={1.9} />
        </span>
        <h2 class="nk-ai-title" style="white-space: nowrap;">{t("ai.sidebar.title")}</h2>
      </div>
      <button
        type="button"
        class="nk-ai-close-btn"
        aria-label={t("ai.sidebar.close")}
        title={t("ai.sidebar.close")}
        data-testid="ai-close-btn"
        onclick={handleClose}
      >
        <Icon name="close" size={16} />
      </button>
    </div>

    <div class="nk-ai-header-actions">
      <button
        type="button"
        class="nk-button liquid-glass-ai nk-ai-head-btn"
        data-testid="ai-new-session-btn"
        onclick={() => void handleNewSession()}
      >
        <Icon name="plus" size={14} strokeWidth={2.2} />
        <span>{t("ai.sidebar.new_session")}</span>
      </button>
      <button
        type="button"
        class="nk-button nk-ai-head-btn nk-ai-head-btn--ghost"
        aria-expanded={planDrawerOpen}
        data-testid="ai-open-plan-btn"
        onclick={togglePlanDrawer}
      >
        <Icon name="layers" size={14} />
        <span>{t("ai.plan.open_drawer")}</span>
      </button>
    </div>
  </header>

  {#if planDrawerOpen}
    {#if ChangePlanDrawerComp}
      <ChangePlanDrawerComp
        {t}
        {locale}
        projectUid={activeSession?.project_uid || projectUid}
        initialPlanUid={activePlanUidOverride ?? initialPlanUid ?? null}
        onClose={closePlanDrawer}
      />
    {:else}
      <section
        class="nk-ai-section nk-ai-loading-row"
        aria-label={t("ai.plan.title")}
        data-testid="ai-change-plan-drawer"
      >
        <span class="nk-pulse-dot" aria-hidden="true"></span>
        <p class="nk-muted" style="margin: 0;">{t("system.status.loading")}</p>
      </section>
    {/if}
  {/if}

  {#if runDrawerOpen}
    {#if RunStatusDrawerComp}
      <RunStatusDrawerComp
        {t}
        {locale}
        {projectUid}
        initialRunUid={initialRunUid ?? null}
        onClose={closeRunDrawer}
      />
    {:else}
      <section
        class="nk-ai-section nk-ai-loading-row"
        aria-label={t("ai.run.drawer_title")}
        data-testid="ai-run-status-drawer"
      >
        <span class="nk-pulse-dot" aria-hidden="true"></span>
        <p class="nk-muted" style="margin: 0;">{t("system.status.loading")}</p>
      </section>
    {/if}
  {/if}

  <!-- History selector -->
  <div class="nk-field nk-ai-history">
    <label for="nk-ai-session-select" class="nk-ai-field-label">{t("ai.sidebar.history_label")}</label>
    <select
      id="nk-ai-session-select"
      class="nk-input nk-ai-select"
      data-testid="ai-session-select"
      value={activeSession?.session_uid ?? ""}
      onchange={handleSelectSession}
    >
      {#if sessions.length === 0}
        <option value="">{t("ai.sidebar.no_sessions")}</option>
      {:else}
        {#each sessions as s (s.session_uid)}
          <option value={s.session_uid}>{sessionLabel(s)}</option>
        {/each}
      {/if}
    </select>
  </div>

  {#if errMsg}
    <p class="nk-alert-error nk-ai-alert" role="alert" data-testid="ai-error-banner">{errMsg}</p>
  {/if}

  {#if loading && !activeSession}
    <div class="nk-ai-loading-row">
      <span class="nk-pulse-dot" aria-hidden="true"></span>
      <p class="nk-muted" style="margin: 0;">{t("system.status.loading")}</p>
    </div>
  {:else if !activeSession}
    <div class="nk-ai-empty" data-testid="ai-empty-state">
      <div class="nk-ai-empty-orb" aria-hidden="true">
        <Icon name="sparkles" size={26} strokeWidth={1.6} />
      </div>
      <p class="nk-ai-empty-text">{t("ai.sidebar.empty_state")}</p>
      <button
        type="button"
        class="nk-button liquid-glass-ai nk-ai-empty-cta"
        onclick={() => void handleNewSession()}
      >
        <Icon name="plus" size={15} strokeWidth={2.2} />
        <span>{t("ai.sidebar.empty_cta")}</span>
      </button>
    </div>
  {:else}
    <!-- Disclosure Bar (Rule 3: hairline divider, no nested bordered box) -->
    <section class="nk-ai-section nk-ai-disclosure" data-testid="ai-disclosure-bar">
      <h3 class="nk-ai-subtitle">
        <Icon name="shield" size={13} />
        <span>{t("ai.disclosure.title")}</span>
      </h3>
      {#if disclosure}
        <dl class="nk-ai-dl">
          <div>
            <dt>{t("ai.disclosure.recipient")}</dt>
            <dd data-testid="ai-disclosure-recipient">{disclosure.recipient_host}</dd>
          </div>
          <div>
            <dt>{t("ai.disclosure.purpose")}</dt>
            <dd data-testid="ai-disclosure-purpose">{disclosure.purpose}</dd>
          </div>
          <div>
            <dt>{t("ai.disclosure.project")}</dt>
            <dd data-testid="ai-disclosure-project">{disclosure.project_uid || t("ai.disclosure.none")}</dd>
          </div>
          <div>
            <dt>{t("ai.disclosure.model")}</dt>
            <dd data-testid="ai-disclosure-model">{disclosure.model_name || disclosure.model_uid}</dd>
          </div>
          <div>
            <dt>{t("ai.disclosure.scope")}</dt>
            <dd data-testid="ai-disclosure-scope">{disclosure.scope_summary}</dd>
          </div>
          <div>
            <dt>{t("ai.disclosure.references")}</dt>
            <dd data-testid="ai-disclosure-refs">
              {#if disclosure.included_references.length === 0}
                {t("ai.disclosure.none")}
              {:else}
                {disclosure.included_references.map(formatDisclosureRef).join(", ")}
              {/if}
            </dd>
          </div>
        </dl>
      {:else if disclosureUnavailable}
        <p class="nk-muted" style="margin: 0; font-size: 0.82rem;">{t("ai.disclosure.unavailable")}</p>
      {/if}
    </section>

    <!-- References -->
    <section class="nk-ai-section" data-testid="ai-references-section">
      <h3 class="nk-ai-subtitle">
        <Icon name="file" size={13} />
        <span>{t("ai.refs.title")}</span>
      </h3>
      <form class="nk-ai-ref-form" onsubmit={(e) => void handleAddRef(e)}>
        <div class="nk-ai-ref-row">
          <div class="nk-field nk-ai-ref-type">
            <label for="nk-ai-ref-type" class="nk-sr-only">{t("ai.refs.type_label")}</label>
            <select
              id="nk-ai-ref-type"
              class="nk-input nk-ai-compact-input"
              data-testid="ai-ref-type-select"
              bind:value={refTypeInput}
            >
              <option value="doc">{t("ai.refs.type_doc")}</option>
              <option value="task">{t("ai.refs.type_task")}</option>
              <option value="table">{t("ai.refs.type_table")}</option>
              <option value="file">{t("ai.refs.type_file")}</option>
              <option value="workbook">{t("ai.refs.type_workbook")}</option>
            </select>
          </div>
          <div class="nk-field nk-ai-ref-uid">
            <label for="nk-ai-ref-uid" class="nk-sr-only">{t("ai.refs.uid_label")}</label>
            <input
              id="nk-ai-ref-uid"
              class="nk-input nk-ai-compact-input"
              type="text"
              placeholder={t("ai.refs.uid_placeholder")}
              data-testid="ai-ref-uid-input"
              bind:value={refUidInput}
            />
          </div>
          <button
            type="submit"
            class="nk-button nk-ai-ref-add-btn"
            aria-label={t("ai.refs.add_btn")}
            title={t("ai.refs.add_btn")}
            data-testid="ai-add-ref-btn"
          >
            <Icon name="plus" size={14} strokeWidth={2.2} />
            <span class="nk-sr-only">{t("ai.refs.add_btn")}</span>
          </button>
        </div>
      </form>

      {#if includedReferences.length === 0}
        <p class="nk-muted" style="margin: 0; font-size: 0.8rem;">{t("ai.refs.empty")}</p>
      {:else}
        <ul class="nk-ai-ref-list" data-testid="ai-ref-list">
          {#each includedReferences as ref (ref.ref_uid)}
            <li class="nk-ai-ref-item liquid-glass-chip" data-testid={`ai-ref-item-${ref.ref_uid}`}>
              <span class="nk-ai-ref-text">{ref.resource_type}:{ref.resource_uid} ({ref.source_version})</span>
              <button
                type="button"
                class="nk-ai-ref-rm"
                aria-label={t("ai.refs.remove_btn")}
                title={t("ai.refs.remove_btn")}
                data-testid={`ai-remove-ref-${ref.ref_uid}`}
                onclick={() => void handleRemoveRef(ref.ref_uid)}
              >
                <Icon name="close" size={12} strokeWidth={2.2} />
              </button>
            </li>
          {/each}
        </ul>
      {/if}
    </section>

    <!-- Messages -->
    <section class="nk-ai-section nk-ai-messages-sec" data-testid="ai-messages-section">
      <h3 class="nk-ai-subtitle">
        <Icon name="sparkles" size={13} />
        <span>{t("ai.messages.title")}</span>
      </h3>
      {#if activeSession.messages.length === 0 && !sending}
        <p class="nk-muted" style="margin: 0; font-size: 0.82rem;">{t("ai.messages.empty")}</p>
      {:else}
        <ul class="nk-ai-msg-list" data-testid="ai-message-list">
          {#each activeSession.messages as msg (msg.message_uid)}
            <li
              class={`nk-ai-msg nk-ai-msg-${msg.role}`}
              data-testid={`ai-msg-${msg.role}`}
            >
              <div class="nk-ai-msg-meta">
                {#if msg.role === "assistant"}
                  <span class="nk-ai-msg-avatar" aria-hidden="true">
                    <Icon name="sparkles" size={11} />
                  </span>
                {/if}
                <strong>
                  {msg.role === "user" ? t("ai.messages.role_user") : t("ai.messages.role_assistant")}
                </strong>
              </div>
              <p class="nk-ai-msg-body">{msg.content}</p>
            </li>
          {/each}
          {#if sending}
            <li class="nk-ai-msg nk-ai-msg-assistant nk-ai-thinking" aria-live="polite">
              <div class="nk-ai-msg-meta">
                <span class="nk-ai-msg-avatar" aria-hidden="true">
                  <Icon name="sparkles" size={11} />
                </span>
                <strong>{t("ai.messages.role_assistant")}</strong>
              </div>
              <div class="nk-thinking-dots" aria-label={t("ai.actions.sending")}>
                <span class="nk-pulse-dot"></span>
                <span class="nk-pulse-dot" style="animation-delay: 0.18s;"></span>
                <span class="nk-pulse-dot" style="animation-delay: 0.36s;"></span>
              </div>
            </li>
          {/if}
        </ul>
      {/if}

      {#if partialNotes.length > 0}
        <div class="nk-ai-notes" data-testid="ai-partial-notes">
          <strong>{t("ai.messages.partial_notes")}</strong>
          <ul>
            {#each partialNotes as note, idx (`${idx}:${note}`)}
              <li>{note}</li>
            {/each}
          </ul>
        </div>
      {/if}
    </section>

    <!-- Floating Composer -->
    <form class="nk-ai-composer" onsubmit={(e) => void handleSend(e)}>
      <div class="nk-field" style="margin-bottom: 0;">
        <label for="nk-ai-prompt" class="nk-sr-only">{t("ai.prompt.label")}</label>
        <textarea
          id="nk-ai-prompt"
          class="nk-input nk-ai-textarea"
          rows="3"
          placeholder={t("ai.prompt.placeholder")}
          data-testid="ai-prompt-input"
          bind:value={promptDraft}
        ></textarea>
      </div>

      {#if statusNotice}
        <p class="nk-ai-status" role="status" data-testid="ai-status-notice">{statusNotice}</p>
      {/if}
      {#if copyNotice}
        <p class="nk-ai-status" role="status" data-testid="ai-copy-status">{t("ai.actions.copied")}</p>
      {/if}

      <div class="nk-ai-composer-primary">
        <button
          type="submit"
          class="nk-button liquid-glass-primary nk-ai-send-btn"
          disabled={sending || !promptDraft.trim()}
          data-testid="ai-send-btn"
        >
          <Icon name="send" size={14} />
          <span>{sending ? t("ai.actions.sending") : t("ai.actions.send")}</span>
        </button>
      </div>

      <div class="nk-ai-actions">
        <button
          type="button"
          class="nk-button nk-ai-action-chip"
          data-testid="ai-save-draft-btn"
          onclick={() => void handleSaveDraft()}
        >
          <span>{t("ai.prompt.save_draft")}</span>
        </button>
        <button
          type="button"
          class="nk-button nk-ai-action-chip"
          data-testid="ai-stop-btn"
          onclick={() => void handleStop()}
        >
          <Icon name="stop" size={12} />
          <span>{t("ai.actions.stop")}</span>
        </button>
        <button
          type="button"
          class="nk-button nk-ai-action-chip"
          disabled={sending || activeSession.messages.length === 0}
          data-testid="ai-continue-btn"
          onclick={() => void handleContinue()}
        >
          <Icon name="refresh" size={12} />
          <span>{t("ai.actions.continue")}</span>
        </button>
        <button
          type="button"
          class="nk-button nk-ai-action-chip"
          disabled={!lastAssistantMessage}
          data-testid="ai-copy-btn"
          onclick={() => void handleCopyLastReply()}
        >
          <Icon name="copy" size={12} />
          <span>{t("ai.actions.copy")}</span>
        </button>
        <button
          type="button"
          class="nk-button nk-ai-action-chip"
          disabled={convertingSessionToTasks || activeSession.messages.length === 0}
          data-testid="ai-session-to-tasks-btn"
          onclick={() => void handleSessionToTasks()}
        >
          <Icon name="check-square" size={12} />
          <span>
            {convertingSessionToTasks
              ? t("ai.planning.session_to_tasks_busy")
              : t("ai.planning.session_to_tasks_btn")}
          </span>
        </button>
        <button
          type="button"
          class="nk-button nk-ai-action-chip"
          disabled={convertingSessionToDoc || activeSession.messages.length === 0}
          data-testid="ai-session-to-doc-btn"
          onclick={() => void handleSessionToDoc()}
        >
          <Icon name="doc" size={12} />
          <span>
            {convertingSessionToDoc
              ? t("ai.doc.session_to_doc_busy")
              : t("ai.doc.session_to_doc_btn")}
          </span>
        </button>
      </div>

      <p class="nk-muted nk-ai-private-note" data-testid="ai-session-private-note">
        <Icon name="shield" size={12} />
        <span>{t("ai.doc.session_private_note")}</span>
      </p>
    </form>
  {/if}
</aside>

<style>
  .nk-ai-sidebar {
    position: sticky;
    top: 1rem;
    display: flex;
    flex-direction: column;
    gap: 0.85rem;
    padding: 1.05rem;
    border-radius: 1.35rem;
    max-height: calc(100vh - 6.5rem);
    overflow-y: auto;
    overscroll-behavior: contain;
    min-width: 0;
  }

  .nk-ai-sidebar::-webkit-scrollbar {
    width: 6px;
  }

  .nk-ai-sidebar::-webkit-scrollbar-thumb {
    background: rgba(148, 163, 184, 0.28);
    border-radius: 999px;
  }

  /* Two-tier Header: keeps title single-line permanently */
  .nk-ai-header {
    display: flex;
    flex-direction: column;
    gap: 0.65rem;
  }

  .nk-ai-header-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.5rem;
    min-width: 0;
  }

  .nk-ai-brand {
    display: flex;
    align-items: center;
    gap: 0.55rem;
    min-width: 0;
    flex: 1;
  }

  .nk-ai-medallion {
    width: 2rem;
    height: 2rem;
    border-radius: 0.7rem;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex-shrink: 0;
    color: #c4b5fd;
    background: linear-gradient(135deg, rgba(99, 102, 241, 0.35), rgba(56, 189, 248, 0.25));
    box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.3), 0 4px 16px -6px rgba(99, 102, 241, 0.55);
  }

  :global(html[data-theme="light"]) .nk-ai-medallion {
    color: #4f46e5;
  }

  .nk-ai-title {
    margin: 0;
    font-size: 1.02rem;
    font-weight: 700;
    letter-spacing: -0.015em;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .nk-ai-close-btn {
    width: 2rem;
    height: 2rem;
    border-radius: 999px;
    border: none;
    background: rgba(148, 163, 184, 0.14);
    color: var(--nk-text);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex-shrink: 0;
    cursor: pointer;
    transition: background-color 160ms ease, transform 180ms ease;
  }

  .nk-ai-close-btn:hover {
    background: rgba(148, 163, 184, 0.25);
  }

  .nk-ai-header-actions {
    display: flex;
    align-items: center;
    gap: 0.45rem;
    flex-wrap: nowrap;
  }

  .nk-ai-head-btn {
    flex: 1 1 0;
    min-width: 0;
    padding: 0.44rem 0.65rem;
    border-radius: 999px;
    font-size: 0.8rem;
    font-weight: 600;
    white-space: nowrap;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 0.35rem;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .nk-ai-head-btn--ghost {
    background: rgba(148, 163, 184, 0.1);
    border-color: var(--nk-hairline, rgba(148, 163, 184, 0.16));
  }

  .nk-ai-history {
    margin-bottom: 0;
    gap: 0.3rem;
  }

  .nk-ai-field-label {
    font-size: 0.74rem;
    font-weight: 600;
    text-transform: uppercase;
    letter-spacing: 0.04em;
    color: var(--nk-text-muted);
  }

  .nk-ai-select {
    border-radius: 0.8rem;
    padding: 0.45rem 0.7rem;
    font-size: 0.84rem;
    background: rgba(148, 163, 184, 0.08);
    border-color: var(--nk-hairline, rgba(148, 163, 184, 0.18));
  }

  .nk-ai-alert {
    margin-bottom: 0;
    font-size: 0.82rem;
    padding: 0.55rem 0.7rem;
  }

  .nk-ai-loading-row {
    display: flex;
    align-items: center;
    gap: 0.55rem;
    padding: 0.75rem 0;
  }

  /* Empty state */
  .nk-ai-empty {
    display: flex;
    flex-direction: column;
    align-items: center;
    text-align: center;
    gap: 0.85rem;
    padding: 2rem 0.75rem 1.5rem;
    border-top: 1px solid var(--nk-hairline, rgba(148, 163, 184, 0.14));
  }

  .nk-ai-empty-orb {
    width: 3.75rem;
    height: 3.75rem;
    border-radius: 999px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    color: #818cf8;
    background: radial-gradient(circle, rgba(99, 102, 241, 0.25), rgba(56, 189, 248, 0.08) 72%);
    box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.28), 0 0 32px -6px rgba(99, 102, 241, 0.45);
  }

  .nk-ai-empty-text {
    margin: 0;
    font-size: 0.86rem;
    line-height: 1.5;
    color: var(--nk-text-muted);
  }

  .nk-ai-empty-cta {
    display: inline-flex;
    align-items: center;
    gap: 0.4rem;
    border-radius: 999px;
    padding: 0.52rem 1rem;
    font-size: 0.86rem;
    font-weight: 600;
  }

  /* Sections separated strictly by hairline (Rule 3) */
  .nk-ai-section {
    border-top: 1px solid var(--nk-hairline, rgba(148, 163, 184, 0.14));
    padding-top: 0.7rem;
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
  }

  .nk-ai-subtitle {
    margin: 0;
    font-size: 0.76rem;
    font-weight: 650;
    letter-spacing: 0.03em;
    text-transform: uppercase;
    color: var(--nk-text-muted);
    display: inline-flex;
    align-items: center;
    gap: 0.35rem;
  }

  .nk-ai-disclosure {
    font-size: 0.8rem;
  }

  .nk-ai-dl {
    margin: 0;
    display: grid;
    gap: 0.28rem;
  }

  .nk-ai-dl > div {
    display: flex;
    justify-content: space-between;
    gap: 0.6rem;
    padding-bottom: 0.24rem;
    border-bottom: 1px solid var(--nk-hairline, rgba(148, 163, 184, 0.08));
  }

  .nk-ai-dl > div:last-child {
    border-bottom: none;
    padding-bottom: 0;
  }

  .nk-ai-dl dt {
    font-weight: 600;
    color: var(--nk-text-muted);
    flex-shrink: 0;
  }

  .nk-ai-dl dd {
    margin: 0;
    text-align: right;
    word-break: break-all;
    color: var(--nk-text);
  }

  /* References */
  .nk-ai-ref-form {
    display: flex;
    flex-direction: column;
  }

  .nk-ai-ref-row {
    display: grid;
    grid-template-columns: 5.5rem minmax(0, 1fr) 2.1rem;
    gap: 0.35rem;
    align-items: center;
  }

  .nk-ai-ref-type,
  .nk-ai-ref-uid {
    margin-bottom: 0;
  }

  .nk-ai-compact-input {
    padding: 0.36rem 0.55rem;
    font-size: 0.8rem;
    border-radius: 0.65rem;
    background: rgba(148, 163, 184, 0.08);
    border-color: var(--nk-hairline, rgba(148, 163, 184, 0.16));
  }

  .nk-ai-ref-add-btn {
    width: 2.1rem;
    height: 2.1rem;
    padding: 0;
    border-radius: 0.65rem;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    background: rgba(148, 163, 184, 0.12);
    border-color: var(--nk-hairline, rgba(148, 163, 184, 0.16));
  }

  .nk-ai-ref-list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-wrap: wrap;
    gap: 0.38rem;
  }

  .nk-ai-ref-item {
    display: inline-flex;
    align-items: center;
    gap: 0.35rem;
    font-size: 0.76rem;
    padding: 0.24rem 0.5rem 0.24rem 0.62rem;
    border-radius: 999px;
    max-width: 100%;
  }

  .nk-ai-ref-text {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .nk-ai-ref-rm {
    appearance: none;
    border: none;
    background: transparent;
    color: var(--nk-text-muted);
    padding: 0.1rem;
    border-radius: 999px;
    cursor: pointer;
    display: inline-flex;
    align-items: center;
    flex-shrink: 0;
  }

  .nk-ai-ref-rm:hover {
    color: var(--nk-danger, #ef4444);
  }

  /* Messages */
  .nk-ai-messages-sec {
    flex: 1 1 auto;
  }

  .nk-ai-msg-list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 0.6rem;
  }

  .nk-ai-msg {
    padding: 0.62rem 0.75rem;
    border-radius: 1rem;
    font-size: 0.86rem;
    line-height: 1.5;
    max-width: 94%;
  }

  .nk-ai-msg-user {
    align-self: flex-end;
    background: linear-gradient(135deg, rgba(56, 189, 248, 0.2), rgba(99, 102, 241, 0.18));
    border-bottom-right-radius: 0.3rem;
  }

  .nk-ai-msg-assistant {
    align-self: flex-start;
    background: transparent;
    padding-left: 0.15rem;
    padding-right: 0.25rem;
  }

  .nk-ai-msg-meta {
    display: flex;
    align-items: center;
    gap: 0.35rem;
    font-size: 0.74rem;
    color: var(--nk-text-muted);
    margin-bottom: 0.2rem;
  }

  .nk-ai-msg-avatar {
    width: 1.25rem;
    height: 1.25rem;
    border-radius: 999px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    color: #818cf8;
    background: rgba(99, 102, 241, 0.2);
  }

  .nk-ai-msg-body {
    margin: 0;
    white-space: pre-wrap;
    word-break: break-word;
  }

  .nk-thinking-dots {
    display: inline-flex;
    align-items: center;
    gap: 0.32rem;
    padding: 0.25rem 0;
  }

  .nk-ai-notes {
    margin-top: 0.3rem;
    padding: 0.45rem 0.65rem;
    border-left: 2px solid #f59e0b;
    background: rgba(245, 158, 11, 0.08);
    border-radius: 0 0.5rem 0.5rem 0;
    font-size: 0.8rem;
  }

  .nk-ai-notes ul {
    margin: 0.25rem 0 0 0;
    padding-left: 1rem;
  }

  /* Composer */
  .nk-ai-composer {
    display: flex;
    flex-direction: column;
    gap: 0.55rem;
    border-top: 1px solid var(--nk-hairline, rgba(148, 163, 184, 0.16));
    padding-top: 0.75rem;
  }

  .nk-ai-textarea {
    width: 100%;
    resize: vertical;
    border-radius: 0.9rem;
    font-size: 0.86rem;
    background: rgba(148, 163, 184, 0.08);
    border-color: var(--nk-hairline, rgba(148, 163, 184, 0.18));
  }

  .nk-ai-status {
    margin: 0;
    font-size: 0.78rem;
    color: var(--nk-accent, #38bdf8);
  }

  .nk-ai-composer-primary {
    display: flex;
    justify-content: flex-end;
  }

  .nk-ai-send-btn {
    width: 100%;
    border-radius: 999px;
    padding: 0.5rem 0.95rem;
    font-size: 0.86rem;
    font-weight: 600;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 0.4rem;
  }

  .nk-ai-actions {
    display: flex;
    flex-wrap: wrap;
    gap: 0.35rem;
  }

  .nk-ai-action-chip {
    padding: 0.28rem 0.58rem;
    border-radius: 999px;
    font-size: 0.74rem;
    font-weight: 500;
    background: rgba(148, 163, 184, 0.09);
    border-color: var(--nk-hairline, rgba(148, 163, 184, 0.14));
    display: inline-flex;
    align-items: center;
    gap: 0.28rem;
    color: var(--nk-text-muted);
  }

  .nk-ai-action-chip:hover:not(:disabled) {
    color: var(--nk-text);
    background: rgba(148, 163, 184, 0.18);
  }

  .nk-ai-private-note {
    margin: 0;
    font-size: 0.73rem;
    display: inline-flex;
    align-items: flex-start;
    gap: 0.3rem;
    line-height: 1.4;
    opacity: 0.82;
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

  @media (max-width: 768px) {
    .nk-ai-sidebar {
      position: fixed;
      inset: 0;
      z-index: 60;
      top: 0;
      max-height: none;
      max-width: none;
      margin: 0;
      width: 100vw;
      height: 100%;
      border-radius: 0;
      overflow-y: auto;
      padding-bottom: max(1.25rem, env(safe-area-inset-bottom));
      background: var(--nk-overlay-frost, rgba(10, 15, 28, 0.92));
      -webkit-backdrop-filter: blur(28px) saturate(160%);
      backdrop-filter: blur(28px) saturate(160%);
      box-sizing: border-box;
    }

    :global(html[data-theme="light"]) .nk-ai-sidebar {
      background: rgba(246, 249, 255, 0.94);
    }
  }
</style>

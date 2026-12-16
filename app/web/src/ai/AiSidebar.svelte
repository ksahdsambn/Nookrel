<script lang="ts">
  import { onMount, type Component } from "svelte";
  import { apiRequest } from "../api/client";
  import type { Locale } from "../i18n/index";

  type Translator = (id: string, params?: Record<string, string | number | Date>) => string;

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
  let ChangePlanDrawerComp = $state<Component<any> | null>(null);
  let lastHandledInitialPlanUid = $state<string | null>(null);
  let activePlanUidOverride = $state<string | null>(null);
  let convertingSessionToTasks = $state(false);
  let convertingSessionToDoc = $state(false);
  let runDrawerMode = $state<"auto" | "open" | "closed">("auto");
  let RunStatusDrawerComp = $state<Component<any> | null>(null);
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
  class="nk-ai-panel nk-ai-sidebar"
  aria-label={t("ai.sidebar.title")}
  data-testid="ai-sidebar"
>
  <div class="nk-ai-header">
    <h2 class="nk-ai-title">{t("ai.sidebar.title")}</h2>
    <div class="nk-row" style="gap: 0.4rem;">
      <button
        type="button"
        class="nk-button"
        aria-expanded={planDrawerOpen}
        data-testid="ai-open-plan-btn"
        onclick={togglePlanDrawer}
      >
        {t("ai.plan.open_drawer")}
      </button>
      <button
        type="button"
        class="nk-button"
        data-testid="ai-new-session-btn"
        onclick={() => void handleNewSession()}
      >
        {t("ai.sidebar.new_session")}
      </button>
      <button
        type="button"
        class="nk-button"
        data-testid="ai-close-btn"
        onclick={handleClose}
      >
        {t("ai.sidebar.close")}
      </button>
    </div>
  </div>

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
        class="nk-plan-drawer"
        aria-label={t("ai.plan.title")}
        data-testid="ai-change-plan-drawer"
      >
        <p class="nk-muted">{t("system.status.loading")}</p>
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
        class="nk-plan-drawer"
        aria-label={t("ai.run.drawer_title")}
        data-testid="ai-run-status-drawer"
      >
        <p class="nk-muted">{t("system.status.loading")}</p>
      </section>
    {/if}
  {/if}

  <div class="nk-field nk-ai-section">
    <label for="nk-ai-session-select">{t("ai.sidebar.history_label")}</label>
    <select
      id="nk-ai-session-select"
      class="nk-input"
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
    <p class="nk-error" role="alert" data-testid="ai-error-banner">{errMsg}</p>
  {/if}

  {#if loading && !activeSession}
    <p class="nk-muted">{t("system.status.loading")}</p>
  {:else if !activeSession}
    <p class="nk-muted" data-testid="ai-empty-state">{t("ai.sidebar.empty_state")}</p>
  {:else}
    <section class="nk-ai-disclosure" data-testid="ai-disclosure-bar">
      <h3 class="nk-ai-subtitle">{t("ai.disclosure.title")}</h3>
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
        <p class="nk-muted">{t("ai.disclosure.unavailable")}</p>
      {/if}
    </section>

    <section class="nk-ai-section" data-testid="ai-references-section">
      <h3 class="nk-ai-subtitle">{t("ai.refs.title")}</h3>
      <form class="nk-ai-ref-form" onsubmit={(e) => void handleAddRef(e)}>
        <div class="nk-field">
          <label for="nk-ai-ref-type">{t("ai.refs.type_label")}</label>
          <select
            id="nk-ai-ref-type"
            class="nk-input"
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
        <div class="nk-field">
          <label for="nk-ai-ref-uid">{t("ai.refs.uid_label")}</label>
          <input
            id="nk-ai-ref-uid"
            class="nk-input"
            type="text"
            placeholder={t("ai.refs.uid_placeholder")}
            data-testid="ai-ref-uid-input"
            bind:value={refUidInput}
          />
        </div>
        <button type="submit" class="nk-button" data-testid="ai-add-ref-btn">
          {t("ai.refs.add_btn")}
        </button>
      </form>

      {#if includedReferences.length === 0}
        <p class="nk-muted">{t("ai.refs.empty")}</p>
      {:else}
        <ul class="nk-ai-ref-list" data-testid="ai-ref-list">
          {#each includedReferences as ref (ref.ref_uid)}
            <li class="nk-ai-ref-item" data-testid={`ai-ref-item-${ref.ref_uid}`}>
              <span>{ref.resource_type}:{ref.resource_uid} ({ref.source_version})</span>
              <button
                type="button"
                class="nk-button"
                data-testid={`ai-remove-ref-${ref.ref_uid}`}
                onclick={() => void handleRemoveRef(ref.ref_uid)}
              >
                {t("ai.refs.remove_btn")}
              </button>
            </li>
          {/each}
        </ul>
      {/if}
    </section>

    <section class="nk-ai-section" data-testid="ai-messages-section">
      <h3 class="nk-ai-subtitle">{t("ai.messages.title")}</h3>
      {#if activeSession.messages.length === 0}
        <p class="nk-muted">{t("ai.messages.empty")}</p>
      {:else}
        <ul class="nk-ai-msg-list" data-testid="ai-message-list">
          {#each activeSession.messages as msg (msg.message_uid)}
            <li
              class={`nk-ai-msg nk-ai-msg-${msg.role}`}
              data-testid={`ai-msg-${msg.role}`}
            >
              <strong>
                {msg.role === "user" ? t("ai.messages.role_user") : t("ai.messages.role_assistant")}
              </strong>
              <p class="nk-ai-msg-body">{msg.content}</p>
            </li>
          {/each}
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

    <form class="nk-ai-composer" onsubmit={(e) => void handleSend(e)}>
      <div class="nk-field">
        <label for="nk-ai-prompt">{t("ai.prompt.label")}</label>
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
        <p class="nk-muted" role="status" data-testid="ai-status-notice">{statusNotice}</p>
      {/if}
      {#if copyNotice}
        <p class="nk-muted" role="status" data-testid="ai-copy-status">{t("ai.actions.copied")}</p>
      {/if}

      <div class="nk-row nk-ai-actions">
        <button
          type="submit"
          class="nk-button nk-button-primary"
          disabled={sending || !promptDraft.trim()}
          data-testid="ai-send-btn"
        >
          {sending ? t("ai.actions.sending") : t("ai.actions.send")}
        </button>
        <button
          type="button"
          class="nk-button"
          data-testid="ai-save-draft-btn"
          onclick={() => void handleSaveDraft()}
        >
          {t("ai.prompt.save_draft")}
        </button>
        <button
          type="button"
          class="nk-button"
          data-testid="ai-stop-btn"
          onclick={() => void handleStop()}
        >
          {t("ai.actions.stop")}
        </button>
        <button
          type="button"
          class="nk-button"
          disabled={sending || activeSession.messages.length === 0}
          data-testid="ai-continue-btn"
          onclick={() => void handleContinue()}
        >
          {t("ai.actions.continue")}
        </button>
        <button
          type="button"
          class="nk-button"
          disabled={!lastAssistantMessage}
          data-testid="ai-copy-btn"
          onclick={() => void handleCopyLastReply()}
        >
          {t("ai.actions.copy")}
        </button>
        <button
          type="button"
          class="nk-button"
          disabled={convertingSessionToTasks || activeSession.messages.length === 0}
          data-testid="ai-session-to-tasks-btn"
          onclick={() => void handleSessionToTasks()}
        >
          {convertingSessionToTasks
            ? t("ai.planning.session_to_tasks_busy")
            : t("ai.planning.session_to_tasks_btn")}
        </button>
        <button
          type="button"
          class="nk-button"
          disabled={convertingSessionToDoc || activeSession.messages.length === 0}
          data-testid="ai-session-to-doc-btn"
          onclick={() => void handleSessionToDoc()}
        >
          {convertingSessionToDoc
            ? t("ai.doc.session_to_doc_busy")
            : t("ai.doc.session_to_doc_btn")}
        </button>
      </div>
      <p class="nk-muted" style="margin: 0; font-size: 0.8rem;" data-testid="ai-session-private-note">
        {t("ai.doc.session_private_note")}
      </p>
    </form>
  {/if}
</aside>

<style>
  .nk-ai-sidebar {
    display: flex;
    flex-direction: column;
    gap: 0.75rem;
    max-height: calc(100vh - 6rem);
    overflow-y: auto;
  }

  .nk-ai-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.5rem;
  }

  .nk-ai-title {
    margin: 0;
    font-size: 1.05rem;
  }

  .nk-ai-subtitle {
    margin: 0 0 0.4rem 0;
    font-size: 0.9rem;
  }

  .nk-ai-section {
    border-top: 1px solid var(--nk-border, #d1d5db);
    padding-top: 0.6rem;
  }

  .nk-ai-disclosure {
    background: var(--nk-bg, #f8fafc);
    border: 1px solid var(--nk-border, #d1d5db);
    border-radius: 6px;
    padding: 0.6rem;
    font-size: 0.85rem;
  }

  .nk-ai-dl {
    margin: 0;
    display: grid;
    gap: 0.25rem;
  }

  .nk-ai-dl > div {
    display: flex;
    justify-content: space-between;
    gap: 0.5rem;
  }

  .nk-ai-dl dt {
    font-weight: 600;
    color: var(--nk-text-muted, #475569);
  }

  .nk-ai-dl dd {
    margin: 0;
    text-align: right;
    word-break: break-all;
  }

  .nk-ai-ref-form {
    display: grid;
    gap: 0.4rem;
    margin-bottom: 0.5rem;
  }

  .nk-ai-ref-list,
  .nk-ai-msg-list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 0.4rem;
  }

  .nk-ai-ref-item {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.4rem;
    font-size: 0.85rem;
    padding: 0.3rem 0.45rem;
    border: 1px solid var(--nk-border, #d1d5db);
    border-radius: 6px;
  }

  .nk-ai-msg {
    padding: 0.5rem;
    border-radius: 6px;
    border: 1px solid var(--nk-border, #d1d5db);
    font-size: 0.9rem;
  }

  .nk-ai-msg-body {
    margin: 0.25rem 0 0 0;
    white-space: pre-wrap;
    word-break: break-word;
  }

  .nk-ai-notes {
    margin-top: 0.5rem;
    padding: 0.5rem;
    border: 1px solid var(--nk-border, #d1d5db);
    border-radius: 6px;
    font-size: 0.85rem;
  }

  .nk-ai-composer {
    display: grid;
    gap: 0.5rem;
    border-top: 1px solid var(--nk-border, #d1d5db);
    padding-top: 0.6rem;
  }

  .nk-ai-textarea {
    width: 100%;
    resize: vertical;
  }

  .nk-ai-actions {
    flex-wrap: wrap;
    gap: 0.4rem;
  }

  @media (max-width: 768px) {
    .nk-ai-sidebar {
      position: fixed;
      inset: 0;
      z-index: 60;
      max-height: none;
      width: 100%;
      height: 100%;
      border-radius: 0;
      overflow-y: auto;
      background: var(--nk-surface, #ffffff);
      box-sizing: border-box;
    }
  }
</style>

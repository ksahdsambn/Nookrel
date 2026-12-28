<script lang="ts">
  import { onMount } from "svelte";
  import { apiRequest, type ApiError } from "../api/client";

  type Translator = (id: string, params?: Record<string, string | number | Date>) => string;
  type RoutePurpose = "chat" | "vision" | "embedding" | "automation";
  type CapabilityKey = "streaming" | "structured_output" | "tools" | "vision" | "embedding";

  interface ModelCapabilities {
    streaming: boolean;
    structured_output: boolean;
    tools: boolean;
    vision: boolean;
    embedding: boolean;
    text_assist_only: boolean;
    in_app_weights: boolean;
    probed_at_ms?: number | undefined;
    diagnostics?: Record<string, string> | undefined;
  }

  interface ConnectionTestResult {
    ok: boolean;
    adapter_kind: string;
    target_host: string;
    latency_ms: number;
    synthetic_only: boolean;
    message: string;
  }

  interface OutboundTarget {
    target_uid: string;
    host: string;
    port: number;
    allow_http: boolean;
    allow_private_ip: boolean;
    status: string;
  }

  interface AiModelEndpoint {
    model_uid: string;
    name: string;
    adapter_kind: string;
    base_url: string;
    model_id: string;
    key_fingerprint: string;
    key_version: number;
    context_window_tokens: number;
    timeout_ms: number;
    enabled: boolean;
    is_default: boolean;
    daily_token_limit: number;
    monthly_token_limit: number;
    allowed_member_mode: string;
    capabilities?: unknown;
  }

  interface AiModelRoute {
    route_uid: string;
    scope_type: string;
    project_uid: string;
    purpose: RoutePurpose;
    model_uid: string;
  }

  let { t }: { t: Translator } = $props();

  const PURPOSES: readonly RoutePurpose[] = ["chat", "vision", "embedding", "automation"];
  const CAPABILITY_KEYS: readonly CapabilityKey[] = [
    "streaming",
    "structured_output",
    "tools",
    "vision",
    "embedding",
  ];

  let targets = $state<OutboundTarget[]>([]);
  let models = $state<AiModelEndpoint[]>([]);
  let routeDrafts = $state<Record<RoutePurpose, string>>({
    chat: "",
    vision: "",
    embedding: "",
    automation: "",
  });

  // Outbound target form
  let targetHost = $state("");
  let targetPort = $state(443);
  let targetAllowHttp = $state(false);
  let targetAllowPrivate = $state(false);

  // Create model form
  let modelName = $state("");
  let modelAdapter = $state("openai_compatible");
  let modelBaseUrl = $state("");
  let modelId = $state("");
  let modelApiKey = $state("");
  let modelContextWindow = $state(32768);
  let modelTimeoutMs = $state(30000);
  let modelDailyLimit = $state(0);
  let modelMonthlyLimit = $state(0);
  let modelAllowedMode = $state("all");
  let modelIsDefault = $state(false);
  let modelAutoApproveOutbound = $state(false);

  // Key rotation drafts keyed by model_uid
  let rotateKeyDrafts = $state<Record<string, string>>({});
  // Per-model connection test results keyed by model_uid
  let testResults = $state<Record<string, ConnectionTestResult>>({});

  // Inline edit state
  let editingModelUid = $state<string | null>(null);
  let editName = $state("");
  let editAdapter = $state("openai_compatible");
  let editBaseUrl = $state("");
  let editModelId = $state("");
  let editContextWindow = $state(32768);
  let editTimeoutMs = $state(30000);
  let editDailyLimit = $state(0);
  let editMonthlyLimit = $state(0);
  let editAllowedMode = $state("all");
  let editIsDefault = $state(false);
  let editAutoApproveOutbound = $state(false);

  // Inline delete confirmation state
  let confirmDeleteUid = $state<string | null>(null);

  // Advanced outbound allowlist panel (collapsed by default)
  let showOutboundPanel = $state(false);

  let busy = $state(false);
  let errorMsg = $state<string | null>(null);
  let infoMsg = $state<string | null>(null);

  function formatErr(err: unknown): string {
    if (err && typeof err === "object" && "message_id" in err) {
      const apiErr = err as ApiError;
      const translated = t(apiErr.message_id);
      const base = translated && translated !== apiErr.message_id ? translated : "";
      const detail = typeof apiErr.message === "string" ? apiErr.message.trim() : "";
      if (base) {
        if (
          detail &&
          detail !== base &&
          (apiErr.code === "OUTBOUND_DENIED" ||
            apiErr.code === "OUTBOUND_POLICY_DENIED" ||
            apiErr.code === "INVALID_INPUT")
        ) {
          return `${base} (${detail})`;
        }
        return base;
      }
      if (detail) {
        return detail;
      }
    }
    return t("system.error.internal");
  }

  function purposeLabelKey(purpose: RoutePurpose): string {
    return `settings.models.purpose_${purpose}`;
  }

  function capabilityLabelKey(cap: CapabilityKey): string {
    return `settings.models.cap_${cap}`;
  }

  function parseCapabilities(raw: unknown): ModelCapabilities | null {
    if (!raw || typeof raw !== "object") return null;
    const obj = raw as Record<string, unknown>;
    if (typeof obj.probed_at_ms !== "number" && typeof obj.streaming !== "boolean") {
      return null;
    }
    return {
      streaming: Boolean(obj.streaming),
      structured_output: Boolean(obj.structured_output),
      tools: Boolean(obj.tools),
      vision: Boolean(obj.vision),
      embedding: Boolean(obj.embedding),
      text_assist_only: Boolean(obj.text_assist_only),
      in_app_weights: Boolean(obj.in_app_weights),
      probed_at_ms: typeof obj.probed_at_ms === "number" ? obj.probed_at_ms : undefined,
      diagnostics:
        obj.diagnostics && typeof obj.diagnostics === "object"
          ? (obj.diagnostics as Record<string, string>)
          : undefined,
    };
  }

  function isTextAssistOnly(caps: ModelCapabilities): boolean {
    return caps.tools === false || caps.text_assist_only === true;
  }

  async function loadAll(): Promise<void> {
    errorMsg = null;
    try {
      const [targetsRes, modelsRes, routingRes] = await Promise.all([
        apiRequest<{ targets: OutboundTarget[] }>("/api/v1/ai/outbound-targets"),
        apiRequest<{ models: AiModelEndpoint[] }>("/api/v1/ai/models"),
        apiRequest<{ routes: AiModelRoute[] }>("/api/v1/ai/routing"),
      ]);
      targets = targetsRes.targets;
      models = modelsRes.models;
      const nextRoutes: Record<RoutePurpose, string> = {
        chat: "",
        vision: "",
        embedding: "",
        automation: "",
      };
      for (const route of routingRes.routes) {
        if (route.scope_type === "global" && PURPOSES.includes(route.purpose)) {
          nextRoutes[route.purpose] = route.model_uid;
        }
      }
      routeDrafts = nextRoutes;
    } catch (e) {
      errorMsg = formatErr(e);
    }
  }

  async function handleAddTarget(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    if (!targetHost.trim()) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest<{ target: OutboundTarget }>("/api/v1/ai/outbound-targets", {
        method: "POST",
        csrf: true,
        body: {
          host: targetHost.trim(),
          port: Number(targetPort),
          allow_http: targetAllowHttp,
          allow_private_ip: targetAllowPrivate,
        },
      });
      targetHost = "";
      targetPort = 443;
      targetAllowHttp = false;
      targetAllowPrivate = false;
      infoMsg = t("settings.models.target_added");
      await loadAll();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleRemoveTarget(targetUid: string): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest(`/api/v1/ai/outbound-targets/${targetUid}`, {
        method: "DELETE",
        csrf: true,
      });
      infoMsg = t("settings.models.target_removed");
      await loadAll();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleCreateModel(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    if (!modelName.trim() || !modelBaseUrl.trim() || !modelId.trim() || !modelApiKey.trim()) {
      return;
    }
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      const apiKeyToSubmit = modelApiKey;
      await apiRequest<{ model: AiModelEndpoint }>("/api/v1/ai/models", {
        method: "POST",
        csrf: true,
        body: {
          name: modelName.trim(),
          adapter_kind: modelAdapter,
          base_url: modelBaseUrl.trim(),
          model_id: modelId.trim(),
          api_key: apiKeyToSubmit,
          context_window_tokens: Number(modelContextWindow),
          timeout_ms: Number(modelTimeoutMs),
          is_default: modelIsDefault,
          daily_token_limit: Number(modelDailyLimit),
          monthly_token_limit: Number(modelMonthlyLimit),
          allowed_member_mode: modelAllowedMode,
          allowed_member_uids: [],
          auto_approve_outbound: modelAutoApproveOutbound,
        },
      });
      modelName = "";
      modelBaseUrl = "";
      modelId = "";
      modelApiKey = "";
      modelIsDefault = false;
      modelAutoApproveOutbound = false;
      infoMsg = t("settings.models.created");
      await loadAll();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleToggleModel(model: AiModelEndpoint): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest<{ model: AiModelEndpoint }>(`/api/v1/ai/models/${model.model_uid}`, {
        method: "PATCH",
        csrf: true,
        body: { enabled: !model.enabled },
      });
      infoMsg = t("settings.models.updated");
      await loadAll();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleSetDefault(modelUid: string): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest<{ model: AiModelEndpoint }>(`/api/v1/ai/models/${modelUid}`, {
        method: "PATCH",
        csrf: true,
        body: { is_default: true },
      });
      infoMsg = t("settings.models.updated");
      await loadAll();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleRotateKey(modelUid: string): Promise<void> {
    const nextKey = (rotateKeyDrafts[modelUid] ?? "").trim();
    if (!nextKey) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest<{ model: AiModelEndpoint }>(`/api/v1/ai/models/${modelUid}/rotate-key`, {
        method: "POST",
        csrf: true,
        body: { api_key: nextKey },
      });
      rotateKeyDrafts = { ...rotateKeyDrafts, [modelUid]: "" };
      infoMsg = t("settings.models.key_rotated");
      await loadAll();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleTestConnection(modelUid: string): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      const res = await apiRequest<{ result: ConnectionTestResult }>(
        `/api/v1/ai/models/${modelUid}/test-connection`,
        {
          method: "POST",
          csrf: true,
        },
      );
      testResults = { ...testResults, [modelUid]: res.result };
      infoMsg = res.result.ok
        ? t("settings.models.test_ok", { ms: res.result.latency_ms })
        : t("settings.models.test_failed", { ms: res.result.latency_ms });
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleProbeModel(modelUid: string): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      const res = await apiRequest<{ model: AiModelEndpoint; capabilities: ModelCapabilities }>(
        `/api/v1/ai/models/${modelUid}/probe`,
        {
          method: "POST",
          csrf: true,
        },
      );
      models = models.map((item) =>
        item.model_uid === modelUid ? { ...res.model, capabilities: res.capabilities } : item,
      );
      infoMsg = t("settings.models.probe_done");
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  function startEditModel(model: AiModelEndpoint): void {
    confirmDeleteUid = null;
    errorMsg = null;
    infoMsg = null;
    editingModelUid = model.model_uid;
    editName = model.name;
    editAdapter = model.adapter_kind;
    editBaseUrl = model.base_url;
    editModelId = model.model_id;
    editContextWindow = model.context_window_tokens;
    editTimeoutMs = model.timeout_ms;
    editDailyLimit = model.daily_token_limit;
    editMonthlyLimit = model.monthly_token_limit;
    editAllowedMode = model.allowed_member_mode;
    editIsDefault = model.is_default;
    editAutoApproveOutbound = false;
  }

  function cancelEditModel(): void {
    editingModelUid = null;
    editAutoApproveOutbound = false;
  }

  async function handleSaveEditModel(ev: SubmitEvent, model: AiModelEndpoint): Promise<void> {
    ev.preventDefault();
    if (!editName.trim() || !editBaseUrl.trim() || !editModelId.trim()) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    const identityChanged =
      editAdapter !== model.adapter_kind ||
      editBaseUrl.trim().replace(/\/+$/, "") !== model.base_url.replace(/\/+$/, "") ||
      editModelId.trim() !== model.model_id;
    try {
      await apiRequest<{ model: AiModelEndpoint }>(`/api/v1/ai/models/${model.model_uid}`, {
        method: "PATCH",
        csrf: true,
        body: {
          name: editName.trim(),
          adapter_kind: editAdapter,
          base_url: editBaseUrl.trim(),
          model_id: editModelId.trim(),
          context_window_tokens: Number(editContextWindow),
          timeout_ms: Number(editTimeoutMs),
          daily_token_limit: Number(editDailyLimit),
          monthly_token_limit: Number(editMonthlyLimit),
          allowed_member_mode: editAllowedMode,
          is_default: editIsDefault,
          auto_approve_outbound: editAutoApproveOutbound,
        },
      });
      if (identityChanged && model.model_uid in testResults) {
        const nextResults = { ...testResults };
        delete nextResults[model.model_uid];
        testResults = nextResults;
      }
      editingModelUid = null;
      editAutoApproveOutbound = false;
      infoMsg = t("settings.models.updated");
      await loadAll();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  function requestDeleteModel(modelUid: string): void {
    if (editingModelUid === modelUid) {
      editingModelUid = null;
    }
    confirmDeleteUid = confirmDeleteUid === modelUid ? null : modelUid;
  }

  async function handleDeleteModel(modelUid: string): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest(`/api/v1/ai/models/${modelUid}`, {
        method: "DELETE",
        csrf: true,
      });
      if (confirmDeleteUid === modelUid) {
        confirmDeleteUid = null;
      }
      if (editingModelUid === modelUid) {
        editingModelUid = null;
      }
      if (modelUid in rotateKeyDrafts) {
        const nextDrafts = { ...rotateKeyDrafts };
        delete nextDrafts[modelUid];
        rotateKeyDrafts = nextDrafts;
      }
      if (modelUid in testResults) {
        const nextResults = { ...testResults };
        delete nextResults[modelUid];
        testResults = nextResults;
      }
      infoMsg = t("settings.models.deleted");
      await loadAll();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleSaveRoute(purpose: RoutePurpose): Promise<void> {
    const modelUid = routeDrafts[purpose];
    if (!modelUid) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest<{ route: AiModelRoute }>("/api/v1/ai/routing", {
        method: "PUT",
        csrf: true,
        body: {
          scope_type: "global",
          project_uid: "",
          purpose,
          model_uid: modelUid,
        },
      });
      infoMsg = t("settings.models.route_saved");
      await loadAll();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  onMount(() => {
    void loadAll();
  });
</script>

<div data-testid="ai-models-panel">
  <h2>{t("settings.models.title")}</h2>

  {#if errorMsg}
    <div class="nk-alert-error" role="alert" data-testid="ai-models-error">{errorMsg}</div>
  {/if}
  {#if infoMsg}
    <div class="nk-alert-success" role="status" data-testid="ai-models-info">{infoMsg}</div>
  {/if}

  <!-- 1. Configured Model Endpoints -->
  <section style="margin-top: 1.25rem;">
    <h3>{t("settings.models.endpoints_title")}</h3>
    {#if models.length === 0}
      <p class="nk-muted">{t("settings.models.endpoints_empty")}</p>
    {:else}
      <ul class="nk-list" data-testid="ai-models-list">
        {#each models as m (m.model_uid)}
          {@const caps = parseCapabilities(m.capabilities)}
          {@const tr = testResults[m.model_uid]}
          <li class="nk-list-item" style="flex-direction: column; align-items: stretch; gap: 0.5rem;" data-testid={`model-row-${m.model_uid}`}>
            <div class="nk-row" style="justify-content: space-between; flex-wrap: wrap; gap: 0.5rem;">
              <div>
                <strong>{m.name}</strong>
                <span class="nk-muted">
                  · {m.model_id} · {m.adapter_kind} · {m.base_url}
                </span>
                <div class="nk-muted" style="font-size: 0.9em; margin-top: 0.25rem;">
                  <span>{t("settings.models.fingerprint")}: </span>
                  <code data-testid={`model-fingerprint-${m.model_uid}`}>{m.key_fingerprint}</code>
                  ·
                  <span data-testid={`model-key-version-${m.model_uid}`}>v{m.key_version}</span>
                  ·
                  <span>
                    {m.enabled
                      ? t("settings.models.status_enabled")
                      : t("settings.models.status_disabled")}
                  </span>
                  {#if m.is_default}
                    · <strong>{t("settings.models.badge_default")}</strong>
                  {/if}
                </div>
              </div>
              <div class="nk-row" style="gap: 0.5rem; flex-wrap: wrap;">
                <button
                  type="button"
                  class="nk-button"
                  disabled={busy}
                  data-testid={`model-test-${m.model_uid}`}
                  onclick={() => void handleTestConnection(m.model_uid)}
                >
                  {t("settings.models.test_btn")}
                </button>
                <button
                  type="button"
                  class="nk-button"
                  disabled={busy}
                  data-testid={`model-probe-${m.model_uid}`}
                  onclick={() => void handleProbeModel(m.model_uid)}
                >
                  {t("settings.models.probe_btn")}
                </button>
                <button
                  type="button"
                  class="nk-button"
                  disabled={busy}
                  data-testid={`model-edit-${m.model_uid}`}
                  onclick={() =>
                    editingModelUid === m.model_uid ? cancelEditModel() : startEditModel(m)}
                >
                  {editingModelUid === m.model_uid
                    ? t("settings.models.edit_cancel")
                    : t("settings.models.edit_btn")}
                </button>
                <button
                  type="button"
                  class="nk-button"
                  disabled={busy}
                  data-testid={`model-toggle-${m.model_uid}`}
                  onclick={() => void handleToggleModel(m)}
                >
                  {m.enabled
                    ? t("settings.models.disable_btn")
                    : t("settings.models.enable_btn")}
                </button>
                {#if !m.is_default}
                  <button
                    type="button"
                    class="nk-button"
                    disabled={busy}
                    data-testid={`model-set-default-${m.model_uid}`}
                    onclick={() => void handleSetDefault(m.model_uid)}
                  >
                    {t("settings.models.set_default_btn")}
                  </button>
                {/if}
                <button
                  type="button"
                  class="nk-button nk-button-danger"
                  disabled={busy}
                  data-testid={`model-delete-${m.model_uid}`}
                  onclick={() => requestDeleteModel(m.model_uid)}
                >
                  {t("settings.models.delete_btn")}
                </button>
              </div>
            </div>
            {#if confirmDeleteUid === m.model_uid}
              <div
                class="nk-alert-error"
                role="region"
                aria-label={t("settings.models.delete_btn")}
                style="margin-bottom: 0; display: flex; align-items: center; justify-content: space-between; flex-wrap: wrap; gap: 0.75rem;"
                data-testid={`model-delete-confirm-bar-${m.model_uid}`}
              >
                <span>{t("settings.models.delete_confirm_prompt", { name: m.name })}</span>
                <div class="nk-row" style="gap: 0.5rem;">
                  <button
                    type="button"
                    class="nk-button nk-button-danger"
                    disabled={busy}
                    data-testid={`model-delete-confirm-${m.model_uid}`}
                    onclick={() => void handleDeleteModel(m.model_uid)}
                  >
                    {t("settings.models.delete_confirm_btn")}
                  </button>
                  <button
                    type="button"
                    class="nk-button"
                    disabled={busy}
                    data-testid={`model-delete-cancel-${m.model_uid}`}
                    onclick={() => (confirmDeleteUid = null)}
                  >
                    {t("settings.models.edit_cancel")}
                  </button>
                </div>
              </div>
            {/if}
            {#if editingModelUid === m.model_uid}
              <form
                onsubmit={(e) => void handleSaveEditModel(e, m)}
                style="margin-top: 0.25rem; padding: 0.9rem; border-radius: 10px; border: 1px solid var(--nk-border); background: var(--nk-surface-subtle); max-width: 42rem;"
                data-testid={`model-edit-form-${m.model_uid}`}
              >
                <div class="nk-row" style="gap: 0.75rem; flex-wrap: wrap;">
                  <div class="nk-field" style="flex: 1; min-width: 12rem;">
                    <label for={`nk-edit-name-${m.model_uid}`}>{t("settings.models.name")}</label>
                    <input
                      id={`nk-edit-name-${m.model_uid}`}
                      class="nk-input"
                      type="text"
                      required
                      data-testid={`model-edit-name-${m.model_uid}`}
                      bind:value={editName}
                    />
                  </div>
                  <div class="nk-field" style="flex: 1; min-width: 12rem;">
                    <label for={`nk-edit-adapter-${m.model_uid}`}>{t("settings.models.adapter_kind")}</label>
                    <select
                      id={`nk-edit-adapter-${m.model_uid}`}
                      class="nk-input"
                      data-testid={`model-edit-adapter-${m.model_uid}`}
                      bind:value={editAdapter}
                    >
                      <option value="openai_compatible">{t("settings.models.adapter_openai")}</option>
                      <option value="anthropic_native">{t("settings.models.adapter_anthropic")}</option>
                      <option value="gemini_native">{t("settings.models.adapter_gemini")}</option>
                    </select>
                  </div>
                </div>
                <div class="nk-row" style="gap: 0.75rem; flex-wrap: wrap;">
                  <div class="nk-field" style="flex: 2; min-width: 14rem;">
                    <label for={`nk-edit-url-${m.model_uid}`}>{t("settings.models.base_url")}</label>
                    <input
                      id={`nk-edit-url-${m.model_uid}`}
                      class="nk-input"
                      type="url"
                      required
                      data-testid={`model-edit-base-url-${m.model_uid}`}
                      bind:value={editBaseUrl}
                    />
                  </div>
                  <div class="nk-field" style="flex: 1; min-width: 12rem;">
                    <label for={`nk-edit-model-id-${m.model_uid}`}>{t("settings.models.model_id")}</label>
                    <input
                      id={`nk-edit-model-id-${m.model_uid}`}
                      class="nk-input"
                      type="text"
                      required
                      data-testid={`model-edit-model-id-${m.model_uid}`}
                      bind:value={editModelId}
                    />
                  </div>
                </div>
                <div class="nk-row" style="gap: 0.75rem; flex-wrap: wrap;">
                  <div class="nk-field" style="flex: 1; min-width: 9rem;">
                    <label for={`nk-edit-ctx-${m.model_uid}`}>{t("settings.models.context_window")}</label>
                    <input
                      id={`nk-edit-ctx-${m.model_uid}`}
                      class="nk-input"
                      type="number"
                      min="1024"
                      data-testid={`model-edit-context-window-${m.model_uid}`}
                      bind:value={editContextWindow}
                    />
                  </div>
                  <div class="nk-field" style="flex: 1; min-width: 9rem;">
                    <label for={`nk-edit-timeout-${m.model_uid}`}>{t("settings.models.timeout_ms")}</label>
                    <input
                      id={`nk-edit-timeout-${m.model_uid}`}
                      class="nk-input"
                      type="number"
                      min="1000"
                      data-testid={`model-edit-timeout-${m.model_uid}`}
                      bind:value={editTimeoutMs}
                    />
                  </div>
                  <div class="nk-field" style="flex: 1; min-width: 9rem;">
                    <label for={`nk-edit-daily-${m.model_uid}`}>{t("settings.models.daily_limit")}</label>
                    <input
                      id={`nk-edit-daily-${m.model_uid}`}
                      class="nk-input"
                      type="number"
                      min="0"
                      data-testid={`model-edit-daily-limit-${m.model_uid}`}
                      bind:value={editDailyLimit}
                    />
                  </div>
                  <div class="nk-field" style="flex: 1; min-width: 9rem;">
                    <label for={`nk-edit-monthly-${m.model_uid}`}>{t("settings.models.monthly_limit")}</label>
                    <input
                      id={`nk-edit-monthly-${m.model_uid}`}
                      class="nk-input"
                      type="number"
                      min="0"
                      data-testid={`model-edit-monthly-limit-${m.model_uid}`}
                      bind:value={editMonthlyLimit}
                    />
                  </div>
                </div>
                <div class="nk-field">
                  <label for={`nk-edit-allowed-${m.model_uid}`}>{t("settings.models.allowed_mode")}</label>
                  <select
                    id={`nk-edit-allowed-${m.model_uid}`}
                    class="nk-input"
                    data-testid={`model-edit-allowed-mode-${m.model_uid}`}
                    bind:value={editAllowedMode}
                  >
                    <option value="all">{t("settings.models.allowed_all")}</option>
                    <option value="restricted">{t("settings.models.allowed_admins")}</option>
                  </select>
                </div>
                <div class="nk-field">
                  <label style="display: inline-flex; align-items: center; gap: 0.4rem;">
                    <input
                      type="checkbox"
                      data-testid={`model-edit-is-default-${m.model_uid}`}
                      bind:checked={editIsDefault}
                    />
                    <span>{t("settings.models.is_default")}</span>
                  </label>
                </div>
                <div class="nk-field">
                  <label style="display: inline-flex; align-items: center; gap: 0.4rem;">
                    <input
                      type="checkbox"
                      data-testid={`model-edit-auto-approve-${m.model_uid}`}
                      bind:checked={editAutoApproveOutbound}
                    />
                    <span>{t("settings.models.auto_approve_outbound")}</span>
                  </label>
                </div>
                <div class="nk-row" style="gap: 0.5rem;">
                  <button
                    type="submit"
                    class="nk-button nk-button-primary"
                    disabled={busy}
                    data-testid={`model-edit-save-${m.model_uid}`}
                  >
                    {t("settings.models.edit_save")}
                  </button>
                  <button
                    type="button"
                    class="nk-button"
                    disabled={busy}
                    data-testid={`model-edit-cancel-${m.model_uid}`}
                    onclick={cancelEditModel}
                  >
                    {t("settings.models.edit_cancel")}
                  </button>
                </div>
              </form>
            {/if}
            {#if tr}
              <div
                class={tr.ok ? "nk-alert-success" : "nk-alert-error"}
                role="status"
                style="margin-bottom: 0; padding: 0.45rem 0.65rem; font-size: 0.9em;"
                data-testid={`model-test-result-${m.model_uid}`}
              >
                <span>
                  {tr.ok
                    ? t("settings.models.test_ok", { ms: tr.latency_ms })
                    : t("settings.models.test_failed", { ms: tr.latency_ms })}
                </span>
                {#if tr.synthetic_only}
                  <span style="margin-left: 0.5rem; font-weight: 600;">
                    · {t("settings.models.synthetic_only_badge")}
                  </span>
                {/if}
              </div>
            {/if}
            {#if caps}
              <div
                class="nk-row"
                style="gap: 0.4rem; flex-wrap: wrap; align-items: center;"
                aria-label={t("settings.models.caps_label")}
                data-testid={`model-caps-${m.model_uid}`}
              >
                {#each CAPABILITY_KEYS as cap (cap)}
                  {@const supported = caps[cap]}
                  <span
                    data-testid={`model-cap-${cap}-${m.model_uid}`}
                    data-supported={supported ? "true" : "false"}
                    style={supported
                      ? "display: inline-block; padding: 0.15rem 0.5rem; border-radius: 999px; font-size: 0.85em; background: var(--nk-success-bg); color: var(--nk-success); border: 1px solid #bbf7d0;"
                      : "display: inline-block; padding: 0.15rem 0.5rem; border-radius: 999px; font-size: 0.85em; background: var(--nk-surface-subtle); color: var(--nk-text-muted); border: 1px solid var(--nk-border);"}
                  >
                    {t(capabilityLabelKey(cap))}: {supported
                      ? t("settings.models.cap_supported")
                      : t("settings.models.cap_unsupported")}
                  </span>
                {/each}
                {#if isTextAssistOnly(caps)}
                  <span
                    data-testid={`model-text-only-${m.model_uid}`}
                    style="display: inline-block; padding: 0.15rem 0.55rem; border-radius: 999px; font-size: 0.85em; font-weight: 600; background: #fef3c7; color: #92400e; border: 1px solid #fcd34d;"
                  >
                    {t("settings.models.text_assist_only_badge")}
                  </span>
                {/if}
              </div>
            {/if}
            <div class="nk-row" style="gap: 0.5rem; align-items: center; flex-wrap: wrap;">
              <label class="nk-sr-only" for={`rotate-key-${m.model_uid}`}>
                {t("settings.models.rotate_key_label")}
              </label>
              <input
                id={`rotate-key-${m.model_uid}`}
                class="nk-input"
                style="max-width: 20rem;"
                type="password"
                autocomplete="off"
                placeholder={t("settings.models.rotate_key_label")}
                data-testid={`model-rotate-input-${m.model_uid}`}
                bind:value={rotateKeyDrafts[m.model_uid]}
              />
              <button
                type="button"
                class="nk-button"
                disabled={busy || !(rotateKeyDrafts[m.model_uid] ?? "").trim()}
                data-testid={`model-rotate-btn-${m.model_uid}`}
                onclick={() => void handleRotateKey(m.model_uid)}
              >
                {t("settings.models.rotate_key_btn")}
              </button>
            </div>
          </li>
        {/each}
      </ul>
    {/if}
  </section>

  <!-- 2. Add Model Endpoint -->
  <section style="margin-top: 1.5rem;">
    <h3>{t("settings.models.create_title")}</h3>
    <form onsubmit={(e) => void handleCreateModel(e)} style="max-width: 36rem;">
      <div class="nk-field">
        <label for="nk-ai-model-name">{t("settings.models.name")}</label>
        <input
          id="nk-ai-model-name"
          class="nk-input"
          type="text"
          required
          data-testid="model-name-input"
          bind:value={modelName}
        />
      </div>
      <div class="nk-field">
        <label for="nk-ai-model-adapter">{t("settings.models.adapter_kind")}</label>
        <select
          id="nk-ai-model-adapter"
          class="nk-input"
          data-testid="model-adapter-select"
          bind:value={modelAdapter}
        >
          <option value="openai_compatible">{t("settings.models.adapter_openai")}</option>
          <option value="anthropic_native">{t("settings.models.adapter_anthropic")}</option>
          <option value="gemini_native">{t("settings.models.adapter_gemini")}</option>
        </select>
      </div>
      <div class="nk-field">
        <label for="nk-ai-model-url">{t("settings.models.base_url")}</label>
        <input
          id="nk-ai-model-url"
          class="nk-input"
          type="url"
          required
          placeholder="https://api.openai.com/v1"
          data-testid="model-base-url-input"
          bind:value={modelBaseUrl}
        />
        <p class="nk-muted" style="font-size: 0.85em; margin: 0.25rem 0 0;">
          {t("settings.models.base_url_hint")}
        </p>
      </div>
      <div class="nk-field">
        <label for="nk-ai-model-id">{t("settings.models.model_id")}</label>
        <input
          id="nk-ai-model-id"
          class="nk-input"
          type="text"
          required
          placeholder="gpt-4o-mini"
          data-testid="model-id-input"
          bind:value={modelId}
        />
      </div>
      <div class="nk-field">
        <label for="nk-ai-model-key">{t("settings.models.api_key")}</label>
        <input
          id="nk-ai-model-key"
          class="nk-input"
          type="password"
          autocomplete="off"
          required
          data-testid="model-api-key-input"
          bind:value={modelApiKey}
        />
      </div>
      <div class="nk-row" style="gap: 0.75rem; flex-wrap: wrap;">
        <div class="nk-field" style="flex: 1; min-width: 10rem;">
          <label for="nk-ai-model-ctx">{t("settings.models.context_window")}</label>
          <input
            id="nk-ai-model-ctx"
            class="nk-input"
            type="number"
            min="1024"
            data-testid="model-context-window-input"
            bind:value={modelContextWindow}
          />
        </div>
        <div class="nk-field" style="flex: 1; min-width: 10rem;">
          <label for="nk-ai-model-timeout">{t("settings.models.timeout_ms")}</label>
          <input
            id="nk-ai-model-timeout"
            class="nk-input"
            type="number"
            min="1000"
            data-testid="model-timeout-input"
            bind:value={modelTimeoutMs}
          />
        </div>
      </div>
      <div class="nk-row" style="gap: 0.75rem; flex-wrap: wrap;">
        <div class="nk-field" style="flex: 1; min-width: 10rem;">
          <label for="nk-ai-model-daily">{t("settings.models.daily_limit")}</label>
          <input
            id="nk-ai-model-daily"
            class="nk-input"
            type="number"
            min="0"
            data-testid="model-daily-limit-input"
            bind:value={modelDailyLimit}
          />
        </div>
        <div class="nk-field" style="flex: 1; min-width: 10rem;">
          <label for="nk-ai-model-monthly">{t("settings.models.monthly_limit")}</label>
          <input
            id="nk-ai-model-monthly"
            class="nk-input"
            type="number"
            min="0"
            data-testid="model-monthly-limit-input"
            bind:value={modelMonthlyLimit}
          />
        </div>
      </div>
      <div class="nk-field">
        <label for="nk-ai-model-allowed">{t("settings.models.allowed_mode")}</label>
        <select
          id="nk-ai-model-allowed"
          class="nk-input"
          data-testid="model-allowed-mode-select"
          bind:value={modelAllowedMode}
        >
          <option value="all">{t("settings.models.allowed_all")}</option>
          <option value="restricted">{t("settings.models.allowed_admins")}</option>
        </select>
      </div>
      <div class="nk-field">
        <label style="display: inline-flex; align-items: center; gap: 0.4rem;">
          <input
            type="checkbox"
            data-testid="model-is-default-checkbox"
            bind:checked={modelIsDefault}
          />
          <span>{t("settings.models.is_default")}</span>
        </label>
      </div>
      <div class="nk-field">
        <label style="display: inline-flex; align-items: center; gap: 0.4rem;">
          <input
            type="checkbox"
            data-testid="model-auto-approve-outbound-checkbox"
            bind:checked={modelAutoApproveOutbound}
          />
          <span>{t("settings.models.auto_approve_outbound")}</span>
        </label>
      </div>
      <button
        type="submit"
        class="nk-button nk-button-primary"
        disabled={busy}
        data-testid="model-create-submit"
      >
        {t("settings.models.create_submit")}
      </button>
    </form>
  </section>

  <!-- 3. Purpose Routing -->
  <section style="margin-top: 1.5rem;">
    <h3>{t("settings.models.routing_title")}</h3>
    <ul class="nk-list" data-testid="ai-routing-list">
      {#each PURPOSES as purpose (purpose)}
        <li class="nk-list-item">
          <label for={`nk-ai-route-${purpose}`} style="min-width: 10rem;">
            <strong>{t(purposeLabelKey(purpose))}</strong>
          </label>
          <div class="nk-row" style="gap: 0.5rem;">
            <select
              id={`nk-ai-route-${purpose}`}
              class="nk-input"
              style="width: auto; min-width: 14rem;"
              data-testid={`route-select-${purpose}`}
              bind:value={routeDrafts[purpose]}
            >
              <option value="">{t("settings.models.route_model_none")}</option>
              {#each models as m (m.model_uid)}
                <option value={m.model_uid}>{m.name} ({m.model_id})</option>
              {/each}
            </select>
            <button
              type="button"
              class="nk-button"
              disabled={busy || !routeDrafts[purpose]}
              data-testid={`route-save-${purpose}`}
              onclick={() => void handleSaveRoute(purpose)}
            >
              {t("settings.models.route_save")}
            </button>
          </div>
        </li>
      {/each}
    </ul>
  </section>

  <!-- 4. Advanced: Approved Outbound Targets (collapsed by default) -->
  <section
    style="margin-top: 1.75rem; padding-top: 1.25rem; border-top: 1px solid var(--nk-border);"
    data-testid="outbound-targets-section"
  >
    <div
      class="nk-row"
      style="justify-content: space-between; align-items: flex-start; flex-wrap: wrap; gap: 0.75rem;"
    >
      <div style="flex: 1; min-width: 16rem;">
        <h3 style="margin-top: 0;">{t("settings.models.targets_title")}</h3>
        <p class="nk-muted" style="font-size: 0.9em; margin: 0.25rem 0 0;">
          {t("settings.models.targets_desc")}
        </p>
      </div>
      <button
        type="button"
        class="nk-button"
        aria-expanded={showOutboundPanel}
        aria-controls="nk-outbound-targets-body"
        data-testid="outbound-targets-toggle"
        onclick={() => (showOutboundPanel = !showOutboundPanel)}
      >
        {showOutboundPanel
          ? t("settings.models.targets_collapse")
          : t("settings.models.targets_expand", {
              count: targets.filter((tgt) => tgt.status === "approved").length,
            })}
      </button>
    </div>

    {#if showOutboundPanel}
      <div id="nk-outbound-targets-body" style="margin-top: 1rem;">
        <form onsubmit={(e) => void handleAddTarget(e)} style="max-width: 36rem; margin-bottom: 1rem;">
          <div class="nk-row" style="gap: 0.75rem; flex-wrap: wrap;">
            <div class="nk-field" style="flex: 2; min-width: 12rem;">
              <label for="nk-ai-target-host">{t("settings.models.target_host")}</label>
              <input
                id="nk-ai-target-host"
                class="nk-input"
                type="text"
                required
                placeholder="api.openai.com"
                data-testid="target-host-input"
                bind:value={targetHost}
              />
            </div>
            <div class="nk-field" style="flex: 1; min-width: 6rem;">
              <label for="nk-ai-target-port">{t("settings.models.target_port")}</label>
              <input
                id="nk-ai-target-port"
                class="nk-input"
                type="number"
                min="1"
                max="65535"
                required
                data-testid="target-port-input"
                bind:value={targetPort}
              />
            </div>
          </div>
          <div class="nk-row" style="gap: 1rem; margin-bottom: 0.75rem; flex-wrap: wrap;">
            <label style="display: inline-flex; align-items: center; gap: 0.4rem;">
              <input
                type="checkbox"
                data-testid="target-allow-http"
                bind:checked={targetAllowHttp}
              />
              <span>{t("settings.models.target_allow_http")}</span>
            </label>
            <label style="display: inline-flex; align-items: center; gap: 0.4rem;">
              <input
                type="checkbox"
                data-testid="target-allow-private"
                bind:checked={targetAllowPrivate}
              />
              <span>{t("settings.models.target_allow_private")}</span>
            </label>
          </div>
          <button
            type="submit"
            class="nk-button nk-button-primary"
            disabled={busy}
            data-testid="target-add-btn"
          >
            {t("settings.models.target_add")}
          </button>
        </form>

        {#if targets.length === 0}
          <p class="nk-muted">{t("settings.models.targets_empty")}</p>
        {:else}
          <ul class="nk-list" data-testid="outbound-targets-list">
            {#each targets as tgt (tgt.target_uid)}
              <li class="nk-list-item" data-testid={`outbound-target-${tgt.target_uid}`}>
                <div>
                  <strong>{tgt.host}:{tgt.port}</strong>
                  <span class="nk-muted">
                    · {tgt.status}
                    {#if tgt.allow_http}
                      · {t("settings.models.target_allow_http")}
                    {/if}
                    {#if tgt.allow_private_ip}
                      · {t("settings.models.target_allow_private")}
                    {/if}
                  </span>
                </div>
                <button
                  type="button"
                  class="nk-button nk-button-danger"
                  disabled={busy}
                  data-testid={`target-delete-${tgt.target_uid}`}
                  onclick={() => void handleRemoveTarget(tgt.target_uid)}
                >
                  {t("settings.models.target_remove")}
                </button>
              </li>
            {/each}
          </ul>
        {/if}
      </div>
    {/if}
  </section>
</div>

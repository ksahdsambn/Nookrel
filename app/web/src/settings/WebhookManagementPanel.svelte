<script lang="ts">
  import { onMount } from "svelte";
  import { apiRequest, type ApiError } from "../api/client";
  import type { Locale } from "../i18n/index";

  type Translator = (id: string, params?: Record<string, string | number | Date>) => string;

  interface ProjectBrief {
    project_uid: string;
    name: string;
  }

  interface WebhookSubscription {
    webhook_uid: string;
    project_uid: string | null;
    name: string;
    target_url: string;
    allow_approved_private: boolean;
    subscribed_events: string[];
    secret_fingerprint: string;
    secret_prefix: string;
    enabled: boolean;
    timeout_ms: number;
    max_retries: number;
    created_at_ms: number;
    updated_at_ms: number;
  }

  interface WebhookDelivery {
    delivery_uid: string;
    webhook_uid: string;
    event_id: string;
    event_type: string;
    project_uid: string | null;
    resource_type: string;
    resource_uid: string;
    status: string;
    attempt_count: number;
    max_attempts: number;
    next_retry_at_ms: number | null;
    last_http_status: number | null;
    last_error: string;
    last_attempt_at_ms: number | null;
    delivered_at_ms: number | null;
    created_at_ms: number;
  }

  interface InboundSource {
    source_uid: string;
    project_uid: string;
    name: string;
    secret_fingerprint: string;
    secret_prefix: string;
    enabled: boolean;
    allowed_event_types: string[];
    inbound_url?: string;
    created_at_ms: number;
  }

  interface InboundEvent {
    inbound_event_uid: string;
    source_uid: string;
    project_uid: string;
    external_event_id: string;
    event_type: string;
    event_timestamp_secs: number;
    status: string;
    received_at_ms: number;
  }

  interface OneTimeWebhookSecret {
    secret: string;
    inboundUrl: string | null;
  }

  const SUBSCRIBABLE_EVENTS = [
    { id: "agent_dispatch.created", key: "settings.webhooks.evt_agent_dispatch_created" },
    { id: "agent_dispatch.reminded", key: "settings.webhooks.evt_agent_dispatch_reminded" },
    { id: "delivery.submitted", key: "settings.webhooks.evt_delivery_submitted" },
    { id: "task.updated", key: "settings.webhooks.evt_task_updated" },
    { id: "automation.failed", key: "settings.webhooks.evt_automation_failed" },
  ] as const;

  let {
    t,
    locale = "zh-CN",
  }: {
    t: Translator;
    locale?: Locale;
  } = $props();

  let projects = $state<ProjectBrief[]>([]);
  let subscriptions = $state<WebhookSubscription[]>([]);
  let deliveries = $state<WebhookDelivery[]>([]);

  // Outbound create form
  let subName = $state("");
  let subUrl = $state("");
  let subProjectUid = $state("");
  let subAllowPrivate = $state(false);
  let subEvents = $state<string[]>(["agent_dispatch.created"]);
  let subTimeoutMs = $state(5000);
  let subMaxRetries = $state(3);

  // One-time secret banner (in-memory only; disappears on reload)
  let secretOnce = $state<OneTimeWebhookSecret | null>(null);
  let copiedSecret = $state(false);

  // Inbound sources & events
  let inboundProjectUid = $state("");
  let inboundName = $state("");
  let inboundAllowedEvents = $state("*");
  let inboundSources = $state<InboundSource[]>([]);
  let inboundEvents = $state<InboundEvent[]>([]);

  let busy = $state(false);
  let errorMsg = $state<string | null>(null);
  let infoMsg = $state<string | null>(null);

  function formatErr(err: unknown): string {
    if (err && typeof err === "object" && "message_id" in err) {
      const apiErr = err as ApiError;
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
    if (!ms) return "-";
    try {
      return new Intl.DateTimeFormat(locale, {
        dateStyle: "short",
        timeStyle: "short",
      }).format(new Date(ms));
    } catch {
      return new Date(ms).toISOString();
    }
  }

  function deliveryStatusLabel(st: string): string {
    const key = `settings.webhooks.status_${st}`;
    const translated = t(key);
    return translated === key ? st : translated;
  }

  function toggleEvent(evt: string): void {
    if (subEvents.includes(evt)) {
      subEvents = subEvents.filter((x) => x !== evt);
    } else {
      subEvents = [...subEvents, evt];
    }
  }

  function buildInboundUrl(sourceUid: string, explicit?: string): string {
    if (explicit && explicit.trim()) return explicit;
    const origin = typeof window !== "undefined" ? window.location.origin : "";
    return `${origin}/api/v1/webhooks/inbound/${encodeURIComponent(sourceUid)}`;
  }

  async function copyText(val: string): Promise<void> {
    try {
      if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(val);
      }
    } catch {
      // Ignore clipboard permission errors in headless browser
    }
    copiedSecret = true;
  }

  async function loadAll(): Promise<void> {
    errorMsg = null;
    try {
      const [projRes, subsRes, delRes] = await Promise.all([
        apiRequest<{ projects: ProjectBrief[] }>("/api/v1/projects"),
        apiRequest<{ webhooks?: WebhookSubscription[]; subscriptions?: WebhookSubscription[] }>(
          "/api/v1/webhooks",
        ),
        apiRequest<{ deliveries: WebhookDelivery[] }>("/api/v1/webhooks/deliveries"),
      ]);
      projects = projRes.projects;
      subscriptions = subsRes.webhooks ?? subsRes.subscriptions ?? [];
      deliveries = delRes.deliveries ?? [];

      const firstProj = projRes.projects[0];
      if (!inboundProjectUid && firstProj) {
        inboundProjectUid = firstProj.project_uid;
      }
      if (inboundProjectUid) {
        await loadInbound(inboundProjectUid);
      }
    } catch (e) {
      errorMsg = formatErr(e);
    }
  }

  async function loadInbound(puid: string): Promise<void> {
    if (!puid) {
      inboundSources = [];
      inboundEvents = [];
      return;
    }
    try {
      const res = await apiRequest<{
        sources?: InboundSource[];
        events?: InboundEvent[];
        inbound_events?: InboundEvent[];
      }>(`/api/v1/projects/${encodeURIComponent(puid)}/inbound-webhooks`);
      inboundSources = res.sources ?? [];
      inboundEvents = res.events ?? res.inbound_events ?? [];
    } catch (e) {
      errorMsg = formatErr(e);
    }
  }

  async function handleCreateWebhook(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    if (!subName.trim() || !subUrl.trim()) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    copiedSecret = false;
    try {
      const res = await apiRequest<{
        signing_secret_once?: string;
        webhook?: WebhookSubscription;
        subscription?: WebhookSubscription;
      }>("/api/v1/webhooks", {
        method: "POST",
        csrf: true,
        body: {
          name: subName.trim(),
          target_url: subUrl.trim(),
          project_uid: subProjectUid || null,
          allow_approved_private: subAllowPrivate,
          subscribed_events: subEvents.length > 0 ? subEvents : ["agent_dispatch.created"],
          timeout_ms: Number(subTimeoutMs),
          max_retries: Number(subMaxRetries),
        },
      });
      if (res.signing_secret_once) {
        secretOnce = { secret: res.signing_secret_once, inboundUrl: null };
      }
      subName = "";
      subUrl = "";
      infoMsg = t("settings.webhooks.created_ok");
      await loadAll();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleToggle(w: WebhookSubscription): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest(`/api/v1/webhooks/${encodeURIComponent(w.webhook_uid)}/toggle`, {
        method: "POST",
        csrf: true,
        body: { enabled: !w.enabled },
      });
      infoMsg = t("settings.webhooks.toggled_ok");
      await loadAll();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleTestDispatch(webhookUid: string): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest(`/api/v1/webhooks/${encodeURIComponent(webhookUid)}/test-dispatch`, {
        method: "POST",
        csrf: true,
        body: {},
      });
      infoMsg = t("settings.webhooks.test_dispatched_ok");
      await loadAll();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleDelete(webhookUid: string): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest(`/api/v1/webhooks/${encodeURIComponent(webhookUid)}`, {
        method: "DELETE",
        csrf: true,
      });
      infoMsg = t("settings.webhooks.deleted_ok");
      await loadAll();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleResend(deliveryUid: string): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest(
        `/api/v1/webhooks/deliveries/${encodeURIComponent(deliveryUid)}/resend`,
        {
          method: "POST",
          csrf: true,
          body: {},
        },
      );
      infoMsg = t("settings.webhooks.resent_ok");
      await loadAll();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleProcessRetries(): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest("/api/v1/webhooks/process-retries", {
        method: "POST",
        csrf: true,
        body: {},
      });
      infoMsg = t("settings.webhooks.retries_processed_ok");
      await loadAll();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleCreateInbound(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    if (!inboundProjectUid || !inboundName.trim()) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    copiedSecret = false;
    try {
      const allowed = inboundAllowedEvents
        .split(",")
        .map((s) => s.trim())
        .filter((s) => s.length > 0);
      const res = await apiRequest<{
        signing_secret_once?: string;
        source_uid?: string;
        inbound_url?: string;
        source?: InboundSource;
      }>(`/api/v1/projects/${encodeURIComponent(inboundProjectUid)}/inbound-webhooks`, {
        method: "POST",
        csrf: true,
        body: {
          name: inboundName.trim(),
          allowed_event_types: allowed.length > 0 ? allowed : ["*"],
        },
      });
      const srcUid = res.source?.source_uid ?? res.source_uid ?? "";
      if (res.signing_secret_once) {
        secretOnce = {
          secret: res.signing_secret_once,
          inboundUrl: srcUid ? buildInboundUrl(srcUid, res.inbound_url ?? res.source?.inbound_url) : null,
        };
      }
      inboundName = "";
      infoMsg = t("settings.webhooks.inbound_created_ok");
      await loadInbound(inboundProjectUid);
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

<div style="margin-top: 1rem;" data-testid="webhooks-panel">
  <h3>{t("settings.webhooks.title")}</h3>
  <p class="nk-muted" style="margin-top: 0;">{t("settings.webhooks.subtitle")}</p>

  {#if errorMsg}
    <div class="nk-alert-error" role="alert" data-testid="webhooks-error">{errorMsg}</div>
  {/if}
  {#if infoMsg}
    <div class="nk-alert-success" role="status" data-testid="webhooks-info">{infoMsg}</div>
  {/if}

  {#if secretOnce}
    <section
      class="nk-card"
      style="border-color: var(--nk-accent); background: var(--nk-surface-subtle);"
      data-testid="webhook-secret-once"
    >
      <div class="nk-row" style="justify-content: space-between; margin-bottom: 0.5rem;">
        <h4 style="margin: 0;">{t("settings.webhooks.secret_once_title")}</h4>
        <div class="nk-row">
          <button
            type="button"
            class="nk-button nk-button-primary"
            data-testid="webhook-secret-copy-btn"
            onclick={() => secretOnce && void copyText(secretOnce.secret)}
          >
            {copiedSecret ? t("settings.api.copied") : t("settings.webhooks.copy_secret_btn")}
          </button>
          <button
            type="button"
            class="nk-button"
            data-testid="webhook-secret-dismiss-btn"
            onclick={() => {
              secretOnce = null;
              copiedSecret = false;
            }}
          >
            {t("settings.webhooks.dismiss_secret_btn")}
          </button>
        </div>
      </div>
      <div class="nk-alert-error" role="status">{t("settings.webhooks.secret_once_warning")}</div>
      <code
        class="nk-mono"
        style="display: block; margin-bottom: 0.5rem;"
        data-testid="webhook-secret-once-value"
      >
        {secretOnce.secret}
      </code>
      {#if secretOnce.inboundUrl}
        <div>
          <strong>{t("settings.webhooks.inbound_url_label")}:</strong>
          <code class="nk-mono" style="display: block; margin-top: 0.25rem;" data-testid="inbound-source-url-once">
            {secretOnce.inboundUrl}
          </code>
        </div>
      {/if}
    </section>
  {/if}

  <!-- Outbound Webhook Create Form -->
  <section class="nk-card">
    <h4 style="margin-top: 0;">{t("settings.webhooks.create_title")}</h4>
    <form onsubmit={(e) => void handleCreateWebhook(e)} style="max-width: 40rem;" data-testid="webhook-create-form">
      <div class="nk-row" style="gap: 0.75rem;">
        <div class="nk-field" style="flex: 1; min-width: 12rem;">
          <label for="nk-wh-name">{t("settings.webhooks.name_label")}</label>
          <input
            id="nk-wh-name"
            class="nk-input"
            type="text"
            required
            data-testid="webhook-name-input"
            bind:value={subName}
          />
        </div>
        <div class="nk-field" style="flex: 1; min-width: 12rem;">
          <label for="nk-wh-proj">{t("settings.webhooks.project_scope_label")}</label>
          <select
            id="nk-wh-proj"
            class="nk-input"
            data-testid="webhook-project-select"
            bind:value={subProjectUid}
          >
            <option value="">{t("settings.webhooks.project_scope_all")}</option>
            {#each projects as p (p.project_uid)}
              <option value={p.project_uid}>{p.name}</option>
            {/each}
          </select>
        </div>
      </div>

      <div class="nk-field">
        <label for="nk-wh-url">{t("settings.webhooks.target_url_label")}</label>
        <input
          id="nk-wh-url"
          class="nk-input"
          type="url"
          required
          data-testid="webhook-url-input"
          bind:value={subUrl}
        />
      </div>

      <div class="nk-field">
        <label class="nk-row" style="gap: 0.4rem;">
          <input
            type="checkbox"
            data-testid="webhook-allow-private"
            bind:checked={subAllowPrivate}
          />
          <span>{t("settings.webhooks.allow_private_label")}</span>
        </label>
      </div>

      <div class="nk-field">
        <span style="font-weight: 600; font-size: 0.92rem;">{t("settings.webhooks.events_label")}</span>
        <div class="nk-row" style="gap: 0.75rem;">
          {#each SUBSCRIBABLE_EVENTS as evt (evt.id)}
            <label class="nk-row" style="gap: 0.35rem;">
              <input
                type="checkbox"
                checked={subEvents.includes(evt.id)}
                data-testid={`webhook-evt-${evt.id}`}
                onchange={() => toggleEvent(evt.id)}
              />
              <span>{t(evt.key)}</span>
            </label>
          {/each}
        </div>
      </div>

      <div class="nk-row" style="gap: 0.75rem;">
        <div class="nk-field" style="flex: 1; min-width: 9rem;">
          <label for="nk-wh-timeout">{t("settings.webhooks.timeout_label")}</label>
          <input
            id="nk-wh-timeout"
            class="nk-input"
            type="number"
            min="200"
            max="30000"
            data-testid="webhook-timeout-input"
            bind:value={subTimeoutMs}
          />
        </div>
        <div class="nk-field" style="flex: 1; min-width: 9rem;">
          <label for="nk-wh-retries">{t("settings.webhooks.max_retries_label")}</label>
          <input
            id="nk-wh-retries"
            class="nk-input"
            type="number"
            min="1"
            max="10"
            data-testid="webhook-max-retries-input"
            bind:value={subMaxRetries}
          />
        </div>
      </div>

      <button
        type="submit"
        class="nk-button nk-button-primary"
        disabled={busy}
        data-testid="webhook-create-btn"
      >
        {t("settings.webhooks.create_btn")}
      </button>
    </form>
  </section>

  <!-- Outbound Subscriptions List -->
  <section class="nk-card">
    <h4 style="margin-top: 0;">{t("settings.webhooks.subs_title")}</h4>
    {#if subscriptions.length === 0}
      <p class="nk-muted">{t("settings.webhooks.subs_empty")}</p>
    {:else}
      <ul class="nk-list" data-testid="webhooks-list">
        {#each subscriptions as w (w.webhook_uid)}
          <li class="nk-list-item" data-testid={`webhook-row-${w.webhook_uid}`}>
            <div>
              <strong>{w.name}</strong>
              <span class="nk-muted"> · {w.target_url}</span>
              <div class="nk-muted" style="font-size: 0.85rem;">
                <code>{w.secret_prefix}</code> · <code>{w.secret_fingerprint}</code> ·
                {w.subscribed_events.join(", ")}
              </div>
            </div>
            <div class="nk-row" style="gap: 0.4rem;">
              <button
                type="button"
                class="nk-button"
                disabled={busy}
                data-testid={`webhook-toggle-${w.webhook_uid}`}
                onclick={() => void handleToggle(w)}
              >
                {w.enabled
                  ? t("settings.webhooks.toggle_disable")
                  : t("settings.webhooks.toggle_enable")}
              </button>
              <button
                type="button"
                class="nk-button"
                disabled={busy || !w.enabled}
                data-testid={`webhook-test-${w.webhook_uid}`}
                onclick={() => void handleTestDispatch(w.webhook_uid)}
              >
                {t("settings.webhooks.test_dispatch_btn")}
              </button>
              <button
                type="button"
                class="nk-button nk-button-danger"
                disabled={busy}
                data-testid={`webhook-delete-${w.webhook_uid}`}
                onclick={() => void handleDelete(w.webhook_uid)}
              >
                {t("settings.webhooks.delete_btn")}
              </button>
            </div>
          </li>
        {/each}
      </ul>
    {/if}
  </section>

  <!-- Deliveries & Dead-Letter Queue -->
  <section class="nk-card">
    <div class="nk-row" style="justify-content: space-between; margin-bottom: 0.5rem;">
      <h4 style="margin: 0;">{t("settings.webhooks.deliveries_title")}</h4>
      <button
        type="button"
        class="nk-button"
        disabled={busy}
        data-testid="webhook-process-retries-btn"
        onclick={() => void handleProcessRetries()}
      >
        {t("settings.webhooks.process_retries_btn")}
      </button>
    </div>

    {#if deliveries.length === 0}
      <p class="nk-muted">{t("settings.webhooks.deliveries_empty")}</p>
    {:else}
      <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
      <div
        style="overflow-x: auto;"
        role="region"
        aria-label={t("settings.webhooks.deliveries_title")}
        tabindex="0"
      >
        <table
          style="width: 100%; border-collapse: collapse; font-size: 0.88rem;"
          data-testid="webhook-deliveries-table"
        >
          <thead>
            <tr style="border-bottom: 1px solid var(--nk-border); text-align: left;">
              <th scope="col" style="padding: 0.4rem;">{t("settings.webhooks.col_event_id")}</th>
              <th scope="col" style="padding: 0.4rem;">{t("settings.webhooks.col_event_type")}</th>
              <th scope="col" style="padding: 0.4rem;">{t("settings.webhooks.col_resource")}</th>
              <th scope="col" style="padding: 0.4rem;">{t("settings.webhooks.col_status")}</th>
              <th scope="col" style="padding: 0.4rem;">{t("settings.webhooks.col_attempts")}</th>
              <th scope="col" style="padding: 0.4rem;">{t("settings.webhooks.col_http")}</th>
              <th scope="col" style="padding: 0.4rem;">{t("settings.webhooks.col_actions")}</th>
            </tr>
          </thead>
          <tbody>
            {#each deliveries as d (d.delivery_uid)}
              <tr
                style="border-bottom: 1px solid var(--nk-border);"
                data-testid={`webhook-delivery-row-${d.delivery_uid}`}
              >
                <td style="padding: 0.4rem;"><code>{d.event_id}</code></td>
                <td style="padding: 0.4rem;">{d.event_type}</td>
                <td style="padding: 0.4rem;"><code>{d.resource_uid}</code></td>
                <td style="padding: 0.4rem;">{deliveryStatusLabel(d.status)}</td>
                <td style="padding: 0.4rem;">{d.attempt_count}/{d.max_attempts}</td>
                <td style="padding: 0.4rem;">
                  {d.last_http_status ?? "-"}
                  {#if d.last_error}
                    · {d.last_error}
                  {/if}
                </td>
                <td style="padding: 0.4rem;">
                  {#if d.status === "failed" || d.status === "dead_letter"}
                    <button
                      type="button"
                      class="nk-button"
                      disabled={busy}
                      data-testid={`webhook-resend-${d.delivery_uid}`}
                      onclick={() => void handleResend(d.delivery_uid)}
                    >
                      {t("settings.webhooks.resend_btn")}
                    </button>
                  {/if}
                </td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
    {/if}
  </section>

  <!-- Inbound Authorized Webhook Sources -->
  <section class="nk-card" data-testid="inbound-webhooks-panel">
    <h3 style="margin-top: 0;">{t("settings.webhooks.inbound_title")}</h3>
    <div class="nk-field" style="max-width: 24rem;">
      <label for="nk-inb-proj">{t("settings.webhooks.inbound_project_label")}</label>
      <select
        id="nk-inb-proj"
        class="nk-input"
        data-testid="inbound-project-select"
        bind:value={inboundProjectUid}
        onchange={() => void loadInbound(inboundProjectUid)}
      >
        {#each projects as p (p.project_uid)}
          <option value={p.project_uid}>{p.name}</option>
        {/each}
      </select>
    </div>

    {#if inboundProjectUid}
      <form
        onsubmit={(e) => void handleCreateInbound(e)}
        style="max-width: 38rem; margin-bottom: 1rem;"
        data-testid="inbound-create-form"
      >
        <div class="nk-row" style="gap: 0.75rem;">
          <div class="nk-field" style="flex: 1; min-width: 12rem;">
            <label for="nk-inb-name">{t("settings.webhooks.inbound_name_label")}</label>
            <input
              id="nk-inb-name"
              class="nk-input"
              type="text"
              required
              data-testid="inbound-name-input"
              bind:value={inboundName}
            />
          </div>
          <div class="nk-field" style="flex: 1; min-width: 12rem;">
            <label for="nk-inb-evts">{t("settings.webhooks.inbound_events_label")}</label>
            <input
              id="nk-inb-evts"
              class="nk-input"
              type="text"
              data-testid="inbound-events-input"
              bind:value={inboundAllowedEvents}
            />
          </div>
        </div>
        <button
          type="submit"
          class="nk-button nk-button-primary"
          disabled={busy}
          data-testid="inbound-create-btn"
        >
          {t("settings.webhooks.inbound_create_btn")}
        </button>
      </form>

      <h4>{t("settings.webhooks.inbound_sources_title")}</h4>
      {#if inboundSources.length === 0}
        <p class="nk-muted">{t("settings.webhooks.inbound_sources_empty")}</p>
      {:else}
        <ul class="nk-list" style="margin-bottom: 1rem;" data-testid="inbound-sources-list">
          {#each inboundSources as s (s.source_uid)}
            <li class="nk-list-item" data-testid={`inbound-source-row-${s.source_uid}`}>
              <div>
                <strong>{s.name}</strong>
                <span class="nk-muted"> · <code>{s.secret_prefix}</code> · <code>{s.secret_fingerprint}</code></span>
                <div class="nk-muted" style="font-size: 0.85rem;">
                  <code>{buildInboundUrl(s.source_uid, s.inbound_url)}</code>
                </div>
              </div>
            </li>
          {/each}
        </ul>
      {/if}

      <h4>{t("settings.webhooks.inbound_events_title")}</h4>
      {#if inboundEvents.length === 0}
        <p class="nk-muted">{t("settings.webhooks.inbound_events_empty")}</p>
      {:else}
        <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
        <div
          style="overflow-x: auto;"
          role="region"
          aria-label={t("settings.webhooks.inbound_events_title")}
          tabindex="0"
        >
          <table
            style="width: 100%; border-collapse: collapse; font-size: 0.88rem;"
            data-testid="inbound-events-table"
          >
            <thead>
              <tr style="border-bottom: 1px solid var(--nk-border); text-align: left;">
                <th scope="col" style="padding: 0.4rem;">{t("settings.webhooks.col_ext_event_id")}</th>
                <th scope="col" style="padding: 0.4rem;">{t("settings.webhooks.col_event_type")}</th>
                <th scope="col" style="padding: 0.4rem;">{t("settings.webhooks.col_status")}</th>
                <th scope="col" style="padding: 0.4rem;">{t("settings.webhooks.col_received_at")}</th>
              </tr>
            </thead>
            <tbody>
              {#each inboundEvents as ev (ev.inbound_event_uid)}
                <tr
                  style="border-bottom: 1px solid var(--nk-border);"
                  data-testid={`inbound-event-row-${ev.inbound_event_uid}`}
                >
                  <td style="padding: 0.4rem;"><code>{ev.external_event_id}</code></td>
                  <td style="padding: 0.4rem;">{ev.event_type}</td>
                  <td style="padding: 0.4rem;">{ev.status}</td>
                  <td style="padding: 0.4rem;">{formatTs(ev.received_at_ms)}</td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      {/if}
    {/if}
  </section>

  <!-- Bilingual Webhook Event & Signature Spec Guide -->
  <section class="nk-card" data-testid="webhook-spec-guide">
    <h3 style="margin-top: 0;">{t("settings.webhooks.spec_title")}</h3>
    <ul style="margin: 0; padding-left: 1.25rem; display: grid; gap: 0.4rem;">
      <li>{t("settings.webhooks.spec_headers")}</li>
      <li>{t("settings.webhooks.spec_replay")}</li>
      <li>{t("settings.webhooks.spec_summary")}</li>
      <li>{t("settings.webhooks.spec_pickup")}</li>
    </ul>
  </section>
</div>

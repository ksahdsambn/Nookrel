<script lang="ts">
  import { onMount } from "svelte";
  import { apiRequest } from "../api/client";
  import type { ApiError, Translator } from "../contracts/types";
  import type { Locale } from "../i18n/index";

  type WebhookMgmtComponent = typeof import("./WebhookManagementPanel.svelte").default;

  interface AgentTokenMeta {
    token_uid: string;
    agent_uid: string;
    agent_name: string;
    label: string;
    channel: string;
    project_uid: string | null;
    token_prefix: string;
    fingerprint: string;
    expires_at_ms: number;
    last_used_at_ms: number | null;
    revoked_at_ms: number | null;
    revoke_reason: string;
    rotated_from_token_uid: string | null;
    created_at_ms: number;
    status: string;
  }

  interface OneTimeIssuedToken {
    token_uid: string;
    agent_uid: string;
    label: string;
    channel: string;
    project_uid: string | null;
    token_prefix: string;
    fingerprint: string;
    raw_token_once: string;
    expires_at_ms: number;
    ttl_days: number;
    copy_config_json: string;
  }

  interface OAuthDelegationOverview {
    delegation_uid: string;
    client_id: string;
    client_name: string;
    identity_mode: string;
    delegator_user_uid: string | null;
    agent_uid: string;
    scopes: string[];
    project_uids: string[];
    expires_at_ms: number;
    revoked_at_ms: number | null;
    revoke_reason: string;
    created_at_ms: number;
  }

  interface AgentCallLogEntry {
    call_uid: string;
    agent_uid: string;
    token_uid: string | null;
    channel: string;
    operation: string;
    project_uid: string | null;
    outcome: string;
    status_code: number;
    request_id: string;
    created_at_ms: number;
  }

  interface ApiManagementOverview {
    rest_base_url: string;
    openapi_url: string;
    mcp_url: string;
    oauth_protected_resource_url: string;
    oauth_auth_server_url: string;
    auth_guide_zh: string;
    auth_guide_en: string;
    revocation_guide_zh: string;
    revocation_guide_en: string;
    tokens: AgentTokenMeta[];
    oauth_delegations: OAuthDelegationOverview[];
    recent_calls: AgentCallLogEntry[];
  }

  let {
    t,
    locale,
  }: {
    t: Translator;
    locale: Locale;
  } = $props();

  let overview = $state<ApiManagementOverview | null>(null);
  let rotatedTokenOnce = $state<OneTimeIssuedToken | null>(null);
  let copiedKey = $state<string | null>(null);
  let busy = $state(false);
  let errorMsg = $state<string | null>(null);
  let infoMsg = $state<string | null>(null);
  let webhooksOpen = $state(false);
  let WebhookMgmtComp = $state<WebhookMgmtComponent | null>(null);

  async function toggleWebhooks(): Promise<void> {
    webhooksOpen = !webhooksOpen;
    if (webhooksOpen && !WebhookMgmtComp) {
      try {
        const mod = await import("./WebhookManagementPanel.svelte");
        WebhookMgmtComp = mod.default;
      } catch {
        // Ignore aborted chunk preloads during route navigation.
      }
    }
  }

  const restSnippet = $derived(
    overview
      ? `curl -H "Authorization: Bearer <NOOKREL_REST_TOKEN>" "${overview.rest_base_url}/meta"`
      : "",
  );

  const mcpSnippet = $derived(
    overview
      ? JSON.stringify(
          {
            mcpServers: {
              nookrel: {
                transport: "streamable-http",
                url: overview.mcp_url,
                headers: { Authorization: "Bearer <NOOKREL_MCP_TOKEN>" },
              },
            },
          },
          null,
          2,
        )
      : "",
  );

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
    if (!ms) return t("settings.agents.never_used");
    try {
      return new Intl.DateTimeFormat(locale, {
        dateStyle: "short",
        timeStyle: "short",
      }).format(new Date(ms));
    } catch {
      return new Date(ms).toISOString();
    }
  }

  function tokenStatusLabel(st: string): string {
    if (st === "active") return t("settings.agents.token_status_active");
    if (st === "revoked") return t("settings.agents.token_status_revoked");
    if (st === "expired") return t("settings.agents.token_status_expired");
    return st;
  }

  async function copySnippet(key: string, value: string): Promise<void> {
    try {
      if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(value);
      }
    } catch {
      // Fallback gracefully in headless/non-HTTPS browser contexts
    }
    copiedKey = key;
  }

  async function loadOverview(): Promise<void> {
    errorMsg = null;
    try {
      overview = await apiRequest<ApiManagementOverview>("/api/v1/api-management/overview");
    } catch (e) {
      errorMsg = formatErr(e);
    }
  }

  async function rotateToken(tok: AgentTokenMeta): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      rotatedTokenOnce = await apiRequest<OneTimeIssuedToken>(
        `/api/v1/agents/${encodeURIComponent(tok.agent_uid)}/tokens/${encodeURIComponent(tok.token_uid)}/rotate`,
        {
          method: "POST",
          csrf: true,
          body: { revoke_old_immediately: true },
        },
      );
      infoMsg = t("settings.agents.token_rotated");
      await loadOverview();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function revokeToken(tok: AgentTokenMeta): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest(
        `/api/v1/agents/${encodeURIComponent(tok.agent_uid)}/tokens/${encodeURIComponent(tok.token_uid)}/revoke`,
        {
          method: "POST",
          csrf: true,
          body: { reason: "revoked_from_api_management" },
        },
      );
      infoMsg = t("settings.agents.token_revoked");
      await loadOverview();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function revokeDelegation(delegationUid: string): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest(
        `/api/v1/oauth/delegations/${encodeURIComponent(delegationUid)}/revoke`,
        {
          method: "POST",
          csrf: true,
          body: { reason: "revoked_from_api_management" },
        },
      );
      infoMsg = t("settings.api.delegation_revoked");
      await loadOverview();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  onMount(() => {
    void loadOverview();
  });
</script>

<div data-testid="api-management-panel">
  <div class="nk-row" style="justify-content: space-between; margin-bottom: 0.75rem;">
    <div>
      <h2 style="margin: 0 0 0.25rem 0;">{t("settings.api.title")}</h2>
      <p class="nk-muted" style="margin: 0;">{t("settings.api.subtitle")}</p>
    </div>
    <div class="nk-row">
      <button
        type="button"
        class="nk-button"
        aria-pressed={webhooksOpen}
        data-testid="open-webhooks-panel-btn"
        onclick={() => void toggleWebhooks()}
      >
        {webhooksOpen ? t("settings.webhooks.close_btn") : t("settings.webhooks.open_btn")}
      </button>
      <button
        type="button"
        class="nk-button"
        disabled={busy}
        data-testid="api-overview-refresh-btn"
        onclick={() => void loadOverview()}
      >
        {t("settings.api.refresh_btn")}
      </button>
    </div>
  </div>

  {#if webhooksOpen}
    {#if WebhookMgmtComp}
      <WebhookMgmtComp {t} {locale} />
    {:else}
      <p class="nk-muted">{t("ui.state.loading")}</p>
    {/if}
  {/if}

  {#if errorMsg}
    <div class="nk-alert-error" role="alert" data-testid="api-mgmt-error">{errorMsg}</div>
  {/if}
  {#if infoMsg}
    <div class="nk-alert-success" role="status" data-testid="api-mgmt-info">{infoMsg}</div>
  {/if}

  {#if rotatedTokenOnce}
    <section
      class="nk-card"
      style="border-color: var(--nk-accent); background: var(--nk-surface-subtle);"
      data-testid="api-one-time-token-panel"
    >
      <div class="nk-row" style="justify-content: space-between; margin-bottom: 0.5rem;">
        <h3 style="margin: 0;">{t("settings.agents.once_title")}</h3>
        <div class="nk-row">
          <button
            type="button"
            class="nk-button nk-button-primary"
            data-testid="api-copy-rotated-config-btn"
            onclick={() => rotatedTokenOnce && void copySnippet("rotated", rotatedTokenOnce.copy_config_json)}
          >
            {copiedKey === "rotated" ? t("settings.api.copied") : t("settings.agents.copy_config_btn")}
          </button>
          <button
            type="button"
            class="nk-button"
            onclick={() => (rotatedTokenOnce = null)}
          >
            {t("settings.agents.once_dismiss")}
          </button>
        </div>
      </div>
      <div class="nk-alert-error" role="status">{t("settings.agents.once_warning")}</div>
      <code class="nk-mono" style="display: block;" data-testid="api-rotated-raw-token">
        {rotatedTokenOnce.raw_token_once}
      </code>
    </section>
  {/if}

  {#if !overview}
    <p class="nk-muted">{t("ui.state.loading")}</p>
  {:else}
    <!-- Endpoints & Discovery URLs -->
    <section class="nk-card" data-testid="api-endpoints-section">
      <h3 style="margin-top: 0;">{t("settings.api.endpoints_title")}</h3>
      <ul class="nk-list">
        <li class="nk-list-item">
          <div>
            <strong>{t("settings.api.rest_base_url")}</strong>
            <div><code class="nk-mono" data-testid="api-url-rest">{overview.rest_base_url}</code></div>
          </div>
          <button
            type="button"
            class="nk-button"
            data-testid="api-copy-rest"
            onclick={() => overview && void copySnippet("rest", overview.rest_base_url)}
          >
            {copiedKey === "rest" ? t("settings.api.copied") : t("settings.api.copy_btn")}
          </button>
        </li>
        <li class="nk-list-item">
          <div>
            <strong>{t("settings.api.openapi_url")}</strong>
            <div><code class="nk-mono" data-testid="api-url-openapi">{overview.openapi_url}</code></div>
          </div>
          <button
            type="button"
            class="nk-button"
            data-testid="api-copy-openapi"
            onclick={() => overview && void copySnippet("openapi", overview.openapi_url)}
          >
            {copiedKey === "openapi" ? t("settings.api.copied") : t("settings.api.copy_btn")}
          </button>
        </li>
        <li class="nk-list-item">
          <div>
            <strong>{t("settings.api.mcp_url")}</strong>
            <div><code class="nk-mono" data-testid="api-url-mcp">{overview.mcp_url}</code></div>
          </div>
          <button
            type="button"
            class="nk-button"
            data-testid="api-copy-mcp"
            onclick={() => overview && void copySnippet("mcp", overview.mcp_url)}
          >
            {copiedKey === "mcp" ? t("settings.api.copied") : t("settings.api.copy_btn")}
          </button>
        </li>
        <li class="nk-list-item">
          <div>
            <strong>{t("settings.api.oauth_resource_url")}</strong>
            <div>
              <code class="nk-mono" data-testid="api-url-oauth-resource">
                {overview.oauth_protected_resource_url}
              </code>
            </div>
          </div>
          <button
            type="button"
            class="nk-button"
            onclick={() => overview && void copySnippet("oauth_res", overview.oauth_protected_resource_url)}
          >
            {copiedKey === "oauth_res" ? t("settings.api.copied") : t("settings.api.copy_btn")}
          </button>
        </li>
        <li class="nk-list-item">
          <div>
            <strong>{t("settings.api.oauth_server_url")}</strong>
            <div>
              <code class="nk-mono" data-testid="api-url-oauth-server">
                {overview.oauth_auth_server_url}
              </code>
            </div>
          </div>
          <button
            type="button"
            class="nk-button"
            onclick={() => overview && void copySnippet("oauth_srv", overview.oauth_auth_server_url)}
          >
            {copiedKey === "oauth_srv" ? t("settings.api.copied") : t("settings.api.copy_btn")}
          </button>
        </li>
      </ul>

      <div style="margin-top: 1rem;">
        <h4>{t("settings.api.snippet_rest_title")}</h4>
        <div class="nk-row" style="justify-content: space-between; align-items: flex-start;">
          <pre
            class="nk-mono"
            style="margin: 0; flex: 1; white-space: pre-wrap; overflow-wrap: anywhere;"
          >{restSnippet}</pre>
          <button
            type="button"
            class="nk-button"
            data-testid="api-copy-rest-snippet"
            onclick={() => void copySnippet("rest_snippet", restSnippet)}
          >
            {copiedKey === "rest_snippet" ? t("settings.api.copied") : t("settings.api.copy_btn")}
          </button>
        </div>
      </div>

      <div style="margin-top: 1rem;">
        <h4>{t("settings.api.snippet_mcp_title")}</h4>
        <div class="nk-row" style="justify-content: space-between; align-items: flex-start;">
          <pre
            class="nk-mono"
            style="margin: 0; flex: 1; white-space: pre-wrap; overflow-wrap: anywhere;"
          >{mcpSnippet}</pre>
          <button
            type="button"
            class="nk-button"
            data-testid="api-copy-mcp-snippet"
            onclick={() => void copySnippet("mcp_snippet", mcpSnippet)}
          >
            {copiedKey === "mcp_snippet" ? t("settings.api.copied") : t("settings.api.copy_btn")}
          </button>
        </div>
      </div>
    </section>

    <!-- Bilingual Authorization & Revocation Guide -->
    <section class="nk-card" data-testid="api-bilingual-guide">
      <h3 style="margin-top: 0;">{t("settings.api.guides_title")}</h3>
      <h4>{t("settings.api.auth_guide_title")}</h4>
      <p data-testid="api-auth-guide">
        {locale === "zh-CN" ? overview.auth_guide_zh : overview.auth_guide_en}
      </p>
      <h4>{t("settings.api.revocation_guide_title")}</h4>
      <p data-testid="api-revocation-guide">
        {locale === "zh-CN" ? overview.revocation_guide_zh : overview.revocation_guide_en}
      </p>
    </section>

    <!-- Cross-Agent API Tokens Table (ZERO plaintext secrets!) -->
    <section class="nk-card">
      <h3 style="margin-top: 0;">{t("settings.api.tokens_title")}</h3>
      {#if overview.tokens.length === 0}
        <p class="nk-muted">{t("settings.api.tokens_empty")}</p>
      {:else}
        <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
        <div
          style="overflow-x: auto;"
          role="region"
          aria-label={t("settings.api.tokens_title")}
          tabindex="0"
        >
          <table
            style="width: 100%; border-collapse: collapse; font-size: 0.9rem;"
            data-testid="api-tokens-table"
          >
            <thead>
              <tr style="border-bottom: 1px solid var(--nk-border); text-align: left;">
                <th scope="col" style="padding: 0.4rem;">{t("settings.api.col_agent")}</th>
                <th scope="col" style="padding: 0.4rem;">{t("settings.agents.col_prefix")}</th>
                <th scope="col" style="padding: 0.4rem;">{t("settings.agents.col_fingerprint")}</th>
                <th scope="col" style="padding: 0.4rem;">{t("settings.agents.col_channel")}</th>
                <th scope="col" style="padding: 0.4rem;">{t("settings.agents.col_expires")}</th>
                <th scope="col" style="padding: 0.4rem;">{t("settings.agents.col_last_used")}</th>
                <th scope="col" style="padding: 0.4rem;">{t("settings.agents.col_status")}</th>
                <th scope="col" style="padding: 0.4rem;">{t("settings.agents.col_actions")}</th>
              </tr>
            </thead>
            <tbody>
              {#each overview.tokens as tok (tok.token_uid)}
                <tr
                  style="border-bottom: 1px solid var(--nk-border);"
                  data-testid={`api-token-row-${tok.token_uid}`}
                >
                  <td style="padding: 0.4rem;">{tok.agent_name}</td>
                  <td style="padding: 0.4rem;"><code>{tok.token_prefix}</code></td>
                  <td style="padding: 0.4rem;"><code>{tok.fingerprint}</code></td>
                  <td style="padding: 0.4rem;">{tok.channel}</td>
                  <td style="padding: 0.4rem;">{formatTs(tok.expires_at_ms)}</td>
                  <td style="padding: 0.4rem;">{formatTs(tok.last_used_at_ms)}</td>
                  <td style="padding: 0.4rem;">{tokenStatusLabel(tok.status)}</td>
                  <td style="padding: 0.4rem;">
                    {#if tok.status === "active"}
                      <div class="nk-row" style="gap: 0.35rem;">
                        <button
                          type="button"
                          class="nk-button"
                          disabled={busy}
                          data-testid={`api-token-rotate-${tok.token_uid}`}
                          onclick={() => void rotateToken(tok)}
                        >
                          {t("settings.agents.token_rotate")}
                        </button>
                        <button
                          type="button"
                          class="nk-button nk-button-danger"
                          disabled={busy}
                          data-testid={`api-token-revoke-${tok.token_uid}`}
                          onclick={() => void revokeToken(tok)}
                        >
                          {t("settings.agents.token_revoke")}
                        </button>
                      </div>
                    {/if}
                  </td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      {/if}
    </section>

    <!-- OAuth 2.1 Delegations Table -->
    <section class="nk-card">
      <h3 style="margin-top: 0;">{t("settings.api.delegations_title")}</h3>
      {#if overview.oauth_delegations.length === 0}
        <p class="nk-muted">{t("settings.api.delegations_empty")}</p>
      {:else}
        <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
        <div
          style="overflow-x: auto;"
          role="region"
          aria-label={t("settings.api.delegations_title")}
          tabindex="0"
        >
          <table
            style="width: 100%; border-collapse: collapse; font-size: 0.9rem;"
            data-testid="api-delegations-table"
          >
            <thead>
              <tr style="border-bottom: 1px solid var(--nk-border); text-align: left;">
                <th scope="col" style="padding: 0.4rem;">{t("settings.api.col_client")}</th>
                <th scope="col" style="padding: 0.4rem;">{t("settings.api.col_identity")}</th>
                <th scope="col" style="padding: 0.4rem;">{t("settings.api.col_scopes")}</th>
                <th scope="col" style="padding: 0.4rem;">{t("settings.api.col_projects")}</th>
                <th scope="col" style="padding: 0.4rem;">{t("settings.agents.col_expires")}</th>
                <th scope="col" style="padding: 0.4rem;">{t("settings.agents.col_status")}</th>
                <th scope="col" style="padding: 0.4rem;">{t("settings.agents.col_actions")}</th>
              </tr>
            </thead>
            <tbody>
              {#each overview.oauth_delegations as d (d.delegation_uid)}
                <tr
                  style="border-bottom: 1px solid var(--nk-border);"
                  data-testid={`api-delegation-row-${d.delegation_uid}`}
                >
                  <td style="padding: 0.4rem;">{d.client_name}</td>
                  <td style="padding: 0.4rem;">{d.identity_mode}</td>
                  <td style="padding: 0.4rem;">{d.scopes.join(", ")}</td>
                  <td style="padding: 0.4rem;">{d.project_uids.join(", ")}</td>
                  <td style="padding: 0.4rem;">{formatTs(d.expires_at_ms)}</td>
                  <td style="padding: 0.4rem;">
                    {d.revoked_at_ms
                      ? t("settings.agents.token_status_revoked")
                      : t("settings.agents.token_status_active")}
                  </td>
                  <td style="padding: 0.4rem;">
                    {#if !d.revoked_at_ms}
                      <button
                        type="button"
                        class="nk-button nk-button-danger"
                        disabled={busy}
                        data-testid={`api-delegation-revoke-${d.delegation_uid}`}
                        onclick={() => void revokeDelegation(d.delegation_uid)}
                      >
                        {t("settings.api.revoke_delegation")}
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

    <!-- Recent API Call Logs -->
    <section class="nk-card">
      <h3 style="margin-top: 0;">{t("settings.api.calls_title")}</h3>
      {#if overview.recent_calls.length === 0}
        <p class="nk-muted">{t("settings.api.calls_empty")}</p>
      {:else}
        <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
        <div
          style="overflow-x: auto;"
          role="region"
          aria-label={t("settings.api.calls_title")}
          tabindex="0"
        >
          <table
            style="width: 100%; border-collapse: collapse; font-size: 0.9rem;"
            data-testid="api-calls-table"
          >
            <thead>
              <tr style="border-bottom: 1px solid var(--nk-border); text-align: left;">
                <th scope="col" style="padding: 0.4rem;">{t("settings.api.col_agent")}</th>
                <th scope="col" style="padding: 0.4rem;">{t("settings.agents.col_channel")}</th>
                <th scope="col" style="padding: 0.4rem;">{t("settings.api.col_operation")}</th>
                <th scope="col" style="padding: 0.4rem;">{t("settings.api.col_outcome")}</th>
                <th scope="col" style="padding: 0.4rem;">{t("settings.api.col_time")}</th>
              </tr>
            </thead>
            <tbody>
              {#each overview.recent_calls as c (c.call_uid)}
                <tr
                  style="border-bottom: 1px solid var(--nk-border);"
                  data-testid={`api-call-row-${c.call_uid}`}
                >
                  <td style="padding: 0.4rem;"><code>{c.agent_uid}</code></td>
                  <td style="padding: 0.4rem;">{c.channel}</td>
                  <td style="padding: 0.4rem;"><code>{c.operation}</code></td>
                  <td style="padding: 0.4rem;">{c.outcome} ({c.status_code})</td>
                  <td style="padding: 0.4rem;">{formatTs(c.created_at_ms)}</td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      {/if}
    </section>
  {/if}
</div>

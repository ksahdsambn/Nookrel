<script lang="ts">
  import { apiRequest, type ApiError, type SessionUser } from "../api/client";
  import type { Locale } from "../i18n/index";
  import BrandMark from "../ui/BrandMark.svelte";
  import Icon from "../ui/Icon.svelte";
  import { liquidGlass } from "../ui/liquidGlass";
  import {
    buildAuthorizeContextUrl,
    buildAuthorizeDecisionPayload,
    formatExpiryMinutes,
    isWriteScope,
    parseOAuthAuthorizeSearch,
    pickLocalizedRisks,
    pickLocalizedScopeLabel,
    registrationKindI18nKey,
    validateAuthorizeParams,
    type OAuthAuthorizeContext,
    type OAuthAuthorizeContextResponse,
    type OAuthAuthorizeDecisionResult,
  } from "./oauthConsentHelpers";

  type Translator = (id: string, params?: Record<string, string | number | Date>) => string;

  let {
    t,
    locale,
    user,
    search,
    onRedirect,
  }: {
    t: Translator;
    locale: Locale;
    user: SessionUser;
    search: string;
    onRedirect?: (url: string) => void;
  } = $props();

  let loading = $state(true);
  let submitting = $state<"approve" | "deny" | null>(null);
  let redirectingUrl = $state<string | null>(null);
  let errorMsg = $state<string | null>(null);
  let context = $state<OAuthAuthorizeContext | null>(null);
  let selectedProjects = $state<string[]>([]);

  const parsedParams = $derived(parseOAuthAuthorizeSearch(search));
  const paramValidationErrorKey = $derived(validateAuthorizeParams(parsedParams));
  const displayedErrorMsg = $derived(
    paramValidationErrorKey ? t(paramValidationErrorKey) : errorMsg,
  );
  const localizedRisks = $derived(context ? pickLocalizedRisks(context, locale) : []);
  const expiryMinutes = $derived(context ? formatExpiryMinutes(context.expires_in_secs) : 15);
  const hasWriteScope = $derived(
    context ? context.requested_scopes.some((s) => isWriteScope(s)) : false,
  );
  const canApprove = $derived(
    Boolean(context) &&
      !loading &&
      !submitting &&
      !redirectingUrl &&
      (context!.available_projects.length === 0 || selectedProjects.length > 0),
  );

  function formatApiError(err: unknown): string {
    if (err && typeof err === "object") {
      const ae = err as Partial<ApiError>;
      if (typeof ae.message === "string" && ae.message.trim().length > 0) {
        return ae.message;
      }
      if (typeof ae.message_id === "string" && ae.message_id.trim().length > 0) {
        return t(ae.message_id);
      }
    }
    return t("oauth.consent.err_load_failed");
  }

  async function loadConsentContext(): Promise<void> {
    errorMsg = null;
    redirectingUrl = null;
    if (paramValidationErrorKey) {
      loading = false;
      context = null;
      return;
    }
    loading = true;
    try {
      const url = buildAuthorizeContextUrl(parsedParams);
      const res = await apiRequest<OAuthAuthorizeContextResponse>(url);
      context = res.context;
      selectedProjects = res.context.available_projects.map((p) => p.project_uid);
    } catch (err) {
      context = null;
      errorMsg = formatApiError(err);
    } finally {
      loading = false;
    }
  }

  function toggleProject(projectUid: string): void {
    if (selectedProjects.includes(projectUid)) {
      selectedProjects = selectedProjects.filter((uid) => uid !== projectUid);
    } else {
      selectedProjects = [...selectedProjects, projectUid];
    }
  }

  function handleRetryClick(): void {
    void loadConsentContext();
  }

  async function submitDecision(decision: "approve" | "deny"): Promise<void> {
    if (!context || submitting || redirectingUrl) return;
    if (decision === "approve" && context.available_projects.length > 0 && selectedProjects.length === 0) {
      errorMsg = t("oauth.consent.err_select_project");
      return;
    }
    submitting = decision;
    errorMsg = null;
    try {
      const payload = buildAuthorizeDecisionPayload(parsedParams, selectedProjects, decision);
      const res = await apiRequest<OAuthAuthorizeDecisionResult>(
        "/api/v1/oauth/authorize/decision",
        {
          method: "POST",
          csrf: true,
          body: payload,
        },
      );
      redirectingUrl = res.redirect_url;
      if (onRedirect) {
        onRedirect(res.redirect_url);
      } else {
        window.location.assign(res.redirect_url);
      }
    } catch (err) {
      errorMsg = formatApiError(err);
    } finally {
      submitting = null;
    }
  }

  function handleApproveClick(): void {
    void submitDecision("approve");
  }

  function handleDenyClick(): void {
    void submitDecision("deny");
  }

  $effect(() => {
    // Only reload when the authorization query string changes — never on locale toggles.
    void search;
    void loadConsentContext();
  });
</script>

<section class="nk-card nk-oauth-card liquid-glass liquid-glass--modal nk-materialize" use:liquidGlass data-testid="oauth-consent-view">
  <div class="nk-oauth-header">
    <div class="nk-oauth-header-main">
      <BrandMark size={38} />
      <div>
        <h1 class="nk-oauth-title" data-testid="oauth-consent-title">{t("oauth.consent.title")}</h1>
        <p class="nk-muted" style="margin: 0;" data-testid="oauth-consent-subtitle">
          {t("oauth.consent.subtitle", { username: user.username })}
        </p>
      </div>
    </div>
    <span class="nk-oauth-badge nk-oauth-badge-delegated" data-testid="oauth-identity-badge">
      <Icon name="shield" size={14} />
      <span>{t("oauth.consent.identity_delegated_badge")}</span>
    </span>
  </div>

  {#if displayedErrorMsg}
    <div class="nk-alert-error" role="alert" data-testid="oauth-consent-error">
      <p class="nk-oauth-alert-text">{displayedErrorMsg}</p>
      {#if !context && !paramValidationErrorKey}
        <button
          type="button"
          class="nk-button"
          data-testid="oauth-retry-btn"
          onclick={handleRetryClick}
        >
          {t("oauth.consent.retry")}
        </button>
      {/if}
    </div>
  {/if}

  {#if redirectingUrl}
    <div class="nk-alert-success" role="status" data-testid="oauth-redirecting-status">
      <p class="nk-oauth-alert-text">{t("oauth.consent.redirecting")}</p>
    </div>
  {:else if loading}
    <p class="nk-muted" role="status" data-testid="oauth-consent-loading">
      {t("oauth.consent.loading")}
    </p>
  {:else if context}
    <div class="nk-oauth-section" data-testid="oauth-client-section">
      <h2 class="nk-oauth-heading">{t("oauth.consent.client_section_title")}</h2>
      <dl class="nk-oauth-dl">
        <div class="nk-oauth-dl-row">
          <dt>{t("oauth.consent.client_name")}</dt>
          <dd data-testid="oauth-client-name">{context.client_name}</dd>
        </div>
        <div class="nk-oauth-dl-row">
          <dt>{t("oauth.consent.registration_kind")}</dt>
          <dd data-testid="oauth-registration-kind">{t(registrationKindI18nKey(context.registration_kind))}</dd>
        </div>
        <div class="nk-oauth-dl-row">
          <dt>{t("oauth.consent.agent_identity")}</dt>
          <dd data-testid="oauth-agent-identity">
            {t("oauth.consent.agent_identity_value", {
              displayName: context.agent_display_name,
              agentUid: context.agent_uid,
            })}
          </dd>
        </div>
        <div class="nk-oauth-dl-row">
          <dt>{t("oauth.consent.resource_audience")}</dt>
          <dd class="nk-mono nk-oauth-mono-inline" data-testid="oauth-resource-audience">
            {context.resource_audience}
          </dd>
        </div>
        <div class="nk-oauth-dl-row">
          <dt>{t("oauth.consent.redirect_uri")}</dt>
          <dd class="nk-mono nk-oauth-mono-inline" data-testid="oauth-redirect-uri">
            {context.redirect_uri}
          </dd>
        </div>
        <div class="nk-oauth-dl-row">
          <dt>{t("oauth.consent.expiry_label")}</dt>
          <dd data-testid="oauth-expiry-value">
            {t("oauth.consent.expiry_minutes", { minutes: expiryMinutes })}
          </dd>
        </div>
      </dl>
    </div>

    <div class="nk-oauth-section" data-testid="oauth-projects-section">
      <h2 class="nk-oauth-heading">{t("oauth.consent.projects_section_title")}</h2>
      {#if context.available_projects.length === 0}
        <p class="nk-muted" data-testid="oauth-projects-empty">
          {t("oauth.consent.projects_empty")}
        </p>
      {:else}
        <p class="nk-muted">{t("oauth.consent.projects_hint")}</p>
        <ul class="nk-list" data-testid="oauth-project-list">
          {#each context.available_projects as proj (proj.project_uid)}
            <li class="nk-list-item nk-oauth-project-item">
              <label class="nk-oauth-checkbox-label">
                <input
                  type="checkbox"
                  data-testid={`oauth-project-checkbox-${proj.project_uid}`}
                  checked={selectedProjects.includes(proj.project_uid)}
                  onchange={() => toggleProject(proj.project_uid)}
                />
                <span class="nk-oauth-project-name">{proj.project_name}</span>
              </label>
              <span class="nk-muted nk-oauth-project-roles">
                {t("oauth.consent.project_roles", {
                  userRole: proj.user_role,
                  agentRole: proj.agent_role,
                })}
              </span>
            </li>
          {/each}
        </ul>
      {/if}
    </div>

    <div class="nk-oauth-section" data-testid="oauth-scopes-section">
      <div class="nk-row nk-oauth-section-head">
        <h2 class="nk-oauth-heading">{t("oauth.consent.scopes_section_title")}</h2>
        {#if hasWriteScope}
          <span class="nk-oauth-badge nk-oauth-badge-write" data-testid="oauth-has-write-badge">
            {t("oauth.consent.contains_write_badge")}
          </span>
        {:else}
          <span class="nk-oauth-badge nk-oauth-badge-read" data-testid="oauth-readonly-badge">
            {t("oauth.consent.readonly_only_badge")}
          </span>
        {/if}
      </div>
      <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
      <div
        class="nk-oauth-scroll-region"
        role="region"
        aria-label={t("oauth.consent.scopes_section_title")}
        tabindex="0"
      >
        <ul class="nk-list" data-testid="oauth-scope-list">
          {#each context.requested_scopes as sc (sc.scope)}
            <li class="nk-list-item nk-oauth-scope-item" data-testid={`oauth-scope-${sc.scope}`}>
              <div class="nk-oauth-scope-main">
                <span class="nk-oauth-scope-label">
                  {pickLocalizedScopeLabel(sc, locale)}
                </span>
                <code class="nk-oauth-scope-code">{sc.scope}</code>
              </div>
              <span
                class={isWriteScope(sc)
                  ? "nk-oauth-badge nk-oauth-badge-write"
                  : "nk-oauth-badge nk-oauth-badge-read"}
              >
                {isWriteScope(sc)
                  ? t("oauth.consent.access_write")
                  : t("oauth.consent.access_read")}
              </span>
            </li>
          {/each}
        </ul>
      </div>
    </div>

    <div class="nk-oauth-section nk-oauth-risks-box" data-testid="oauth-risks-section">
      <h2 class="nk-oauth-heading nk-oauth-risk-heading">
        <Icon name="alert" size={16} />
        <span>{t("oauth.consent.risks_section_title")}</span>
      </h2>
      <p class="nk-oauth-risk-note">{t("oauth.consent.ceiling_notice")}</p>
      {#if localizedRisks.length > 0}
        <ul class="nk-oauth-risk-list" data-testid="oauth-risk-list">
          {#each localizedRisks as notice, idx (idx)}
            <li>{notice}</li>
          {/each}
        </ul>
      {/if}
    </div>

    <div class="nk-oauth-actions" data-testid="oauth-consent-actions">
      <button
        type="button"
        class="nk-button nk-button-primary liquid-glass-primary"
        data-testid="oauth-approve-btn"
        disabled={!canApprove}
        onclick={handleApproveClick}
      >
        <Icon name="check" size={16} />
        <span>{submitting === "approve" ? t("oauth.consent.submitting") : t("oauth.consent.approve_btn")}</span>
      </button>
      <button
        type="button"
        class="nk-button nk-button-danger"
        data-testid="oauth-deny-btn"
        disabled={Boolean(submitting || redirectingUrl)}
        onclick={handleDenyClick}
      >
        <Icon name="close" size={16} />
        <span>{submitting === "deny" ? t("oauth.consent.submitting") : t("oauth.consent.deny_btn")}</span>
      </button>
    </div>
  {/if}
</section>

<style>
  .nk-oauth-card {
    --oauth-delegated-bg: rgba(56, 189, 248, 0.16);
    --oauth-delegated-fg: #bae6fd;
    --oauth-read-bg: rgba(45, 212, 191, 0.16);
    --oauth-read-fg: #99f6e4;
    --oauth-write-bg: rgba(245, 158, 11, 0.18);
    --oauth-write-fg: #fde68a;
    --oauth-risk-bg: rgba(245, 158, 11, 0.12);
    --oauth-risk-fg: #fde68a;
    --oauth-risk-muted: #fcd34d;

    max-width: 46rem;
    width: 100%;
    margin: 0.5rem auto 2rem;
    padding: 1.75rem;
    border-radius: 1.5rem;
  }

  :global(html[data-theme="light"]) .nk-oauth-card {
    --oauth-delegated-bg: rgba(2, 132, 199, 0.12);
    --oauth-delegated-fg: #0c4a6e;
    --oauth-read-bg: rgba(13, 148, 136, 0.12);
    --oauth-read-fg: #115e59;
    --oauth-write-bg: rgba(217, 119, 6, 0.14);
    --oauth-write-fg: #78350f;
    --oauth-risk-bg: rgba(245, 158, 11, 0.12);
    --oauth-risk-fg: #78350f;
    --oauth-risk-muted: #92400e;
  }

  .nk-oauth-header {
    display: flex;
    flex-wrap: wrap;
    align-items: flex-start;
    justify-content: space-between;
    gap: var(--nk-space-sm);
    margin-bottom: var(--nk-space-md);
  }

  .nk-oauth-header-main {
    display: flex;
    align-items: center;
    gap: 0.85rem;
    min-width: 0;
  }

  .nk-oauth-title {
    margin: 0 0 0.2rem 0;
    font-size: 1.42rem;
    font-weight: 700;
    letter-spacing: -0.02em;
    line-height: 1.25;
  }

  .nk-oauth-heading {
    margin: 0 0 var(--nk-space-sm) 0;
    font-size: 1rem;
    font-weight: 600;
    letter-spacing: -0.01em;
    line-height: 1.35;
  }

  .nk-oauth-risk-heading {
    display: inline-flex;
    align-items: center;
    gap: 0.45rem;
    color: var(--oauth-risk-fg);
  }

  .nk-oauth-section {
    padding-top: var(--nk-space-md);
    margin-top: var(--nk-space-md);
    border-top: 1px solid var(--nk-divider);
  }

  .nk-oauth-section-head {
    justify-content: space-between;
    margin-bottom: var(--nk-space-sm);
  }

  .nk-oauth-section-head .nk-oauth-heading {
    margin-bottom: 0;
  }

  .nk-oauth-dl {
    margin: 0;
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 0.55rem;
  }

  .nk-oauth-dl-row {
    display: grid;
    grid-template-columns: 11rem minmax(0, 1fr);
    gap: var(--nk-space-sm);
    align-items: baseline;
  }

  .nk-oauth-dl-row dt {
    font-weight: 600;
    color: var(--nk-text-muted);
    font-size: 0.88rem;
  }

  .nk-oauth-dl-row dd {
    margin: 0;
    word-break: break-word;
  }

  .nk-oauth-mono-inline {
    padding: 0.2rem 0.5rem;
    font-size: 0.84rem;
  }

  .nk-oauth-badge {
    display: inline-flex;
    align-items: center;
    gap: 0.35rem;
    padding: 0.26rem 0.68rem;
    border-radius: 999px;
    font-size: 0.78rem;
    font-weight: 600;
    line-height: 1.25;
  }

  .nk-oauth-badge-delegated {
    background: var(--oauth-delegated-bg);
    color: var(--oauth-delegated-fg);
  }

  .nk-oauth-badge-read {
    background: var(--oauth-read-bg);
    color: var(--oauth-read-fg);
  }

  .nk-oauth-badge-write {
    background: var(--oauth-write-bg);
    color: var(--oauth-write-fg);
  }

  .nk-oauth-card :global(.nk-list) {
    gap: 0;
  }

  .nk-oauth-card :global(.nk-list-item) {
    border: none;
    border-radius: 0;
    padding: 0.65rem 0.35rem;
    background: transparent;
  }

  .nk-oauth-card :global(.nk-list-item + .nk-list-item) {
    border-top: 1px solid var(--nk-divider);
  }

  .nk-oauth-checkbox-label {
    display: inline-flex;
    align-items: center;
    gap: 0.5rem;
    cursor: pointer;
    font-weight: 600;
  }

  .nk-oauth-project-roles {
    font-size: 0.84rem;
  }

  .nk-oauth-scroll-region {
    overflow-x: auto;
    max-width: 100%;
  }

  .nk-oauth-scope-main {
    display: flex;
    flex-direction: column;
    gap: 0.15rem;
  }

  .nk-oauth-scope-label {
    font-weight: 600;
  }

  .nk-oauth-scope-code {
    font-family: var(--nk-font-mono);
    font-size: 0.8rem;
    color: var(--nk-text-muted);
  }

  .nk-oauth-risks-box {
    background: var(--oauth-risk-bg);
    border: none;
    border-radius: 1rem;
    padding: 1rem 1.15rem;
    margin-top: var(--nk-space-md);
  }

  .nk-oauth-risk-note {
    margin: 0;
    font-size: 0.9rem;
    color: var(--oauth-risk-muted);
  }

  .nk-oauth-risk-list {
    margin: 0.45rem 0 0 1.25rem;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 0.35rem;
    font-size: 0.88rem;
    color: var(--oauth-risk-fg);
  }

  .nk-oauth-alert-text {
    margin: 0 0 0.5rem 0;
  }

  .nk-oauth-actions {
    display: flex;
    flex-wrap: wrap;
    gap: var(--nk-space-sm);
    margin-top: var(--nk-space-lg);
    padding-top: var(--nk-space-md);
    border-top: 1px solid var(--nk-divider);
  }

  .nk-oauth-actions .nk-button {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 0.4rem;
  }

  @media (max-width: 640px) {
    .nk-oauth-card {
      padding: 1.25rem;
      border-radius: 1.25rem;
    }

    .nk-oauth-dl-row {
      grid-template-columns: 1fr;
      gap: 0.15rem;
    }

    .nk-oauth-actions {
      flex-direction: column;
    }

    .nk-oauth-actions .nk-button {
      width: 100%;
    }
  }
</style>

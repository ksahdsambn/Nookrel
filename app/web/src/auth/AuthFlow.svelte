<script lang="ts">
  import { fade } from "svelte/transition";
  import { apiRequest, setCsrfToken } from "../api/client";
  import type { ApiError, AuthStatus, SessionUser, Translator } from "../contracts/types";
  import type { Locale } from "../i18n/index";
  import BrandMark from "../ui/BrandMark.svelte";
  import Icon from "../ui/Icon.svelte";
  import { liquidGlass } from "../ui/liquidGlass";

  type OwnerRecoveryComponent = typeof import("../settings/OwnerRecoveryPanel.svelte").default;

  let {
    t,
    locale,
    status,
    routePath,
    onNavigate,
    onAuthenticated,
    onInitialized,
  }: {
    t: Translator;
    locale: Locale;
    status: AuthStatus;
    routePath: string;
    onNavigate: (path: string) => void;
    onAuthenticated: (user: SessionUser, csrfToken: string, effectiveLocale: string) => Promise<void>;
    onInitialized: () => Promise<void>;
  } = $props();

  // Setup state
  let initToken = $state("");
  let teamName = $state("");
  let setupUsername = $state("");
  let setupEmail = $state("");
  let setupPassword = $state("");
  let recoveryOnce = $state<string | null>(null);

  // Login state (single box for username or bound email)
  let loginIdentifier = $state("");
  let loginPassword = $state("");

  // Invite state
  let inviteToken = $state("");
  let inviteUsername = $state("");
  let inviteEmail = $state("");
  let invitePassword = $state("");
  let inviteDone = $state(false);

  // Reset password state
  let resetEmail = $state("");
  let resetToken = $state("");
  let resetNewPassword = $state("");
  let resetRequested = $state(false);
  let resetConfirmed = $state(false);

  // Email verify state
  let verifyToken = $state("");
  let verifyDone = $state(false);

  // Forced password change state
  let forceCurrentPwd = $state("");
  let forceNewPwd = $state("");

  let busy = $state(false);
  let errorMsg = $state<string | null>(null);
  let OwnerRecoveryComp = $state<OwnerRecoveryComponent | null>(null);

  const authViewKey = $derived.by(() => {
    if (status.authenticated && status.user?.must_change_password) return "force_pwd";
    if (recoveryOnce) return "recovery_once";
    if (!status.initialized) return "setup";
    if (routePath.startsWith("/invite")) return "invite";
    if (routePath.startsWith("/reset-password")) return "reset";
    if (routePath.startsWith("/restore-recover")) return "restore_recover";
    if (routePath.startsWith("/verify-email")) return "verify";
    return "login";
  });

  $effect(() => {
    if (routePath.startsWith("/restore-recover") && !OwnerRecoveryComp) {
      void import("../settings/OwnerRecoveryPanel.svelte")
        .then((m) => {
          OwnerRecoveryComp = m.default;
        })
        .catch(() => {});
    }
    if (routePath.startsWith("/invite/")) {
      const tok = decodeURIComponent(routePath.slice("/invite/".length));
      if (tok && !inviteToken) inviteToken = tok;
    } else if (routePath.startsWith("/reset-password/")) {
      const tok = decodeURIComponent(routePath.slice("/reset-password/".length));
      if (tok && !resetToken) resetToken = tok;
    } else if (routePath.startsWith("/verify-email/")) {
      const tok = decodeURIComponent(routePath.slice("/verify-email/".length));
      if (tok && !verifyToken) verifyToken = tok;
    }
  });

  function formatApiError(err: unknown): string {
    if (err && typeof err === "object" && "message_id" in err) {
      const ae = err as ApiError;
      return t(ae.message_id);
    }
    return t("system.error.internal");
  }

  async function submitSetup(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    busy = true;
    errorMsg = null;
    try {
      const res = await apiRequest<{ recovery_credential_once: string }>("/api/v1/auth/setup", {
        method: "POST",
        body: {
          init_token: initToken,
          team_name: teamName,
          admin_username: setupUsername,
          admin_email: setupEmail.trim() || null,
          admin_password: setupPassword,
          visitor_locale: locale,
        },
      });
      recoveryOnce = res.recovery_credential_once;
      await onInitialized();
    } catch (e) {
      errorMsg = formatApiError(e);
    } finally {
      busy = false;
    }
  }

  async function submitLogin(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    busy = true;
    errorMsg = null;
    try {
      const res = await apiRequest<{
        csrf_token: string;
        effective_locale: string;
        user: SessionUser;
      }>("/api/v1/auth/login", {
        method: "POST",
        body: {
          identifier: loginIdentifier,
          password: loginPassword,
          visitor_locale: locale,
        },
      });
      loginPassword = "";
      await onAuthenticated(res.user, res.csrf_token, res.effective_locale);
    } catch (e) {
      errorMsg = formatApiError(e);
    } finally {
      busy = false;
    }
  }

  async function submitInvite(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    busy = true;
    errorMsg = null;
    try {
      await apiRequest("/api/v1/auth/invites/accept", {
        method: "POST",
        body: {
          token: inviteToken,
          username: inviteUsername,
          email: inviteEmail.trim() || null,
          password: invitePassword,
          visitor_locale: locale,
        },
      });
      inviteDone = true;
    } catch (e) {
      errorMsg = formatApiError(e);
    } finally {
      busy = false;
    }
  }

  async function submitResetRequest(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    busy = true;
    errorMsg = null;
    try {
      await apiRequest("/api/v1/auth/password/reset-request", {
        method: "POST",
        body: { email: resetEmail },
      });
      resetRequested = true;
    } catch (e) {
      errorMsg = formatApiError(e);
    } finally {
      busy = false;
    }
  }

  async function submitResetConfirm(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    busy = true;
    errorMsg = null;
    try {
      await apiRequest("/api/v1/auth/password/reset-confirm", {
        method: "POST",
        body: { token: resetToken, new_password: resetNewPassword },
      });
      resetConfirmed = true;
      resetNewPassword = "";
    } catch (e) {
      errorMsg = formatApiError(e);
    } finally {
      busy = false;
    }
  }

  async function submitVerifyEmail(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    busy = true;
    errorMsg = null;
    try {
      await apiRequest("/api/v1/auth/email/verify-confirm", {
        method: "POST",
        body: { token: verifyToken },
      });
      verifyDone = true;
    } catch (e) {
      errorMsg = formatApiError(e);
    } finally {
      busy = false;
    }
  }

  async function submitForceChangePassword(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    busy = true;
    errorMsg = null;
    try {
      await apiRequest("/api/v1/auth/password/change", {
        method: "POST",
        csrf: true,
        body: {
          current_password: forceCurrentPwd,
          new_password: forceNewPwd,
        },
      });
      setCsrfToken(null);
      forceCurrentPwd = "";
      forceNewPwd = "";
      await onInitialized();
      onNavigate("/login");
    } catch (e) {
      errorMsg = formatApiError(e);
    } finally {
      busy = false;
    }
  }
</script>

<section class="nk-card nk-auth-card liquid-glass liquid-glass--modal nk-materialize" use:liquidGlass aria-live="polite">
  <div class="nk-auth-brand">
    <div class="nk-auth-brand-halo" aria-hidden="true">
      <BrandMark size={42} />
    </div>
  </div>

  {#if errorMsg}
    <div class="nk-alert-error nk-auth-alert" role="alert" data-testid="auth-error">
      <Icon name="alert" size={16} />
      <span>{errorMsg}</span>
    </div>
  {/if}

  {#key authViewKey}
    <div in:fade={{ duration: 180 }}>
      {#if status.authenticated && status.user?.must_change_password}
        <h1 class="nk-auth-heading">{t("auth.force_pwd.title")}</h1>
        <form onsubmit={(e) => void submitForceChangePassword(e)}>
          <div class="nk-field">
            <label for="nk-force-cur">{t("auth.force_pwd.current")}</label>
            <input
              id="nk-force-cur"
              class="nk-input"
              type="password"
              autocomplete="current-password"
              bind:value={forceCurrentPwd}
              required
            />
          </div>
          <div class="nk-field">
            <label for="nk-force-new">{t("auth.force_pwd.next")}</label>
            <input
              id="nk-force-new"
              class="nk-input"
              type="password"
              autocomplete="new-password"
              bind:value={forceNewPwd}
              required
            />
          </div>
          <button type="submit" class="nk-button nk-button-primary liquid-glass-primary nk-auth-submit" disabled={busy}>
            {t("auth.force_pwd.submit")}
          </button>
        </form>
      {:else if recoveryOnce}
        <h1 class="nk-auth-heading">{t("auth.setup.done_title")}</h1>
        <p class="nk-muted nk-auth-sub">{t("auth.setup.recovery_warning")}</p>
        <p class="nk-mono nk-auth-recovery-code" data-testid="setup-recovery-credential">{recoveryOnce}</p>
        <button
          type="button"
          class="nk-button nk-button-primary liquid-glass-primary nk-auth-submit"
          onclick={() => {
            recoveryOnce = null;
            onNavigate("/login");
          }}
        >
          {t("auth.setup.goto_login")}
        </button>
      {:else if !status.initialized}
        <h1 class="nk-auth-heading">{t("auth.setup.title")}</h1>
        <p class="nk-muted nk-auth-sub">{t("auth.setup.subtitle")}</p>
        <form onsubmit={(e) => void submitSetup(e)}>
          <div class="nk-field">
            <label for="nk-setup-token">{t("auth.setup.init_token")}</label>
            <input id="nk-setup-token" class="nk-input" type="password" bind:value={initToken} required />
          </div>
          <div class="nk-field">
            <label for="nk-setup-team">{t("auth.setup.team_name")}</label>
            <input id="nk-setup-team" class="nk-input" type="text" bind:value={teamName} required />
          </div>
          <div class="nk-field">
            <label for="nk-setup-user">{t("auth.setup.admin_username")}</label>
            <input
              id="nk-setup-user"
              class="nk-input"
              type="text"
              autocomplete="username"
              bind:value={setupUsername}
              required
            />
          </div>
          <div class="nk-field">
            <label for="nk-setup-email">{t("auth.setup.admin_email")}</label>
            <input
              id="nk-setup-email"
              class="nk-input"
              type="email"
              autocomplete="email"
              bind:value={setupEmail}
            />
          </div>
          <div class="nk-field">
            <label for="nk-setup-pwd">{t("auth.setup.admin_password")}</label>
            <input
              id="nk-setup-pwd"
              class="nk-input"
              type="password"
              autocomplete="new-password"
              bind:value={setupPassword}
              required
            />
          </div>
          <button type="submit" class="nk-button nk-button-primary liquid-glass-primary nk-auth-submit" disabled={busy}>
            {t("auth.setup.submit")}
          </button>
        </form>
      {:else if routePath.startsWith("/invite")}
        <h1 class="nk-auth-heading">{t("auth.invite.title")}</h1>
        {#if inviteDone}
          <div class="nk-alert-success nk-auth-alert" role="status">
            <Icon name="check" size={16} />
            <span>{t("auth.invite.success")}</span>
          </div>
          <button type="button" class="nk-button nk-button-primary liquid-glass-primary nk-auth-submit" onclick={() => onNavigate("/login")}>
            {t("auth.nav.back_login")}
          </button>
        {:else}
          <form onsubmit={(e) => void submitInvite(e)}>
            <div class="nk-field">
              <label for="nk-inv-token">{t("auth.invite.token")}</label>
              <input id="nk-inv-token" class="nk-input" type="text" bind:value={inviteToken} required />
            </div>
            <div class="nk-field">
              <label for="nk-inv-user">{t("auth.invite.username")}</label>
              <input
                id="nk-inv-user"
                class="nk-input"
                type="text"
                autocomplete="username"
                bind:value={inviteUsername}
                required
              />
            </div>
            <div class="nk-field">
              <label for="nk-inv-email">{t("auth.invite.email")}</label>
              <input
                id="nk-inv-email"
                class="nk-input"
                type="email"
                autocomplete="email"
                bind:value={inviteEmail}
              />
            </div>
            <div class="nk-field">
              <label for="nk-inv-pwd">{t("auth.invite.password")}</label>
              <input
                id="nk-inv-pwd"
                class="nk-input"
                type="password"
                autocomplete="new-password"
                bind:value={invitePassword}
                required
              />
            </div>
            <div class="nk-auth-action-stack">
              <button type="submit" class="nk-button nk-button-primary liquid-glass-primary nk-auth-submit" disabled={busy}>
                {t("auth.invite.submit")}
              </button>
              <button type="button" class="nk-button-link nk-auth-back-link" onclick={() => onNavigate("/login")}>
                <Icon name="arrow-left" size={14} />
                <span>{t("auth.nav.back_login")}</span>
              </button>
            </div>
          </form>
        {/if}
      {:else if routePath.startsWith("/reset-password")}
        <h1 class="nk-auth-heading">{t("auth.reset.title")}</h1>
        {#if !status.mail_enabled}
          <p class="nk-muted nk-auth-sub">{t("auth.reset.mail_disabled_hint")}</p>
        {/if}
        {#if resetRequested}
          <div class="nk-alert-success nk-auth-alert" role="status">
            <Icon name="check" size={16} />
            <span>{t("auth.reset.request_submitted")}</span>
          </div>
        {/if}
        {#if resetConfirmed}
          <div class="nk-alert-success nk-auth-alert" role="status">
            <Icon name="check" size={16} />
            <span>{t("auth.reset.confirmed")}</span>
          </div>
        {/if}
        <form onsubmit={(e) => void submitResetRequest(e)}>
          <div class="nk-field">
            <label for="nk-reset-email">{t("auth.reset.email")}</label>
            <input
              id="nk-reset-email"
              class="nk-input"
              type="email"
              autocomplete="email"
              bind:value={resetEmail}
              required
            />
          </div>
          <button type="submit" class="nk-button nk-auth-submit" disabled={busy}>
            {t("auth.reset.request_submit")}
          </button>
        </form>
        <hr class="nk-auth-divider" />
        <form onsubmit={(e) => void submitResetConfirm(e)}>
          <div class="nk-field">
            <label for="nk-reset-token">{t("auth.reset.token")}</label>
            <input id="nk-reset-token" class="nk-input" type="text" bind:value={resetToken} required />
          </div>
          <div class="nk-field">
            <label for="nk-reset-pwd">{t("auth.reset.new_password")}</label>
            <input
              id="nk-reset-pwd"
              class="nk-input"
              type="password"
              autocomplete="new-password"
              bind:value={resetNewPassword}
              required
            />
          </div>
          <div class="nk-auth-action-stack">
            <button type="submit" class="nk-button nk-button-primary liquid-glass-primary nk-auth-submit" disabled={busy}>
              {t("auth.reset.confirm_submit")}
            </button>
            <button type="button" class="nk-button-link nk-auth-back-link" onclick={() => onNavigate("/login")}>
              <Icon name="arrow-left" size={14} />
              <span>{t("auth.nav.back_login")}</span>
            </button>
          </div>
        </form>
      {:else if routePath.startsWith("/restore-recover")}
        {#if OwnerRecoveryComp}
          <OwnerRecoveryComp
            {t}
            onRecovered={async () => {
              onNavigate("/settings/backups");
              await onInitialized();
            }}
            onBackLogin={() => onNavigate("/login")}
          />
        {:else}
          <p class="nk-muted" style="text-align: center;">{t("ui.state.loading")}</p>
        {/if}
      {:else if routePath.startsWith("/verify-email")}
        <h1 class="nk-auth-heading">{t("auth.verify.title")}</h1>
        {#if verifyDone}
          <div class="nk-alert-success nk-auth-alert" role="status">
            <Icon name="check" size={16} />
            <span>{t("auth.verify.confirmed")}</span>
          </div>
        {:else}
          <form onsubmit={(e) => void submitVerifyEmail(e)}>
            <div class="nk-field">
              <label for="nk-verify-tok">{t("auth.reset.token")}</label>
              <input id="nk-verify-tok" class="nk-input" type="text" bind:value={verifyToken} required />
            </div>
            <button type="submit" class="nk-button nk-button-primary liquid-glass-primary nk-auth-submit" disabled={busy}>
              {t("auth.verify.submit")}
            </button>
          </form>
        {/if}
        <div class="nk-auth-action-stack" style="margin-top: 0.75rem;">
          <button type="button" class="nk-button-link nk-auth-back-link" onclick={() => onNavigate("/login")}>
            <Icon name="arrow-left" size={14} />
            <span>{t("auth.nav.back_login")}</span>
          </button>
        </div>
      {:else}
        <h1 class="nk-auth-heading">{t("auth.login.title")}</h1>
        <p class="nk-muted nk-auth-sub">{t("auth.login.subtitle")}</p>
        <form onsubmit={(e) => void submitLogin(e)} data-testid="login-form">
          <div class="nk-field">
            <label for="nk-login-id">{t("auth.login.identifier")}</label>
            <input
              id="nk-login-id"
              name="username"
              class="nk-input"
              type="text"
              autocomplete="username"
              bind:value={loginIdentifier}
              required
            />
          </div>
          <div class="nk-field">
            <label for="nk-login-pwd">{t("auth.login.password")}</label>
            <input
              id="nk-login-pwd"
              name="password"
              class="nk-input"
              type="password"
              autocomplete="current-password"
              bind:value={loginPassword}
              required
            />
          </div>
          <button type="submit" class="nk-button nk-button-primary liquid-glass-primary nk-auth-submit" disabled={busy}>
            {t("auth.login.submit")}
          </button>
        </form>
        <div class="nk-auth-links">
          <button type="button" class="nk-button-link" onclick={() => onNavigate("/reset-password")}>
            {t("auth.login.forgot_link")}
          </button>
          <button type="button" class="nk-button-link" onclick={() => onNavigate("/invite")}>
            {t("auth.login.invite_link")}
          </button>
          <button
            type="button"
            class="nk-button-link"
            data-testid="owner-recovery-link"
            onclick={() => onNavigate("/restore-recover")}
          >
            {t("auth.login.owner_recovery_link")}
          </button>
        </div>
        <div class="nk-auth-footer-note">
          <Icon name="shield" size={14} />
          <p class="nk-muted">{t("auth.login.recovery_note")}</p>
        </div>
      {/if}
    </div>
  {/key}
</section>

<style>
  .nk-auth-card {
    max-width: 28rem;
    width: 100%;
    margin: 0.75rem auto 1.5rem;
    padding: 2rem 1.85rem 1.75rem;
    border-radius: 1.5rem;
  }

  .nk-auth-brand {
    display: flex;
    justify-content: center;
    margin-bottom: 1.15rem;
  }

  .nk-auth-brand-halo {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    padding: 0.45rem;
    border-radius: 1.15rem;
    background: radial-gradient(circle, rgba(56, 189, 248, 0.22), rgba(45, 212, 191, 0.06) 65%, transparent 100%);
  }

  .nk-auth-heading {
    margin: 0 0 0.35rem;
    font-size: 1.48rem;
    font-weight: 700;
    letter-spacing: -0.025em;
    line-height: 1.2;
    text-align: center;
  }

  .nk-auth-sub {
    margin: 0 0 1.35rem;
    font-size: 0.9rem;
    text-align: center;
  }

  .nk-auth-alert {
    display: flex;
    align-items: flex-start;
    gap: 0.5rem;
    font-size: 0.88rem;
  }

  .nk-auth-submit {
    width: 100%;
    justify-content: center;
    padding: 0.68rem 1rem;
    font-weight: 600;
    margin-top: 0.25rem;
  }

  .nk-auth-recovery-code {
    margin: 0 0 1.15rem;
    padding: 0.85rem 1rem;
    font-size: 0.92rem;
    text-align: center;
  }

  .nk-auth-action-stack {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 0.65rem;
  }

  .nk-auth-back-link {
    display: inline-flex;
    align-items: center;
    gap: 0.35rem;
    text-decoration: none;
    font-size: 0.88rem;
  }

  .nk-auth-divider {
    border: none;
    border-top: 1px solid var(--nk-divider);
    margin: 1.25rem 0;
  }

  .nk-auth-links {
    display: flex;
    flex-wrap: wrap;
    justify-content: center;
    gap: 0.35rem 1rem;
    margin-top: 1.15rem;
    padding-top: 1rem;
    border-top: 1px solid var(--nk-divider);
  }

  .nk-auth-links :global(.nk-button-link) {
    font-size: 0.84rem;
    text-decoration: none;
  }

  .nk-auth-links :global(.nk-button-link:hover) {
    text-decoration: underline;
  }

  .nk-auth-footer-note {
    display: flex;
    align-items: flex-start;
    gap: 0.45rem;
    margin-top: 1rem;
    color: var(--nk-text-muted);
  }

  .nk-auth-footer-note p {
    margin: 0;
    font-size: 0.78rem;
    line-height: 1.45;
  }

  @media (max-width: 480px) {
    .nk-auth-card {
      padding: 1.5rem 1.25rem;
      border-radius: 1.25rem;
    }
  }
</style>

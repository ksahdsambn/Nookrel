<script lang="ts">
  import type { Component } from "svelte";
  import { apiRequest, type ApiError, type AuthStatus, type SessionUser, setCsrfToken } from "../api/client";
  import type { Locale } from "../i18n/index";

  type Translator = (id: string, params?: Record<string, string | number | Date>) => string;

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
  let OwnerRecoveryComp = $state<Component<any> | null>(null);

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

<section class="nk-card nk-auth-card" aria-live="polite">
  {#if errorMsg}
    <div class="nk-alert-error" role="alert" data-testid="auth-error">{errorMsg}</div>
  {/if}

  {#if status.authenticated && status.user?.must_change_password}
    <h1>{t("auth.force_pwd.title")}</h1>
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
      <button type="submit" class="nk-button nk-button-primary" disabled={busy}>
        {t("auth.force_pwd.submit")}
      </button>
    </form>
  {:else if recoveryOnce}
    <h1>{t("auth.setup.done_title")}</h1>
    <p>{t("auth.setup.recovery_warning")}</p>
    <p class="nk-mono" data-testid="setup-recovery-credential">{recoveryOnce}</p>
    <button
      type="button"
      class="nk-button nk-button-primary"
      onclick={() => {
        recoveryOnce = null;
        onNavigate("/login");
      }}
    >
      {t("auth.setup.goto_login")}
    </button>
  {:else if !status.initialized}
    <h1>{t("auth.setup.title")}</h1>
    <p class="nk-muted">{t("auth.setup.subtitle")}</p>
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
      <button type="submit" class="nk-button nk-button-primary" disabled={busy}>
        {t("auth.setup.submit")}
      </button>
    </form>
  {:else if routePath.startsWith("/invite")}
    <h1>{t("auth.invite.title")}</h1>
    {#if inviteDone}
      <div class="nk-alert-success" role="status">{t("auth.invite.success")}</div>
      <button type="button" class="nk-button nk-button-primary" onclick={() => onNavigate("/login")}>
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
        <div class="nk-row">
          <button type="submit" class="nk-button nk-button-primary" disabled={busy}>
            {t("auth.invite.submit")}
          </button>
          <button type="button" class="nk-button-link" onclick={() => onNavigate("/login")}>
            {t("auth.nav.back_login")}
          </button>
        </div>
      </form>
    {/if}
  {:else if routePath.startsWith("/reset-password")}
    <h1>{t("auth.reset.title")}</h1>
    {#if !status.mail_enabled}
      <p class="nk-muted">{t("auth.reset.mail_disabled_hint")}</p>
    {/if}
    {#if resetRequested}
      <div class="nk-alert-success" role="status">{t("auth.reset.request_submitted")}</div>
    {/if}
    {#if resetConfirmed}
      <div class="nk-alert-success" role="status">{t("auth.reset.confirmed")}</div>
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
      <button type="submit" class="nk-button" disabled={busy}>
        {t("auth.reset.request_submit")}
      </button>
    </form>
    <hr />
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
      <div class="nk-row">
        <button type="submit" class="nk-button nk-button-primary" disabled={busy}>
          {t("auth.reset.confirm_submit")}
        </button>
        <button type="button" class="nk-button-link" onclick={() => onNavigate("/login")}>
          {t("auth.nav.back_login")}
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
      <p class="nk-muted">{t("ui.state.loading")}</p>
    {/if}
  {:else if routePath.startsWith("/verify-email")}
    <h1>{t("auth.verify.title")}</h1>
    {#if verifyDone}
      <div class="nk-alert-success" role="status">{t("auth.verify.confirmed")}</div>
    {:else}
      <form onsubmit={(e) => void submitVerifyEmail(e)}>
        <div class="nk-field">
          <label for="nk-verify-tok">{t("auth.reset.token")}</label>
          <input id="nk-verify-tok" class="nk-input" type="text" bind:value={verifyToken} required />
        </div>
        <button type="submit" class="nk-button nk-button-primary" disabled={busy}>
          {t("auth.verify.submit")}
        </button>
      </form>
    {/if}
    <button type="button" class="nk-button-link" onclick={() => onNavigate("/login")}>
      {t("auth.nav.back_login")}
    </button>
  {:else}
    <h1>{t("auth.login.title")}</h1>
    <p class="nk-muted">{t("auth.login.subtitle")}</p>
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
      <button type="submit" class="nk-button nk-button-primary" disabled={busy}>
        {t("auth.login.submit")}
      </button>
    </form>
    <div class="nk-row" style="margin-top: 1rem;">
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
    <p class="nk-muted" style="margin-top: 1rem;">{t("auth.login.recovery_note")}</p>
  {/if}
</section>

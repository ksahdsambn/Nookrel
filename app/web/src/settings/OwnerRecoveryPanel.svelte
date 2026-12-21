<script lang="ts">
  import { apiRequest, setCsrfToken, type ApiError } from "../api/client";

  type Translator = (id: string, params?: Record<string, string | number | Date>) => string;

  let {
    t,
    onRecovered,
    onBackLogin,
  }: {
    t: Translator;
    onRecovered: () => Promise<void>;
    onBackLogin: () => void;
  } = $props();

  let usernameOrEmail = $state("");
  let recoveryCode = $state("");
  let newPassword = $state("");
  let busy = $state(false);
  let errorMsg = $state<string | null>(null);

  function formatErr(err: unknown): string {
    if (err && typeof err === "object" && "message_id" in err) {
      const ae = err as ApiError;
      const tr = t(ae.message_id);
      if (tr && tr !== ae.message_id) return tr;
      if (ae.message) return ae.message;
    }
    return t("system.error.internal");
  }

  async function submitRecover(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    busy = true;
    errorMsg = null;
    try {
      const res = await apiRequest<{ csrf_token?: string }>(
        "/api/v1/admin/backups/restore/owner-recover",
        {
          method: "POST",
          body: {
            username_or_email: usernameOrEmail.trim(),
            recovery_code: recoveryCode.trim(),
            new_password: newPassword.trim() || undefined,
          },
        },
      );
      if (res.csrf_token) {
        setCsrfToken(res.csrf_token);
      }
      newPassword = "";
      await onRecovered();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }
</script>

<div data-testid="login-owner-recovery-panel">
  <h1>{t("settings.backup.owner_recover_title")}</h1>
  <p class="nk-muted">{t("settings.backup.owner_recover_subtitle")}</p>
  {#if errorMsg}
    <div class="nk-alert-error" role="alert" data-testid="owner-recover-error">{errorMsg}</div>
  {/if}
  <form onsubmit={(e) => void submitRecover(e)}>
    <div class="nk-field">
      <label for="nk-login-rec-user">{t("settings.backup.owner_recover_user")}</label>
      <input
        id="nk-login-rec-user"
        class="nk-input"
        type="text"
        required
        data-testid="login-recover-user-input"
        bind:value={usernameOrEmail}
      />
    </div>
    <div class="nk-field">
      <label for="nk-login-rec-code">{t("settings.backup.owner_recover_code")}</label>
      <input
        id="nk-login-rec-code"
        class="nk-input"
        type="text"
        required
        data-testid="login-recover-code-input"
        bind:value={recoveryCode}
      />
    </div>
    <div class="nk-field">
      <label for="nk-login-rec-pwd">{t("settings.backup.owner_recover_pwd")}</label>
      <input
        id="nk-login-rec-pwd"
        class="nk-input"
        type="password"
        autocomplete="new-password"
        data-testid="login-recover-pwd-input"
        bind:value={newPassword}
      />
    </div>
    <div class="nk-row" style="gap: 0.5rem;">
      <button
        type="submit"
        class="nk-button nk-button-primary"
        disabled={busy}
        data-testid="login-recover-submit-btn"
      >
        {t("settings.backup.owner_recover_btn")}
      </button>
      <button type="button" class="nk-button-link" onclick={onBackLogin}>
        {t("auth.nav.back_login")}
      </button>
    </div>
  </form>
</div>

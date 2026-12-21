<script lang="ts">
  import { onMount } from "svelte";
  import { apiRequest, type ApiError, type AuthStatus, type SessionDevice, type SessionUser } from "../api/client";

  type Translator = (id: string, params?: Record<string, string | number | Date>) => string;

  let {
    t,
    status,
    user,
    onLogout,
    onRefreshStatus,
  }: {
    t: Translator;
    status: AuthStatus;
    user: SessionUser;
    onLogout: (allDevices: boolean) => Promise<void>;
    onRefreshStatus: () => Promise<void>;
  } = $props();

  let devices = $state<SessionDevice[]>([]);
  let members = $state<SessionUser[]>([]);
  let errorMsg = $state<string | null>(null);
  let infoMsg = $state<string | null>(null);
  let busy = $state(false);

  // Password change
  let curPwd = $state("");
  let newPwd = $state("");

  // Reauth & identifier change
  let reauthPwd = $state("");
  let newUsername = $state("");
  let newEmail = $state("");

  // Admin create user
  let createUsername = $state("");
  let createEmail = $state("");
  let createPassword = $state("");

  // Admin invite
  let inviteTargetUser = $state("");
  let inviteTargetEmail = $state("");
  let inviteSendMail = $state(false);
  let lastInvitePath = $state<string | null>(null);
  let lastTempPwd = $state<string | null>(null);

  function formatApiError(err: unknown): string {
    if (err && typeof err === "object" && "message_id" in err) {
      return t((err as ApiError).message_id);
    }
    return t("system.error.internal");
  }

  async function loadSessions(): Promise<void> {
    try {
      const res = await apiRequest<{ sessions: SessionDevice[] }>("/api/v1/auth/sessions");
      devices = res.sessions;
    } catch (e) {
      errorMsg = formatApiError(e);
    }
  }

  async function loadMembers(): Promise<void> {
    if (user.team_role !== "root_admin") return;
    try {
      const res = await apiRequest<{ users: SessionUser[] }>("/api/v1/auth/admin/users");
      members = res.users;
    } catch {
      // ignore if non-admin
    }
  }

  async function revokeDevice(sessionUid: string): Promise<void> {
    busy = true;
    errorMsg = null;
    try {
      await apiRequest("/api/v1/auth/sessions/revoke", {
        method: "POST",
        csrf: true,
        body: { session_uid: sessionUid },
      });
      await loadSessions();
    } catch (e) {
      errorMsg = formatApiError(e);
    } finally {
      busy = false;
    }
  }

  async function submitPasswordChange(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    busy = true;
    errorMsg = null;
    try {
      await apiRequest("/api/v1/auth/password/change", {
        method: "POST",
        csrf: true,
        body: { current_password: curPwd, new_password: newPwd },
      });
      curPwd = "";
      newPwd = "";
      await onRefreshStatus();
    } catch (e) {
      errorMsg = formatApiError(e);
    } finally {
      busy = false;
    }
  }

  async function submitReauth(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest("/api/v1/auth/reauth", {
        method: "POST",
        csrf: true,
        body: { password: reauthPwd },
      });
      reauthPwd = "";
      infoMsg = t("auth.account.reauth_ok");
    } catch (e) {
      errorMsg = formatApiError(e);
    } finally {
      busy = false;
    }
  }

  async function submitIdentifierChange(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest("/api/v1/auth/identifier/change", {
        method: "POST",
        csrf: true,
        body: {
          new_username: newUsername.trim() || null,
          new_email: newEmail.trim() || null,
        },
      });
      infoMsg = t("auth.account.identifier_saved");
      await onRefreshStatus();
    } catch (e) {
      errorMsg = formatApiError(e);
    } finally {
      busy = false;
    }
  }

  async function requestEmailVerify(): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest("/api/v1/auth/email/verify-request", { method: "POST", csrf: true });
      infoMsg = t("auth.account.verify_email_sent");
    } catch (e) {
      errorMsg = formatApiError(e);
    } finally {
      busy = false;
    }
  }

  async function submitAdminCreateUser(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      const res = await apiRequest<{ username: string }>("/api/v1/auth/admin/users", {
        method: "POST",
        csrf: true,
        body: {
          username: createUsername,
          email: createEmail.trim() || null,
          password: createPassword,
        },
      });
      infoMsg = t("auth.admin.create_user_ok", { username: res.username });
      createUsername = "";
      createEmail = "";
      createPassword = "";
      await loadMembers();
    } catch (e) {
      errorMsg = formatApiError(e);
    } finally {
      busy = false;
    }
  }

  async function submitAdminInvite(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    busy = true;
    errorMsg = null;
    lastInvitePath = null;
    try {
      const res = await apiRequest<{ invite_path: string }>("/api/v1/auth/admin/invites", {
        method: "POST",
        csrf: true,
        body: {
          target_username: inviteTargetUser.trim() || null,
          target_email: inviteTargetEmail.trim() || null,
          send_email: inviteSendMail,
        },
      });
      lastInvitePath = res.invite_path;
      inviteTargetUser = "";
      inviteTargetEmail = "";
    } catch (e) {
      errorMsg = formatApiError(e);
    } finally {
      busy = false;
    }
  }

  async function issueTempPassword(targetUserUid: string): Promise<void> {
    busy = true;
    errorMsg = null;
    lastTempPwd = null;
    try {
      const res = await apiRequest<{ temp_password_once: string }>(
        "/api/v1/auth/admin/temp-password",
        {
          method: "POST",
          csrf: true,
          body: { target_user_uid: targetUserUid },
        },
      );
      lastTempPwd = res.temp_password_once;
    } catch (e) {
      errorMsg = formatApiError(e);
    } finally {
      busy = false;
    }
  }

  onMount(() => {
    void loadSessions();
    void loadMembers();
  });
</script>

<section class="nk-card">
  <h1>{t("auth.account.title")}</h1>
  <p data-testid="signed-in-banner">
    {t("auth.account.signed_in_as", { username: user.username, role: user.team_role })}
  </p>
  <div class="nk-row">
    <button type="button" class="nk-button" data-testid="logout-single" onclick={() => void onLogout(false)}>
      {t("auth.account.logout")}
    </button>
    <button type="button" class="nk-button nk-button-danger" data-testid="logout-all" onclick={() => void onLogout(true)}>
      {t("auth.account.logout_all")}
    </button>
    {#if user.email && !user.email_verified}
      <button type="button" class="nk-button" onclick={() => void requestEmailVerify()}>
        {t("auth.account.verify_email_btn")}
      </button>
    {/if}
  </div>
</section>

{#if errorMsg}
  <div class="nk-alert-error" role="alert">{errorMsg}</div>
{/if}
{#if infoMsg}
  <div class="nk-alert-success" role="status">{infoMsg}</div>
{/if}

<section class="nk-card">
  <h2>{t("auth.account.sessions_title")}</h2>
  <ul class="nk-list" data-testid="session-list">
    {#each devices as dev (dev.session_uid)}
      <li class="nk-list-item">
        <span>{dev.device_label} ({dev.source_ip})</span>
        {#if dev.is_current}
          <span class="nk-muted">{t("auth.account.session_current")}</span>
        {:else}
          <button type="button" class="nk-button" disabled={busy} onclick={() => void revokeDevice(dev.session_uid)}>
            {t("auth.account.session_revoke")}
          </button>
        {/if}
      </li>
    {/each}
  </ul>
</section>

<section class="nk-card">
  <h2>{t("auth.account.password_title")}</h2>
  <form onsubmit={(e) => void submitPasswordChange(e)}>
    <div class="nk-field">
      <label for="nk-cur-pwd">{t("auth.account.current_password")}</label>
      <input id="nk-cur-pwd" class="nk-input" type="password" autocomplete="current-password" bind:value={curPwd} required />
    </div>
    <div class="nk-field">
      <label for="nk-new-pwd">{t("auth.account.new_password")}</label>
      <input id="nk-new-pwd" class="nk-input" type="password" autocomplete="new-password" bind:value={newPwd} required />
    </div>
    <button type="submit" class="nk-button nk-button-primary" disabled={busy}>
      {t("auth.account.password_submit")}
    </button>
  </form>
</section>

<section class="nk-card">
  <h2>{t("auth.account.identifier_title")}</h2>
  <form onsubmit={(e) => void submitReauth(e)} style="margin-bottom: 1rem;">
    <div class="nk-field">
      <label for="nk-reauth-pwd">{t("auth.account.reauth_password")}</label>
      <input id="nk-reauth-pwd" class="nk-input" type="password" autocomplete="current-password" bind:value={reauthPwd} required />
    </div>
    <button type="submit" class="nk-button" disabled={busy}>
      {t("auth.account.reauth_submit")}
    </button>
  </form>
  <form onsubmit={(e) => void submitIdentifierChange(e)}>
    <div class="nk-field">
      <label for="nk-id-user">{t("auth.account.new_username")}</label>
      <input id="nk-id-user" class="nk-input" type="text" autocomplete="username" bind:value={newUsername} />
    </div>
    <div class="nk-field">
      <label for="nk-id-email">{t("auth.account.new_email")}</label>
      <input id="nk-id-email" class="nk-input" type="email" autocomplete="email" bind:value={newEmail} />
    </div>
    <button type="submit" class="nk-button nk-button-primary" disabled={busy}>
      {t("auth.account.identifier_submit")}
    </button>
  </form>
</section>

{#if user.team_role === "root_admin"}
  <section class="nk-card" data-testid="admin-panel">
    <h2>{t("auth.admin.title")}</h2>
    <h3>{t("auth.admin.create_user_title")}</h3>
    <form onsubmit={(e) => void submitAdminCreateUser(e)} style="margin-bottom: 1.25rem;">
      <div class="nk-field">
        <label for="nk-adm-user">{t("auth.invite.username")}</label>
        <input id="nk-adm-user" class="nk-input" type="text" bind:value={createUsername} required />
      </div>
      <div class="nk-field">
        <label for="nk-adm-email">{t("auth.invite.email")}</label>
        <input id="nk-adm-email" class="nk-input" type="email" bind:value={createEmail} />
      </div>
      <div class="nk-field">
        <label for="nk-adm-pwd">{t("auth.invite.password")}</label>
        <input id="nk-adm-pwd" class="nk-input" type="password" autocomplete="new-password" bind:value={createPassword} required />
      </div>
      <button type="submit" class="nk-button nk-button-primary" disabled={busy}>
        {t("auth.admin.create_user_submit")}
      </button>
    </form>

    <h3>{t("auth.admin.invite_title")}</h3>
    <form onsubmit={(e) => void submitAdminInvite(e)} style="margin-bottom: 1.25rem;">
      <div class="nk-field">
        <label for="nk-adm-inv-user">{t("auth.admin.invite_target_user")}</label>
        <input id="nk-adm-inv-user" class="nk-input" type="text" bind:value={inviteTargetUser} />
      </div>
      <div class="nk-field">
        <label for="nk-adm-inv-email">{t("auth.admin.invite_target_email")}</label>
        <input id="nk-adm-inv-email" class="nk-input" type="email" bind:value={inviteTargetEmail} />
      </div>
      {#if status.mail_enabled}
        <label class="nk-row" style="margin-bottom: 0.75rem;">
          <input type="checkbox" bind:checked={inviteSendMail} />
          <span>{t("auth.admin.invite_send_mail")}</span>
        </label>
      {/if}
      <button type="submit" class="nk-button nk-button-primary" disabled={busy}>
        {t("auth.admin.invite_submit")}
      </button>
    </form>
    {#if lastInvitePath}
      <p class="nk-mono" data-testid="issued-invite-path">{t("auth.admin.invite_created", { path: lastInvitePath })}</p>
    {/if}

    <h3>{t("auth.admin.members_title")}</h3>
    {#if lastTempPwd}
      <p class="nk-mono" data-testid="issued-temp-pwd">{t("auth.admin.temp_pwd_result", { password: lastTempPwd })}</p>
    {/if}
    <ul class="nk-list">
      {#each members as m (m.user_uid)}
        <li class="nk-list-item">
          <span>{m.username} ({m.team_role})</span>
          {#if m.user_uid !== user.user_uid}
            <button type="button" class="nk-button" disabled={busy} onclick={() => void issueTempPassword(m.user_uid)}>
              {t("auth.admin.issue_temp_pwd")}
            </button>
          {/if}
        </li>
      {/each}
    </ul>
  </section>
{/if}

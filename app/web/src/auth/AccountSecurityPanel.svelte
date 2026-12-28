<script lang="ts">
  import { onMount } from "svelte";
  import { apiRequest, type ApiError, type AuthStatus, type SessionDevice, type SessionUser } from "../api/client";
  import Icon from "../ui/Icon.svelte";
  import { liquidGlass } from "../ui/liquidGlass";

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
  const humanMembers = $derived(members.filter((m) => m.account_kind !== "agent"));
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
  let createRole = $state<"member" | "root_admin">("member");

  // Admin invite
  let inviteTargetUser = $state("");
  let inviteTargetEmail = $state("");
  let inviteRole = $state<"member" | "root_admin">("member");
  let inviteSendMail = $state(false);
  let lastInvitePath = $state<string | null>(null);
  let lastTempPwd = $state<string | null>(null);

  function formatApiError(err: unknown): string {
    if (err && typeof err === "object" && "message_id" in err) {
      const apiErr = err as ApiError;
      const base = t(apiErr.message_id);
      const detail = typeof apiErr.message === "string" ? apiErr.message.trim() : "";
      if (detail && detail !== base && apiErr.code === "INVALID_INPUT") {
        return `${base} (${detail})`;
      }
      return base;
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
          team_role: createRole,
        },
      });
      infoMsg = t("auth.admin.create_user_ok", { username: res.username });
      createUsername = "";
      createEmail = "";
      createPassword = "";
      createRole = "member";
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
          team_role: inviteRole,
          send_email: inviteSendMail,
        },
      });
      lastInvitePath = res.invite_path;
      inviteTargetUser = "";
      inviteTargetEmail = "";
      inviteRole = "member";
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

<div class="nk-sec-stack">
  <section class="liquid-glass nk-sec-card nk-materialize" use:liquidGlass>
    <div class="nk-sec-head">
      <span class="nk-sec-icon" aria-hidden="true">
        <Icon name="shield" size={18} />
      </span>
      <div>
        <h1>{t("auth.account.title")}</h1>
        <p class="nk-sec-banner" data-testid="signed-in-banner">
          {t("auth.account.signed_in_as", { username: user.username, role: user.team_role })}
        </p>
      </div>
      <div class="nk-sec-status-chips">
        <span class={`liquid-glass-chip nk-sec-chip ${user.team_role === "root_admin" ? "is-admin" : ""}`}>
          {user.team_role}
        </span>
        {#if user.email}
          <span class={`liquid-glass-chip nk-sec-chip ${user.email_verified ? "is-ok" : "is-warn"}`}>
            <Icon name={user.email_verified ? "check" : "alert"} size={12} />
            <span>{user.email}</span>
          </span>
        {/if}
      </div>
    </div>
    <div class="nk-sec-actions">
      <button type="button" class="nk-button nk-sec-btn" data-testid="logout-single" onclick={() => void onLogout(false)}>
        <Icon name="logout" size={14} />
        <span>{t("auth.account.logout")}</span>
      </button>
      <button type="button" class="nk-button nk-button-danger nk-sec-btn" data-testid="logout-all" onclick={() => void onLogout(true)}>
        <Icon name="logout" size={14} />
        <span>{t("auth.account.logout_all")}</span>
      </button>
      {#if user.email && !user.email_verified}
        <button type="button" class="nk-button liquid-glass-primary nk-sec-btn" onclick={() => void requestEmailVerify()}>
          <Icon name="check" size={14} />
          <span>{t("auth.account.verify_email_btn")}</span>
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

  <section class="liquid-glass nk-sec-card nk-stagger" style="--stagger-i: 1;" use:liquidGlass>
    <div class="nk-sec-subhead">
      <Icon name="globe" size={17} />
      <h2>{t("auth.account.sessions_title")}</h2>
      <span class="liquid-glass-chip nk-sec-chip nk-tabular">{devices.length}</span>
    </div>
    <ul class="nk-sec-list" data-testid="session-list">
      {#each devices as dev (dev.session_uid)}
        <li class="nk-sec-row">
          <span class="nk-sec-dev-label">{dev.device_label} <span class="nk-muted nk-tabular">({dev.source_ip})</span></span>
          {#if dev.is_current}
            <span class="liquid-glass-chip nk-sec-chip is-ok">
              <span class="nk-pulse-dot" aria-hidden="true"></span>
              <span>{t("auth.account.session_current")}</span>
            </span>
          {:else}
            <button type="button" class="nk-button nk-sec-btn" disabled={busy} onclick={() => void revokeDevice(dev.session_uid)}>
              {t("auth.account.session_revoke")}
            </button>
          {/if}
        </li>
      {/each}
    </ul>
  </section>

  <section class="liquid-glass nk-sec-card nk-stagger" style="--stagger-i: 2;" use:liquidGlass>
    <div class="nk-sec-subhead">
      <Icon name="key" size={17} />
      <h2>{t("auth.account.password_title")}</h2>
    </div>
    <form class="nk-sec-form" onsubmit={(e) => void submitPasswordChange(e)}>
      <div class="nk-field">
        <label for="nk-cur-pwd">{t("auth.account.current_password")}</label>
        <input id="nk-cur-pwd" class="nk-input" type="password" autocomplete="current-password" bind:value={curPwd} required />
      </div>
      <div class="nk-field">
        <label for="nk-new-pwd">{t("auth.account.new_password")}</label>
        <input id="nk-new-pwd" class="nk-input" type="password" autocomplete="new-password" bind:value={newPwd} required />
      </div>
      <button type="submit" class="nk-button liquid-glass-primary" disabled={busy}>
        {t("auth.account.password_submit")}
      </button>
    </form>
  </section>

  <section class="liquid-glass nk-sec-card nk-stagger" style="--stagger-i: 3;" use:liquidGlass>
    <div class="nk-sec-subhead">
      <Icon name="user" size={17} />
      <h2>{t("auth.account.identifier_title")}</h2>
    </div>
    <form class="nk-sec-form" onsubmit={(e) => void submitReauth(e)}>
      <div class="nk-field">
        <label for="nk-reauth-pwd">{t("auth.account.reauth_password")}</label>
        <input id="nk-reauth-pwd" class="nk-input" type="password" autocomplete="current-password" bind:value={reauthPwd} required />
      </div>
      <button type="submit" class="nk-button" disabled={busy}>
        {t("auth.account.reauth_submit")}
      </button>
    </form>
    <div class="nk-sec-divider"></div>
    <form class="nk-sec-form" onsubmit={(e) => void submitIdentifierChange(e)}>
      <div class="nk-field">
        <label for="nk-id-user">{t("auth.account.new_username")}</label>
        <input id="nk-id-user" class="nk-input" type="text" autocomplete="username" bind:value={newUsername} />
      </div>
      <div class="nk-field">
        <label for="nk-id-email">{t("auth.account.new_email")}</label>
        <input id="nk-id-email" class="nk-input" type="email" autocomplete="email" bind:value={newEmail} />
      </div>
      <button type="submit" class="nk-button liquid-glass-primary" disabled={busy}>
        {t("auth.account.identifier_submit")}
      </button>
    </form>
  </section>

  {#if user.team_role === "root_admin"}
    <section class="liquid-glass nk-sec-card nk-stagger" style="--stagger-i: 4;" use:liquidGlass data-testid="admin-panel">
      <div class="nk-sec-subhead">
        <Icon name="settings" size={17} />
        <h2>{t("auth.admin.title")}</h2>
      </div>

      <h3>{t("auth.admin.create_user_title")}</h3>
      <form class="nk-sec-form" onsubmit={(e) => void submitAdminCreateUser(e)}>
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
        <div class="nk-field">
          <label for="nk-adm-role">{t("auth.admin.team_role")}</label>
          <select id="nk-adm-role" class="nk-input" data-testid="adm-create-role" bind:value={createRole}>
            <option value="member">{t("settings.members.role_member_option")}</option>
            <option value="root_admin">{t("settings.members.role_admin_option")}</option>
          </select>
        </div>
        <button type="submit" class="nk-button liquid-glass-primary" disabled={busy}>
          {t("auth.admin.create_user_submit")}
        </button>
      </form>

      <div class="nk-sec-divider"></div>

      <h3>{t("auth.admin.invite_title")}</h3>
      <form class="nk-sec-form" onsubmit={(e) => void submitAdminInvite(e)}>
        <div class="nk-field">
          <label for="nk-adm-inv-user">{t("auth.admin.invite_target_user")}</label>
          <input id="nk-adm-inv-user" class="nk-input" type="text" bind:value={inviteTargetUser} />
        </div>
        <div class="nk-field">
          <label for="nk-adm-inv-email">{t("auth.admin.invite_target_email")}</label>
          <input id="nk-adm-inv-email" class="nk-input" type="email" bind:value={inviteTargetEmail} />
        </div>
        <div class="nk-field">
          <label for="nk-adm-inv-role">{t("settings.members.invite_role")}</label>
          <select id="nk-adm-inv-role" class="nk-input" data-testid="adm-invite-role" bind:value={inviteRole}>
            <option value="member">{t("settings.members.role_member_option")}</option>
            <option value="root_admin">{t("settings.members.role_admin_option")}</option>
          </select>
        </div>
        {#if status.mail_enabled}
          <label class="nk-row" style="margin-bottom: 0.75rem;">
            <input type="checkbox" bind:checked={inviteSendMail} />
            <span>{t("auth.admin.invite_send_mail")}</span>
          </label>
        {/if}
        <button type="submit" class="nk-button liquid-glass-primary" disabled={busy}>
          {t("auth.admin.invite_submit")}
        </button>
      </form>
      {#if lastInvitePath}
        <p class="nk-mono nk-sec-callout" data-testid="issued-invite-path">{t("auth.admin.invite_created", { path: lastInvitePath })}</p>
      {/if}

      <div class="nk-sec-divider"></div>

      <h3>{t("auth.admin.members_title")}</h3>
      {#if lastTempPwd}
        <p class="nk-mono nk-sec-callout" data-testid="issued-temp-pwd">{t("auth.admin.temp_pwd_result", { password: lastTempPwd })}</p>
      {/if}
      <ul class="nk-sec-list">
        {#each humanMembers as m (m.user_uid)}
          <li class="nk-sec-row">
            <span>
              <strong>{m.username}</strong>
              <span class="nk-muted"> ({m.team_role})</span>
            </span>
            {#if m.user_uid !== user.user_uid}
              <button type="button" class="nk-button nk-sec-btn" disabled={busy} onclick={() => void issueTempPassword(m.user_uid)}>
                <Icon name="key" size={13} />
                <span>{t("auth.admin.issue_temp_pwd")}</span>
              </button>
            {/if}
          </li>
        {/each}
      </ul>
    </section>
  {/if}
</div>

<style>
  .nk-sec-stack {
    display: flex;
    flex-direction: column;
    gap: 1rem;
    min-width: 0;
  }

  .nk-sec-card {
    border-radius: 1.25rem;
    padding: 1.3rem 1.4rem;
    min-width: 0;
  }

  .nk-sec-head {
    display: flex;
    flex-wrap: wrap;
    align-items: flex-start;
    gap: 0.75rem;
    margin-bottom: 1rem;
  }

  .nk-sec-icon {
    width: 2.3rem;
    height: 2.3rem;
    border-radius: 0.75rem;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex-shrink: 0;
    color: #0284c7;
    background: rgba(56, 189, 248, 0.16);
  }

  :global(html[data-theme="dark"]) .nk-sec-icon {
    color: #7dd3fc;
  }

  .nk-sec-head h1 {
    margin: 0;
    font-size: 1.2rem;
    font-weight: 700;
    letter-spacing: -0.015em;
  }

  .nk-sec-banner {
    margin: 0.18rem 0 0 0;
    font-size: 0.9rem;
    color: var(--nk-text-muted);
  }

  .nk-sec-status-chips {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.4rem;
    margin-left: auto;
  }

  .nk-sec-chip {
    display: inline-flex;
    align-items: center;
    gap: 0.3rem;
    padding: 0.14rem 0.55rem;
    border-radius: 999px;
    font-size: 0.74rem;
    font-weight: 600;
    color: var(--nk-text-muted);
    background: rgba(148, 163, 184, 0.14);
  }

  .nk-sec-chip.is-admin {
    color: #4f46e5;
    background: rgba(129, 140, 248, 0.16);
  }

  .nk-sec-chip.is-ok {
    color: #0f766e;
    background: rgba(45, 212, 191, 0.16);
  }

  .nk-sec-chip.is-warn {
    color: #92400e;
    background: rgba(251, 191, 36, 0.18);
  }

  :global(html[data-theme="dark"]) .nk-sec-chip.is-admin {
    color: #c4b5fd;
  }

  :global(html[data-theme="dark"]) .nk-sec-chip.is-ok {
    color: #5eead4;
  }

  :global(html[data-theme="dark"]) .nk-sec-chip.is-warn {
    color: #fcd34d;
  }

  .nk-sec-actions {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.5rem;
    padding-top: 0.85rem;
    border-top: 1px solid rgba(148, 163, 184, 0.14);
  }

  .nk-sec-btn {
    display: inline-flex;
    align-items: center;
    gap: 0.35rem;
    padding: 0.38rem 0.8rem;
    font-size: 0.84rem;
  }

  .nk-sec-subhead {
    display: flex;
    align-items: center;
    gap: 0.5rem;
    margin-bottom: 0.9rem;
    color: var(--nk-text);
  }

  .nk-sec-subhead h2 {
    margin: 0;
    font-size: 1.05rem;
    font-weight: 650;
  }

  .nk-sec-card h3 {
    margin: 0 0 0.75rem 0;
    font-size: 0.95rem;
    font-weight: 650;
    color: var(--nk-text);
  }

  .nk-sec-form {
    max-width: 28rem;
  }

  .nk-sec-divider {
    height: 1px;
    background: rgba(148, 163, 184, 0.16);
    margin: 1.35rem 0;
  }

  .nk-sec-list {
    list-style: none;
    padding: 0;
    margin: 0;
    display: flex;
    flex-direction: column;
  }

  .nk-sec-row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 0.5rem 1rem;
    padding: 0.65rem 0.4rem;
    border-radius: 0.65rem;
    transition: background-color 140ms ease;
  }

  .nk-sec-row + .nk-sec-row {
    border-top: 1px solid rgba(148, 163, 184, 0.13);
    border-top-left-radius: 0;
    border-top-right-radius: 0;
  }

  .nk-sec-row:hover {
    background: rgba(148, 163, 184, 0.07);
  }

  .nk-sec-dev-label {
    font-size: 0.9rem;
    overflow-wrap: anywhere;
  }

  .nk-sec-callout {
    margin: 0.85rem 0 0 0;
    padding: 0.65rem 0.8rem;
    border-radius: 0.75rem;
    background: rgba(56, 189, 248, 0.1);
  }

  .nk-tabular {
    font-variant-numeric: tabular-nums;
  }

  @media (max-width: 640px) {
    .nk-sec-card {
      padding: 1rem 0.95rem;
      border-radius: 1.05rem;
    }

    .nk-sec-status-chips {
      margin-left: 0;
    }
  }
</style>

<script lang="ts">
  import { onMount } from "svelte";
  import { apiRequest, type ApiError, type AuthStatus, type SessionUser } from "../api/client";
  import AccountSecurityPanel from "../auth/AccountSecurityPanel.svelte";
  import { SUPPORTED_LOCALES, type Locale } from "../i18n/index";
  import ViewStateBanner from "../ui/ViewStateBanner.svelte";

  type Translator = (id: string, params?: Record<string, string | number | Date>) => string;

  export interface PrefsShape {
    default_home: "projects" | "mine";
    avatar_color: string;
    avatar_initials: string;
    timezone: string;
  }

  let {
    t,
    locale,
    status,
    user,
    prefs,
    routePath,
    onNavigate,
    onSelectLocale,
    onPrefsUpdated,
    onLogout,
    onRefreshStatus,
  }: {
    t: Translator;
    locale: Locale;
    status: AuthStatus;
    user: SessionUser;
    prefs: PrefsShape;
    routePath: string;
    onNavigate: (path: string) => void;
    onSelectLocale: (next: Locale) => Promise<void>;
    onPrefsUpdated: (next: PrefsShape) => void;
    onLogout: (allDevices: boolean) => Promise<void>;
    onRefreshStatus: () => Promise<void>;
  } = $props();

  let avatarColor = $state("#1d4ed8");
  let avatarInitials = $state("");
  let defaultHome = $state<"projects" | "mine">("projects");
  let timezone = $state("UTC");
  let members = $state<SessionUser[]>([]);
  let busy = $state(false);
  let errorMsg = $state<string | null>(null);
  let infoMsg = $state<string | null>(null);

  const activeTab = $derived.by(() => {
    if (routePath.startsWith("/settings/security")) return "security";
    if (routePath.startsWith("/settings/members")) return "members";
    return "profile";
  });

  $effect(() => {
    avatarColor = prefs.avatar_color;
    avatarInitials = prefs.avatar_initials;
    defaultHome = prefs.default_home;
    timezone = prefs.timezone;
  });

  function formatErr(err: unknown): string {
    if (err && typeof err === "object" && "message_id" in err) {
      return t((err as ApiError).message_id);
    }
    return t("system.error.internal");
  }

  async function saveProfile(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      const updated = await apiRequest<PrefsShape>("/api/v1/preferences", {
        method: "POST",
        csrf: true,
        body: {
          avatar_color: avatarColor,
          avatar_initials: avatarInitials,
          default_home: defaultHome,
          timezone: timezone.trim() || "UTC",
        },
      });
      onPrefsUpdated(updated);
      infoMsg = t("settings.profile.saved");
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function loadMembers(): Promise<void> {
    if (user.team_role !== "root_admin") return;
    try {
      const res = await apiRequest<{ users: SessionUser[] }>("/api/v1/auth/admin/users");
      members = res.users;
    } catch (e) {
      errorMsg = formatErr(e);
    }
  }

  async function updateMemberRole(
    targetUserUid: string,
    payload: { team_role?: "root_admin" | "member"; can_create_project?: boolean },
  ): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest("/api/v1/admin/members/role", {
        method: "POST",
        csrf: true,
        body: { target_user_uid: targetUserUid, ...payload },
      });
      infoMsg = t("settings.members.updated");
      await loadMembers();
      await onRefreshStatus();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function disableMember(targetUserUid: string): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest("/api/v1/admin/members/disable", {
        method: "POST",
        csrf: true,
        body: { target_user_uid: targetUserUid },
      });
      infoMsg = t("settings.members.updated");
      await loadMembers();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  onMount(() => {
    void loadMembers();
  });
</script>

<section class="nk-card">
  <h1>{t("settings.nav.title")}</h1>
  <nav aria-label={t("settings.nav.title")} class="nk-row" style="margin-bottom: 1rem;">
    <button
      type="button"
      class="nk-button"
      aria-pressed={activeTab === "profile"}
      data-testid="settings-tab-profile"
      onclick={() => onNavigate("/settings/profile")}
    >
      {t("settings.nav.profile")}
    </button>
    <button
      type="button"
      class="nk-button"
      aria-pressed={activeTab === "security"}
      data-testid="settings-tab-security"
      onclick={() => onNavigate("/settings/security")}
    >
      {t("settings.nav.security")}
    </button>
    {#if user.team_role === "root_admin"}
      <button
        type="button"
        class="nk-button"
        aria-pressed={activeTab === "members"}
        data-testid="settings-tab-members"
        onclick={() => {
          onNavigate("/settings/members");
          void loadMembers();
        }}
      >
        {t("settings.nav.members")}
      </button>
    {/if}
  </nav>

  {#if errorMsg}
    <div class="nk-alert-error" role="alert">{errorMsg}</div>
  {/if}
  {#if infoMsg}
    <div class="nk-alert-success" role="status" data-testid="settings-info">{infoMsg}</div>
  {/if}

  {#if activeTab === "profile"}
    <h2>{t("settings.profile.title")}</h2>
    <form onsubmit={(e) => void saveProfile(e)} style="max-width: 28rem;">
      <div class="nk-field">
        <label for="nk-set-color">{t("settings.profile.avatar_color")}</label>
        <input id="nk-set-color" class="nk-input" type="color" bind:value={avatarColor} />
      </div>
      <div class="nk-field">
        <label for="nk-set-initials">{t("settings.profile.avatar_initials")}</label>
        <input
          id="nk-set-initials"
          class="nk-input"
          type="text"
          maxlength="4"
          data-testid="avatar-initials-input"
          bind:value={avatarInitials}
        />
      </div>
      <div class="nk-field">
        <label for="nk-set-home">{t("app.tools.default_home_label")}</label>
        <select id="nk-set-home" class="nk-input" bind:value={defaultHome}>
          <option value="projects">{t("app.tools.default_home_projects")}</option>
          <option value="mine">{t("app.tools.default_home_mine")}</option>
        </select>
      </div>
      <div class="nk-field">
        <label for="nk-set-tz">{t("ui.state.timezone_label")}</label>
        <input id="nk-set-tz" class="nk-input" type="text" bind:value={timezone} />
      </div>
      <div class="nk-field">
        <span>{t("app.locale.label")}</span>
        <div class="nk-row" role="group" aria-label={t("app.locale.label")}>
          {#each SUPPORTED_LOCALES as loc (loc)}
            <button
              type="button"
              class="nk-button"
              aria-pressed={locale === loc}
              onclick={() => void onSelectLocale(loc)}
            >
              {loc === "zh-CN" ? "简体中文" : "English"}
            </button>
          {/each}
        </div>
      </div>
      <button
        type="submit"
        class="nk-button nk-button-primary"
        disabled={busy}
        data-testid="save-profile-btn"
      >
        {t("ui.state.save_pref_btn")}
      </button>
    </form>
  {:else if activeTab === "security"}
    <AccountSecurityPanel {t} {status} {user} {onLogout} {onRefreshStatus} />
  {:else if activeTab === "members"}
    {#if user.team_role !== "root_admin"}
      <ViewStateBanner {t} state="forbidden" />
    {:else}
      <h2>{t("settings.members.title")}</h2>
      <ul class="nk-list" data-testid="settings-members-list">
        {#each members as m (m.user_uid)}
          <li class="nk-list-item" data-testid={`member-row-${m.username_norm}`}>
            <div>
              <strong>{m.username}</strong>
              <span class="nk-muted">
                · {m.team_role === "root_admin"
                  ? t("settings.members.role_admin")
                  : t("settings.members.role_member")}
                · {m.can_create_project
                  ? t("settings.members.can_create_on")
                  : t("settings.members.can_create_off")}
              </span>
            </div>
            <div class="nk-row">
              {#if m.team_role === "member"}
                <button
                  type="button"
                  class="nk-button"
                  disabled={busy}
                  data-testid={`promote-${m.username_norm}`}
                  onclick={() => void updateMemberRole(m.user_uid, { team_role: "root_admin" })}
                >
                  {t("settings.members.promote")}
                </button>
                <button
                  type="button"
                  class="nk-button"
                  disabled={busy}
                  data-testid={`toggle-create-${m.username_norm}`}
                  onclick={() =>
                    void updateMemberRole(m.user_uid, {
                      can_create_project: !m.can_create_project,
                    })}
                >
                  {m.can_create_project
                    ? t("settings.members.revoke_create")
                    : t("settings.members.grant_create")}
                </button>
              {:else}
                <button
                  type="button"
                  class="nk-button"
                  disabled={busy}
                  data-testid={`demote-${m.username_norm}`}
                  onclick={() => void updateMemberRole(m.user_uid, { team_role: "member" })}
                >
                  {t("settings.members.demote")}
                </button>
              {/if}
              {#if m.user_uid !== user.user_uid && m.status === "active"}
                <button
                  type="button"
                  class="nk-button nk-button-danger"
                  disabled={busy}
                  onclick={() => void disableMember(m.user_uid)}
                >
                  {t("settings.members.disable")}
                </button>
              {/if}
            </div>
          </li>
        {/each}
      </ul>
    {/if}
  {/if}
</section>

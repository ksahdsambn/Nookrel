<script lang="ts">
  import { onMount, type Component } from "svelte";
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

  interface OffboardingPreview {
    user_uid: string;
    username: string;
    status: string;
    open_tasks: Array<{ task_uid: string; project_name: string; title: string; status: string }>;
    project_memberships: Array<{ project_uid: string; project_name: string; role: string }>;
    owned_agents: Array<{ agent_uid: string; display_name: string; status: string }>;
    pending_approvals?: Array<{ approval_uid: string; project_uid: string; status: string }>;
    pending_deliveries?: Array<{ delivery_uid: string; task_uid: string; project_uid: string }>;
    owned_automations?: Array<{ rule_uid: string; name: string; project_uid: string; enabled: boolean }>;
  }

  interface WorkspaceBasicSettings {
    workspace_name: string;
    default_locale: string;
    default_timezone: string;
  }

  let avatarColor = $state("#1d4ed8");
  let avatarInitials = $state("");
  let defaultHome = $state<"projects" | "mine">("projects");
  let timezone = $state("UTC");
  let wsName = $state("Nookrel");
  let wsDefaultLocale = $state<"zh-CN" | "en">("zh-CN");
  let wsDefaultTimezone = $state("UTC");
  let members = $state<SessionUser[]>([]);
  let offboardPreview = $state<OffboardingPreview | null>(null);
  let handoverToUid = $state("");
  let busy = $state(false);
  let errorMsg = $state<string | null>(null);
  let infoMsg = $state<string | null>(null);
  let AiModelsComp = $state<Component<any> | null>(null);
  let AgentMgmtComp = $state<Component<any> | null>(null);
  let ApiMgmtComp = $state<Component<any> | null>(null);
  let AutomationsComp = $state<Component<any> | null>(null);
  let MigrationComp = $state<Component<any> | null>(null);
  let BackupMgmtComp = $state<Component<any> | null>(null);
  let RuntimeStatusComp = $state<Component<any> | null>(null);

  const activeTab = $derived.by(() => {
    if (routePath.startsWith("/settings/security")) return "security";
    if (routePath.startsWith("/settings/basic")) return "basic";
    if (routePath.startsWith("/settings/members")) return "members";
    if (routePath.startsWith("/settings/agents")) return "agents";
    if (routePath.startsWith("/settings/api")) return "api";
    if (routePath.startsWith("/settings/automations")) return "automations";
    if (routePath.startsWith("/settings/migration")) return "migration";
    if (routePath.startsWith("/settings/backups")) return "backups";
    if (routePath.startsWith("/settings/status")) return "status";
    if (routePath.startsWith("/settings/models")) return "models";
    return "profile";
  });

  async function ensureAiModelsPanel(): Promise<void> {
    if (!AiModelsComp && user.team_role === "root_admin") {
      try {
        const mod = await import("./AiModelsPanel.svelte");
        AiModelsComp = mod.default;
      } catch {
        // Ignore aborted chunk preloads during navigation.
      }
    }
  }

  async function ensureAgentMgmtPanel(): Promise<void> {
    if (!AgentMgmtComp && user.team_role === "root_admin") {
      try {
        const mod = await import("./AgentManagementPanel.svelte");
        AgentMgmtComp = mod.default;
      } catch {
        // Ignore aborted chunk preloads during navigation.
      }
    }
  }

  async function ensureApiMgmtPanel(): Promise<void> {
    if (!ApiMgmtComp && user.team_role === "root_admin") {
      try {
        const mod = await import("./ApiManagementPanel.svelte");
        ApiMgmtComp = mod.default;
      } catch {
        // Ignore aborted chunk preloads during navigation.
      }
    }
  }

  async function ensureAutomationsPanel(): Promise<void> {
    if (!AutomationsComp && user.team_role === "root_admin") {
      try {
        const mod = await import("./AutomationRulesPanel.svelte");
        AutomationsComp = mod.default;
      } catch {
        // Ignore aborted chunk preloads during navigation.
      }
    }
  }

  async function ensureMigrationPanel(): Promise<void> {
    if (!MigrationComp && user.team_role === "root_admin") {
      try {
        const mod = await import("./MigrationSettingsPanel.svelte");
        MigrationComp = mod.default;
      } catch {
        // Ignore aborted chunk preloads during navigation.
      }
    }
  }

  async function ensureBackupMgmtPanel(): Promise<void> {
    if (!BackupMgmtComp && user.team_role === "root_admin") {
      try {
        const mod = await import("./BackupManagementPanel.svelte");
        BackupMgmtComp = mod.default;
      } catch {
        // Ignore aborted chunk preloads during navigation.
      }
    }
  }

  async function ensureRuntimeStatusPanel(): Promise<void> {
    if (!RuntimeStatusComp && user.team_role === "root_admin") {
      try {
        const mod = await import("./RuntimeStatusPanel.svelte");
        RuntimeStatusComp = mod.default;
      } catch {
        // Ignore aborted chunk preloads during navigation.
      }
    }
  }

  function openModelsTab(): void {
    onNavigate("/settings/models");
    void ensureAiModelsPanel();
  }

  function openAgentsTab(): void {
    onNavigate("/settings/agents");
    void loadMembers();
    void ensureAgentMgmtPanel();
  }

  function openApiTab(): void {
    onNavigate("/settings/api");
    void ensureApiMgmtPanel();
  }

  function openAutomationsTab(): void {
    onNavigate("/settings/automations");
    void ensureAutomationsPanel();
  }

  function openMigrationTab(): void {
    onNavigate("/settings/migration");
    void ensureMigrationPanel();
  }

  function openBackupsTab(): void {
    onNavigate("/settings/backups");
    void ensureBackupMgmtPanel();
  }

  function openStatusTab(): void {
    onNavigate("/settings/status");
    void ensureRuntimeStatusPanel();
  }

  $effect(() => {
    if (user.team_role !== "root_admin") return;
    if (activeTab === "models") {
      void ensureAiModelsPanel();
    } else if (activeTab === "agents") {
      void ensureAgentMgmtPanel();
    } else if (activeTab === "api") {
      void ensureApiMgmtPanel();
    } else if (activeTab === "automations") {
      void ensureAutomationsPanel();
    } else if (activeTab === "migration") {
      void ensureMigrationPanel();
    } else if (activeTab === "backups") {
      void ensureBackupMgmtPanel();
    } else if (activeTab === "status") {
      void ensureRuntimeStatusPanel();
    }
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

  async function openOffboardPreview(targetUid: string): Promise<void> {
    busy = true;
    errorMsg = null;
    try {
      offboardPreview = await apiRequest<OffboardingPreview>(
        `/api/v1/admin/members/${targetUid}/offboarding-preview`,
      );
      const candidate = members.find((m) => m.user_uid !== targetUid && m.status === "active");
      handoverToUid = candidate?.user_uid ?? "";
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function confirmHandover(): Promise<void> {
    if (!offboardPreview || !handoverToUid) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest(`/api/v1/admin/members/${offboardPreview.user_uid}/handover`, {
        method: "POST",
        csrf: true,
        body: { handover_to_user_uid: handoverToUid, disable_member: true },
      });
      offboardPreview = null;
      infoMsg = t("settings.members.updated");
      await loadMembers();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function loadWorkspaceSettings(): Promise<void> {
    if (user.team_role !== "root_admin") return;
    try {
      const ws = await apiRequest<WorkspaceBasicSettings>("/api/v1/admin/workspace-settings");
      wsName = ws.workspace_name || "Nookrel";
      wsDefaultLocale = ws.default_locale === "en" ? "en" : "zh-CN";
      wsDefaultTimezone = ws.default_timezone || "UTC";
    } catch {
      // Ignore if endpoint not initialized
    }
  }

  async function saveWorkspaceSettings(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      const updated = await apiRequest<WorkspaceBasicSettings>("/api/v1/admin/workspace-settings", {
        method: "POST",
        csrf: true,
        body: {
          workspace_name: wsName.trim() || "Nookrel",
          default_locale: wsDefaultLocale,
          default_timezone: wsDefaultTimezone.trim() || "UTC",
        },
      });
      wsName = updated.workspace_name;
      wsDefaultLocale = updated.default_locale === "en" ? "en" : "zh-CN";
      wsDefaultTimezone = updated.default_timezone;
      infoMsg = t("settings.workspace.saved");
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  onMount(() => {
    void loadMembers();
    void loadWorkspaceSettings();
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
      <button
        type="button"
        class="nk-button"
        aria-pressed={activeTab === "agents"}
        data-testid="settings-tab-agents"
        onclick={openAgentsTab}
      >
        {t("settings.nav.agents")}
      </button>
      <button
        type="button"
        class="nk-button"
        aria-pressed={activeTab === "api"}
        data-testid="settings-tab-api"
        onclick={openApiTab}
      >
        {t("settings.nav.api")}
      </button>
      <button
        type="button"
        class="nk-button"
        aria-pressed={activeTab === "automations"}
        data-testid="settings-tab-automations"
        onclick={openAutomationsTab}
      >
        {t("settings.nav.automations")}
      </button>
      <button
        type="button"
        class="nk-button"
        aria-pressed={activeTab === "migration"}
        data-testid="settings-tab-migration"
        onclick={openMigrationTab}
      >
        {t("settings.nav.migration")}
      </button>
      <button
        type="button"
        class="nk-button"
        aria-pressed={activeTab === "backups"}
        data-testid="settings-tab-backups"
        onclick={openBackupsTab}
      >
        {t("settings.nav.backups")}
      </button>
      <button
        type="button"
        class="nk-button"
        aria-pressed={activeTab === "status"}
        data-testid="settings-tab-status"
        onclick={openStatusTab}
      >
        {t("settings.nav.status")}
      </button>
      <button
        type="button"
        class="nk-button"
        aria-pressed={activeTab === "models"}
        data-testid="settings-tab-models"
        onclick={openModelsTab}
      >
        {t("settings.nav.models")}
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

    {#if user.team_role === "root_admin"}
      <hr style="margin: 1.5rem 0; border: none; border-top: 1px solid var(--nk-border);" />
      <h2>{t("settings.workspace.title")}</h2>
      <form
        onsubmit={(e) => void saveWorkspaceSettings(e)}
        style="max-width: 28rem;"
        data-testid="workspace-basic-settings-form"
      >
        <div class="nk-field">
          <label for="nk-ws-name">{t("settings.workspace.name")}</label>
          <input
            id="nk-ws-name"
            class="nk-input"
            type="text"
            required
            data-testid="workspace-name-input"
            bind:value={wsName}
          />
        </div>
        <div class="nk-field">
          <label for="nk-ws-locale">{t("settings.workspace.default_locale")}</label>
          <select
            id="nk-ws-locale"
            class="nk-input"
            data-testid="workspace-locale-select"
            bind:value={wsDefaultLocale}
          >
            <option value="zh-CN">简体中文</option>
            <option value="en">English</option>
          </select>
        </div>
        <div class="nk-field">
          <label for="nk-ws-tz">{t("settings.workspace.default_timezone")}</label>
          <input
            id="nk-ws-tz"
            class="nk-input"
            type="text"
            required
            data-testid="workspace-timezone-input"
            bind:value={wsDefaultTimezone}
          />
        </div>
        <button
          type="submit"
          class="nk-button nk-button-primary"
          disabled={busy}
          data-testid="workspace-settings-save-btn"
        >
          {t("settings.workspace.save_btn")}
        </button>
      </form>
    {/if}
  {:else if activeTab === "basic"}
    {#if user.team_role !== "root_admin"}
      <ViewStateBanner {t} state="forbidden" />
    {:else}
      <h2>{t("settings.workspace.title")}</h2>
      <form
        onsubmit={(e) => void saveWorkspaceSettings(e)}
        style="max-width: 28rem;"
        data-testid="workspace-basic-settings-form"
      >
        <div class="nk-field">
          <label for="nk-ws-basic-name">{t("settings.workspace.name")}</label>
          <input
            id="nk-ws-basic-name"
            class="nk-input"
            type="text"
            required
            data-testid="workspace-name-input"
            bind:value={wsName}
          />
        </div>
        <div class="nk-field">
          <label for="nk-ws-basic-locale">{t("settings.workspace.default_locale")}</label>
          <select
            id="nk-ws-basic-locale"
            class="nk-input"
            data-testid="workspace-locale-select"
            bind:value={wsDefaultLocale}
          >
            <option value="zh-CN">简体中文</option>
            <option value="en">English</option>
          </select>
        </div>
        <div class="nk-field">
          <label for="nk-ws-basic-tz">{t("settings.workspace.default_timezone")}</label>
          <input
            id="nk-ws-basic-tz"
            class="nk-input"
            type="text"
            required
            data-testid="workspace-timezone-input"
            bind:value={wsDefaultTimezone}
          />
        </div>
        <button
          type="submit"
          class="nk-button nk-button-primary"
          disabled={busy}
          data-testid="workspace-settings-save-btn"
        >
          {t("settings.workspace.save_btn")}
        </button>
      </form>
    {/if}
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
                  class="nk-button"
                  disabled={busy}
                  data-testid={`offboard-${m.username_norm}`}
                  onclick={() => void openOffboardPreview(m.user_uid)}
                >
                  {t("settings.offboard.btn")}
                </button>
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
      {#if offboardPreview}
        <div class="nk-card" style="margin-top: 1rem;" data-testid="offboard-preview-panel">
          <h3>{t("settings.offboard.btn")}: {offboardPreview.username}</h3>
          <p class="nk-muted" data-testid="offboard-counts">
            {t("project.tab.tasks")}: {offboardPreview.open_tasks.length} ·
            {t("settings.nav.agents")}: {offboardPreview.owned_agents.length} ·
            {t("settings.offboard.pending_approvals")}: {offboardPreview.pending_approvals?.length ?? 0} ·
            {t("settings.offboard.pending_deliveries")}: {offboardPreview.pending_deliveries?.length ?? 0} ·
            {t("settings.offboard.owned_automations")}: {offboardPreview.owned_automations?.length ?? 0}
          </p>
          <p class="nk-muted" style="font-size: 0.88rem;">
            {t("settings.offboard.reconfirm_notice")}
          </p>
          <div class="nk-field" style="max-width: 20rem;">
            <label for="nk-handover-to">{t("settings.offboard.to")}</label>
            <select
              id="nk-handover-to"
              class="nk-input"
              data-testid="handover-to-select"
              bind:value={handoverToUid}
            >
              {#each members.filter((x) => x.user_uid !== offboardPreview?.user_uid && x.status === "active") as cand (cand.user_uid)}
                <option value={cand.user_uid}>{cand.username}</option>
              {/each}
            </select>
          </div>
          <button
            type="button"
            class="nk-button nk-button-danger"
            disabled={busy || !handoverToUid}
            data-testid="confirm-handover-btn"
            onclick={() => void confirmHandover()}
          >
            {t("settings.offboard.confirm")}
          </button>
        </div>
      {/if}
    {/if}
  {:else if activeTab === "agents"}
    {#if user.team_role !== "root_admin"}
      <ViewStateBanner {t} state="forbidden" />
    {:else if AgentMgmtComp}
      <AgentMgmtComp {t} {locale} {members} />
    {:else}
      <p class="nk-muted">{t("ui.state.loading")}</p>
    {/if}
  {:else if activeTab === "api"}
    {#if user.team_role !== "root_admin"}
      <ViewStateBanner {t} state="forbidden" />
    {:else if ApiMgmtComp}
      <ApiMgmtComp {t} {locale} />
    {:else}
      <p class="nk-muted">{t("ui.state.loading")}</p>
    {/if}
  {:else if activeTab === "automations"}
    {#if user.team_role !== "root_admin"}
      <ViewStateBanner {t} state="forbidden" />
    {:else if AutomationsComp}
      <AutomationsComp {t} {locale} {user} />
    {:else}
      <p class="nk-muted">{t("ui.state.loading")}</p>
    {/if}
  {:else if activeTab === "migration"}
    {#if user.team_role !== "root_admin"}
      <ViewStateBanner {t} state="forbidden" />
    {:else if MigrationComp}
      <MigrationComp {t} {locale} />
    {:else}
      <p class="nk-muted">{t("ui.state.loading")}</p>
    {/if}
  {:else if activeTab === "backups"}
    {#if user.team_role !== "root_admin"}
      <ViewStateBanner {t} state="forbidden" />
    {:else if BackupMgmtComp}
      <BackupMgmtComp {t} {locale} {user} {onRefreshStatus} />
    {:else}
      <p class="nk-muted">{t("ui.state.loading")}</p>
    {/if}
  {:else if activeTab === "status"}
    {#if user.team_role !== "root_admin"}
      <ViewStateBanner {t} state="forbidden" />
    {:else if RuntimeStatusComp}
      <RuntimeStatusComp {t} {locale} />
    {:else}
      <p class="nk-muted">{t("ui.state.loading")}</p>
    {/if}
  {:else if activeTab === "models"}
    {#if user.team_role !== "root_admin"}
      <ViewStateBanner {t} state="forbidden" />
    {:else if AiModelsComp}
      <AiModelsComp {t} />
    {:else}
      <p class="nk-muted">{t("ui.state.loading")}</p>
    {/if}
  {/if}
</section>

<script lang="ts">
  import { onMount } from "svelte";
  import { apiRequest } from "../api/client";
  import type {
    AdminSmtpConfigResponse,
    AdminSmtpTestResponse,
    AdminSmtpTlsMode,
    AdminSmtpUpdateRequest,
    ApiError,
    AuthStatus,
    SessionUser,
    Translator,
    UserPrefs,
    WorkspaceBasicSettings,
  } from "../contracts/types";
  import { SUPPORTED_LOCALES, type Locale } from "../i18n/index";
  import Icon from "../ui/Icon.svelte";
  import { liquidGlass } from "../ui/liquidGlass";
  import ViewStateBanner from "../ui/ViewStateBanner.svelte";

  export type PrefsShape = UserPrefs;

  type AccountSecurityComponent = typeof import("../auth/AccountSecurityPanel.svelte").default;
  type AiModelsComponent = typeof import("./AiModelsPanel.svelte").default;
  type AgentMgmtComponent = typeof import("./AgentManagementPanel.svelte").default;
  type ApiMgmtComponent = typeof import("./ApiManagementPanel.svelte").default;
  type AutomationsComponent = typeof import("./AutomationRulesPanel.svelte").default;
  type MigrationComponent = typeof import("./MigrationSettingsPanel.svelte").default;
  type BackupMgmtComponent = typeof import("./BackupManagementPanel.svelte").default;
  type RuntimeStatusComponent = typeof import("./RuntimeStatusPanel.svelte").default;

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

  let avatarColor = $state("#1d4ed8");
  let avatarInitials = $state("");
  let defaultHome = $state<"projects" | "mine">("projects");
  let timezone = $state("UTC");
  let wsName = $state("Nookrel");
  let wsDefaultLocale = $state<"zh-CN" | "en">("zh-CN");
  let wsDefaultTimezone = $state("UTC");

  // Encrypted SMTP Mail Configuration state (root_admin)
  let smtpEnabled = $state(false);
  let smtpHost = $state("");
  let smtpPort = $state(587);
  let smtpTlsMode = $state<AdminSmtpTlsMode>("starttls");
  let smtpUsername = $state("");
  let smtpPassword = $state("");
  let smtpClearPassword = $state(false);
  let smtpHasPassword = $state(false);
  let smtpPasswordFingerprint = $state<string | null>(null);
  let smtpFromAddr = $state("");
  let smtpSource = $state("none");
  let smtpBusy = $state(false);
  let smtpNeedReauth = $state(false);
  let smtpReauthPassword = $state("");
  let smtpTestToAddr = $state("");
  let smtpTestBusy = $state(false);
  let smtpTestResult = $state<{ ok: boolean; text: string } | null>(null);

  let members = $state<SessionUser[]>([]);
  const humanMembers = $derived(members.filter((m) => m.account_kind !== "agent"));
  let newMemberUsername = $state("");
  let newMemberEmail = $state("");
  let newMemberPassword = $state("");
  let newMemberRole = $state<"member" | "root_admin">("member");
  let newMemberCanCreate = $state(false);
  let showMemberInvitePanel = $state(false);
  let memberInviteUser = $state("");
  let memberInviteEmail = $state("");
  let memberInviteRole = $state<"member" | "root_admin">("member");
  let memberInviteSendMail = $state(false);
  let lastMemberInvitePath = $state<string | null>(null);
  let lastMemberTempPwd = $state<{ username: string; password: string } | null>(null);
  let offboardPreview = $state<OffboardingPreview | null>(null);
  let pendingDeleteMember = $state<SessionUser | null>(null);
  let handoverToUid = $state("");
  let busy = $state(false);
  let errorMsg = $state<string | null>(null);
  let infoMsg = $state<string | null>(null);

  let AccountSecurityComp = $state<AccountSecurityComponent | null>(null);
  let AiModelsComp = $state<AiModelsComponent | null>(null);
  let AgentMgmtComp = $state<AgentMgmtComponent | null>(null);
  let ApiMgmtComp = $state<ApiMgmtComponent | null>(null);
  let AutomationsComp = $state<AutomationsComponent | null>(null);
  let MigrationComp = $state<MigrationComponent | null>(null);
  let BackupMgmtComp = $state<BackupMgmtComponent | null>(null);
  let RuntimeStatusComp = $state<RuntimeStatusComponent | null>(null);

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

  async function ensureAccountSecurityPanel(): Promise<void> {
    if (!AccountSecurityComp) {
      try {
        const mod = await import("../auth/AccountSecurityPanel.svelte");
        AccountSecurityComp = mod.default;
      } catch {
        // Ignore aborted chunk preloads during navigation.
      }
    }
  }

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

  function openBasicTab(): void {
    onNavigate("/settings/basic");
    void loadWorkspaceSettings();
    void loadSmtpSettings();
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
    if (activeTab === "security") {
      void ensureAccountSecurityPanel();
    }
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
      const apiErr = err as ApiError;
      const translated = t(apiErr.message_id);
      const base = translated && translated !== apiErr.message_id ? translated : "";
      const detail = typeof apiErr.message === "string" ? apiErr.message.trim() : "";
      if (base) {
        if (detail && detail !== base && apiErr.code === "INVALID_INPUT") {
          return `${base} (${detail})`;
        }
        return base;
      }
      if (detail) return detail;
    }
    return t("system.error.internal");
  }

  function isReauthRequiredError(err: unknown): boolean {
    if (!err || typeof err !== "object") return false;
    const apiErr = err as Partial<ApiError>;
    const code = String(apiErr.code ?? "").toUpperCase();
    const msgId = String(apiErr.message_id ?? "").toLowerCase();
    return code === "REAUTH_REQUIRED" || code.includes("REAUTH") || msgId.includes("reauth_required");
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

  function requestDeleteMember(member: SessionUser): void {
    errorMsg = null;
    infoMsg = null;
    offboardPreview = null;
    pendingDeleteMember = member;
  }

  async function confirmDeleteMember(): Promise<void> {
    const target = pendingDeleteMember;
    if (!target || busy) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest("/api/v1/admin/members/delete", {
        method: "POST",
        csrf: true,
        body: { target_user_uid: target.user_uid },
      });
      pendingDeleteMember = null;
      if (offboardPreview?.user_uid === target.user_uid) offboardPreview = null;
      infoMsg = t("settings.members.deleted_ok", { username: target.username });
      await loadMembers();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function enableMember(targetUserUid: string): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest("/api/v1/admin/members/enable", {
        method: "POST",
        csrf: true,
        body: { target_user_uid: targetUserUid },
      });
      infoMsg = t("settings.members.enabled_ok");
      await loadMembers();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function createMember(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    busy = true;
    errorMsg = null;
    infoMsg = null;
    const role = newMemberRole;
    try {
      const res = await apiRequest<{ username: string; team_role?: string }>(
        "/api/v1/auth/admin/users",
        {
          method: "POST",
          csrf: true,
          body: {
            username: newMemberUsername.trim(),
            email: newMemberEmail.trim() || null,
            password: newMemberPassword,
            team_role: role,
            can_create_project: role === "root_admin" ? true : newMemberCanCreate,
          },
        },
      );
      infoMsg =
        (res.team_role ?? role) === "root_admin"
          ? t("settings.members.created_admin_ok", { username: res.username })
          : t("settings.members.created_member_ok", { username: res.username });
      newMemberUsername = "";
      newMemberEmail = "";
      newMemberPassword = "";
      newMemberRole = "member";
      newMemberCanCreate = false;
      await loadMembers();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function issueMemberTempPassword(targetUserUid: string, username: string): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    lastMemberTempPwd = null;
    try {
      const res = await apiRequest<{ temp_password_once: string }>(
        "/api/v1/auth/admin/temp-password",
        {
          method: "POST",
          csrf: true,
          body: { target_user_uid: targetUserUid },
        },
      );
      lastMemberTempPwd = { username, password: res.temp_password_once };
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function createMemberInvite(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    busy = true;
    errorMsg = null;
    infoMsg = null;
    lastMemberInvitePath = null;
    try {
      const res = await apiRequest<{ invite_path: string }>("/api/v1/auth/admin/invites", {
        method: "POST",
        csrf: true,
        body: {
          target_username: memberInviteUser.trim() || null,
          target_email: memberInviteEmail.trim() || null,
          team_role: memberInviteRole,
          send_email: memberInviteSendMail,
        },
      });
      lastMemberInvitePath = res.invite_path;
      memberInviteUser = "";
      memberInviteEmail = "";
      memberInviteRole = "member";
      memberInviteSendMail = false;
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function openOffboardPreview(targetUid: string): Promise<void> {
    busy = true;
    errorMsg = null;
    pendingDeleteMember = null;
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

  function applySmtpResponse(cfg: AdminSmtpConfigResponse): void {
    smtpEnabled = Boolean(cfg.enabled);
    smtpHost = cfg.host ?? "";
    smtpPort = Number(cfg.port) > 0 ? Number(cfg.port) : 587;
    smtpTlsMode =
      cfg.tls_mode === "smtps" || cfg.tls_mode === "none" ? cfg.tls_mode : "starttls";
    smtpUsername = cfg.username ?? "";
    smtpHasPassword = Boolean(cfg.has_password);
    smtpPasswordFingerprint = cfg.password_fingerprint ?? null;
    smtpFromAddr = cfg.from_addr ?? "";
    smtpSource = cfg.source || "none";
    if (!smtpTestToAddr && (user.email || cfg.from_addr)) {
      smtpTestToAddr = user.email || cfg.from_addr;
    }
  }

  async function loadSmtpSettings(): Promise<void> {
    if (user.team_role !== "root_admin") return;
    try {
      const cfg = await apiRequest<AdminSmtpConfigResponse>("/api/v1/admin/smtp");
      applySmtpResponse(cfg);
    } catch {
      // Endpoint may return 404/unconfigured in isolated mock scenarios
    }
  }

  function handleSmtpTlsModeChange(nextMode: AdminSmtpTlsMode): void {
    smtpTlsMode = nextMode;
    if (nextMode === "smtps" && (smtpPort === 587 || smtpPort === 25)) {
      smtpPort = 465;
    } else if (nextMode === "starttls" && (smtpPort === 465 || smtpPort === 25)) {
      smtpPort = 587;
    }
  }

  async function performSaveSmtp(): Promise<void> {
    const payload: AdminSmtpUpdateRequest = {
      enabled: smtpEnabled,
      host: smtpHost.trim(),
      port: Math.max(1, Math.min(65535, Number(smtpPort) || 587)),
      tls_mode: smtpTlsMode,
      username: smtpUsername.trim(),
      password: smtpPassword.length > 0 ? smtpPassword : null,
      clear_password: smtpClearPassword && smtpPassword.length === 0,
      from_addr: smtpFromAddr.trim(),
    };
    const updated = await apiRequest<Partial<AdminSmtpConfigResponse>>("/api/v1/admin/smtp", {
      method: "PUT",
      csrf: true,
      body: payload,
    });
    smtpPassword = "";
    smtpClearPassword = false;
    smtpNeedReauth = false;
    smtpReauthPassword = "";
    if (updated && typeof updated.host === "string") {
      applySmtpResponse(updated as AdminSmtpConfigResponse);
    } else {
      await loadSmtpSettings();
    }
    infoMsg = t("settings.smtp.saved");
    void onRefreshStatus();
  }

  async function saveSmtpSettings(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    smtpBusy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await performSaveSmtp();
    } catch (e) {
      if (isReauthRequiredError(e)) {
        smtpNeedReauth = true;
      } else {
        errorMsg = formatErr(e);
      }
    } finally {
      smtpBusy = false;
    }
  }

  async function confirmSmtpReauthAndSave(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    if (!smtpReauthPassword) return;
    smtpBusy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest("/api/v1/auth/reauth", {
        method: "POST",
        csrf: true,
        body: { password: smtpReauthPassword },
      });
      smtpReauthPassword = "";
      await performSaveSmtp();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      smtpBusy = false;
    }
  }

  async function sendSmtpTestMail(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    const toAddr = smtpTestToAddr.trim();
    if (!toAddr) return;
    smtpTestBusy = true;
    smtpTestResult = null;
    errorMsg = null;
    try {
      const res = await apiRequest<AdminSmtpTestResponse>("/api/v1/admin/smtp/test", {
        method: "POST",
        csrf: true,
        body: { to_addr: toAddr },
      });
      const detail = res.message || "OK";
      smtpTestResult = {
        ok: Boolean(res.ok),
        text: res.ok
          ? t("settings.smtp.test_ok", { message: detail })
          : t("settings.smtp.test_fail", { message: detail }),
      };
    } catch (e) {
      smtpTestResult = {
        ok: false,
        text: t("settings.smtp.test_fail", { message: formatErr(e) }),
      };
    } finally {
      smtpTestBusy = false;
    }
  }

  function smtpSourceLabel(src: string): string {
    const s = src.toLowerCase();
    if (s.includes("db") || s.includes("database") || s.includes("sqlite")) {
      return t("settings.smtp.source_db");
    }
    if (s.includes("env")) {
      return t("settings.smtp.source_env");
    }
    return t("settings.smtp.source_none");
  }

  onMount(() => {
    void loadMembers();
    void loadWorkspaceSettings();
    void loadSmtpSettings();
  });
</script>

{#snippet smtpSettingsPanel(idPrefix: string)}
  <div class="nk-smtp-panel" data-testid="smtp-settings-section">
    <div class="nk-smtp-head">
      <div>
        <h2 class="nk-smtp-title">{t("settings.smtp.title")}</h2>
        <p class="nk-muted nk-smtp-subtitle">{t("settings.smtp.subtitle")}</p>
      </div>
      <div class="nk-smtp-badges">
        <span
          class={`nk-badge ${smtpEnabled ? "nk-badge--success" : "nk-badge--muted"}`}
          data-testid="smtp-source-badge"
        >
          {smtpSourceLabel(smtpSource)}
        </span>
        {#if smtpHasPassword}
          <span class="nk-badge nk-badge--accent" data-testid="smtp-secret-badge">
            <Icon name="shield" size={12} />
            <span>
              {smtpPasswordFingerprint
                ? t("settings.smtp.password_stored_badge", {
                    fingerprint: smtpPasswordFingerprint,
                  })
                : t("settings.smtp.password_stored_no_fp")}
            </span>
          </span>
        {/if}
      </div>
    </div>

    <form
      onsubmit={(e) => void saveSmtpSettings(e)}
      class="nk-settings-form nk-smtp-form"
      data-testid="smtp-settings-form"
    >
      <label class="nk-smtp-check" for={`${idPrefix}-smtp-enabled`}>
        <input
          id={`${idPrefix}-smtp-enabled`}
          type="checkbox"
          data-testid="smtp-enabled-checkbox"
          bind:checked={smtpEnabled}
        />
        <span>{t("settings.smtp.enabled")}</span>
      </label>

      <div class="nk-smtp-row-grid">
        <div class="nk-field">
          <label for={`${idPrefix}-smtp-host`}>{t("settings.smtp.host")}</label>
          <input
            id={`${idPrefix}-smtp-host`}
            class="nk-input"
            type="text"
            placeholder={t("settings.smtp.host_placeholder")}
            required={smtpEnabled}
            data-testid="smtp-host-input"
            bind:value={smtpHost}
          />
        </div>

        <div class="nk-field">
          <label for={`${idPrefix}-smtp-port`}>{t("settings.smtp.port")}</label>
          <input
            id={`${idPrefix}-smtp-port`}
            class="nk-input nk-tabular"
            type="number"
            min="1"
            max="65535"
            required={smtpEnabled}
            data-testid="smtp-port-input"
            bind:value={smtpPort}
          />
        </div>
      </div>

      <div class="nk-field">
        <label for={`${idPrefix}-smtp-tls`}>{t("settings.smtp.tls_mode")}</label>
        <select
          id={`${idPrefix}-smtp-tls`}
          class="nk-input"
          data-testid="smtp-tls-select"
          value={smtpTlsMode}
          onchange={(e) =>
            handleSmtpTlsModeChange((e.currentTarget as HTMLSelectElement).value as AdminSmtpTlsMode)}
        >
          <option value="starttls">{t("settings.smtp.tls_starttls")}</option>
          <option value="smtps">{t("settings.smtp.tls_smtps")}</option>
          <option value="none">{t("settings.smtp.tls_none")}</option>
        </select>
      </div>

      <div class="nk-field">
        <label for={`${idPrefix}-smtp-from`}>{t("settings.smtp.from_addr")}</label>
        <input
          id={`${idPrefix}-smtp-from`}
          class="nk-input"
          type="email"
          placeholder={t("settings.smtp.from_placeholder")}
          required={smtpEnabled}
          data-testid="smtp-from-input"
          bind:value={smtpFromAddr}
        />
      </div>

      <div class="nk-field">
        <label for={`${idPrefix}-smtp-user`}>{t("settings.smtp.username")}</label>
        <input
          id={`${idPrefix}-smtp-user`}
          class="nk-input"
          type="text"
          autocomplete="off"
          placeholder={t("settings.smtp.username_placeholder")}
          data-testid="smtp-username-input"
          bind:value={smtpUsername}
        />
      </div>

      <div class="nk-field">
        <label for={`${idPrefix}-smtp-pwd`}>{t("settings.smtp.password")}</label>
        <input
          id={`${idPrefix}-smtp-pwd`}
          class="nk-input"
          type="password"
          autocomplete="new-password"
          placeholder={smtpHasPassword
            ? t("settings.smtp.password_keep_placeholder")
            : t("settings.smtp.password_new_placeholder")}
          data-testid="smtp-password-input"
          bind:value={smtpPassword}
        />
      </div>

      {#if smtpHasPassword}
        <label class="nk-smtp-check nk-smtp-clear-check" for={`${idPrefix}-smtp-clear-pwd`}>
          <input
            id={`${idPrefix}-smtp-clear-pwd`}
            type="checkbox"
            disabled={smtpPassword.length > 0}
            data-testid="smtp-clear-password-checkbox"
            bind:checked={smtpClearPassword}
          />
          <span>{t("settings.smtp.clear_password")}</span>
        </label>
      {/if}

      <div>
        <button
          type="submit"
          class="nk-button liquid-glass-primary"
          disabled={busy || smtpBusy}
          data-testid="smtp-save-btn"
        >
          <Icon name="shield" size={14} />
          <span>{t("settings.smtp.save_btn")}</span>
        </button>
      </div>
    </form>

    {#if smtpNeedReauth}
      <form
        onsubmit={(e) => void confirmSmtpReauthAndSave(e)}
        class="nk-smtp-reauth-box"
        data-testid="smtp-reauth-box"
      >
        <p class="nk-smtp-reauth-text">{t("settings.smtp.reauth_prompt")}</p>
        <div class="nk-field">
          <label for={`${idPrefix}-smtp-reauth-pwd`}>{t("auth.account.current_password")}</label>
          <input
            id={`${idPrefix}-smtp-reauth-pwd`}
            class="nk-input"
            type="password"
            autocomplete="current-password"
            required
            data-testid="smtp-reauth-password-input"
            bind:value={smtpReauthPassword}
          />
        </div>
        <div class="nk-row" style="gap: 0.5rem;">
          <button
            type="submit"
            class="nk-button liquid-glass-primary"
            disabled={smtpBusy || !smtpReauthPassword}
            data-testid="smtp-reauth-submit-btn"
          >
            {t("settings.smtp.reauth_confirm_btn")}
          </button>
          <button
            type="button"
            class="nk-button"
            onclick={() => {
              smtpNeedReauth = false;
              smtpReauthPassword = "";
            }}
          >
            {t("app.tools.close")}
          </button>
        </div>
      </form>
    {/if}

    <form
      onsubmit={(e) => void sendSmtpTestMail(e)}
      class="nk-settings-form nk-smtp-test-form"
      data-testid="smtp-test-form"
    >
      <h3 class="nk-smtp-subhead">{t("settings.smtp.test_title")}</h3>
      <div class="nk-smtp-test-row">
        <div class="nk-field nk-smtp-test-field">
          <label for={`${idPrefix}-smtp-test-to`}>{t("settings.smtp.test_to")}</label>
          <input
            id={`${idPrefix}-smtp-test-to`}
            class="nk-input"
            type="email"
            placeholder={t("settings.smtp.test_to_placeholder")}
            required
            data-testid="smtp-test-to-input"
            bind:value={smtpTestToAddr}
          />
        </div>
        <button
          type="submit"
          class="nk-button"
          disabled={smtpTestBusy || !smtpTestToAddr.trim()}
          data-testid="smtp-test-send-btn"
        >
          <span>{smtpTestBusy ? t("settings.smtp.test_sending") : t("settings.smtp.test_btn")}</span>
        </button>
      </div>
      {#if smtpTestResult}
        <p
          class={smtpTestResult.ok ? "nk-alert-success" : "nk-alert-error"}
          role={smtpTestResult.ok ? "status" : "alert"}
          data-testid="smtp-test-result"
        >
          {smtpTestResult.text}
        </p>
      {/if}
    </form>
  </div>
{/snippet}

<div class="nk-settings-layout">
  <aside class="liquid-glass nk-settings-nav-card nk-materialize" use:liquidGlass>
    <div class="nk-settings-nav-head">
      <Icon name="settings" size={18} />
      <h1>{t("settings.nav.title")}</h1>
    </div>
    <nav aria-label={t("settings.nav.title")} class="nk-settings-nav">
      <button
        type="button"
        class={`nk-settings-nav-btn ${activeTab === "profile" ? "is-active" : ""}`}
        aria-pressed={activeTab === "profile"}
        data-testid="settings-tab-profile"
        onclick={() => onNavigate("/settings/profile")}
      >
        <Icon name="user" size={15} />
        <span>{t("settings.nav.profile")}</span>
      </button>
      <button
        type="button"
        class={`nk-settings-nav-btn ${activeTab === "security" ? "is-active" : ""}`}
        aria-pressed={activeTab === "security"}
        data-testid="settings-tab-security"
        onclick={() => onNavigate("/settings/security")}
      >
        <Icon name="shield" size={15} />
        <span>{t("settings.nav.security")}</span>
      </button>
      {#if user.team_role === "root_admin"}
        <div class="nk-settings-nav-divider" aria-hidden="true"></div>
        <button
          type="button"
          class={`nk-settings-nav-btn ${activeTab === "basic" ? "is-active" : ""}`}
          aria-pressed={activeTab === "basic"}
          data-testid="settings-tab-basic"
          onclick={openBasicTab}
        >
          <Icon name="sliders" size={15} />
          <span>{t("settings.nav.basic")}</span>
        </button>
        <button
          type="button"
          class={`nk-settings-nav-btn ${activeTab === "members" ? "is-active" : ""}`}
          aria-pressed={activeTab === "members"}
          data-testid="settings-tab-members"
          onclick={() => {
            onNavigate("/settings/members");
            void loadMembers();
          }}
        >
          <Icon name="globe" size={15} />
          <span>{t("settings.nav.members")}</span>
        </button>
        <button
          type="button"
          class={`nk-settings-nav-btn ${activeTab === "agents" ? "is-active" : ""}`}
          aria-pressed={activeTab === "agents"}
          data-testid="settings-tab-agents"
          onclick={openAgentsTab}
        >
          <Icon name="sparkles" size={15} />
          <span>{t("settings.nav.agents")}</span>
        </button>
        <button
          type="button"
          class={`nk-settings-nav-btn ${activeTab === "api" ? "is-active" : ""}`}
          aria-pressed={activeTab === "api"}
          data-testid="settings-tab-api"
          onclick={openApiTab}
        >
          <Icon name="code" size={15} />
          <span>{t("settings.nav.api")}</span>
        </button>
        <button
          type="button"
          class={`nk-settings-nav-btn ${activeTab === "automations" ? "is-active" : ""}`}
          aria-pressed={activeTab === "automations"}
          data-testid="settings-tab-automations"
          onclick={openAutomationsTab}
        >
          <Icon name="layers" size={15} />
          <span>{t("settings.nav.automations")}</span>
        </button>
        <button
          type="button"
          class={`nk-settings-nav-btn ${activeTab === "migration" ? "is-active" : ""}`}
          aria-pressed={activeTab === "migration"}
          data-testid="settings-tab-migration"
          onclick={openMigrationTab}
        >
          <Icon name="refresh" size={15} />
          <span>{t("settings.nav.migration")}</span>
        </button>
        <button
          type="button"
          class={`nk-settings-nav-btn ${activeTab === "backups" ? "is-active" : ""}`}
          aria-pressed={activeTab === "backups"}
          data-testid="settings-tab-backups"
          onclick={openBackupsTab}
        >
          <Icon name="archive" size={15} />
          <span>{t("settings.nav.backups")}</span>
        </button>
        <button
          type="button"
          class={`nk-settings-nav-btn ${activeTab === "status" ? "is-active" : ""}`}
          aria-pressed={activeTab === "status"}
          data-testid="settings-tab-status"
          onclick={openStatusTab}
        >
          <Icon name="activity" size={15} />
          <span>{t("settings.nav.status")}</span>
        </button>
        <button
          type="button"
          class={`nk-settings-nav-btn ${activeTab === "models" ? "is-active" : ""}`}
          aria-pressed={activeTab === "models"}
          data-testid="settings-tab-models"
          onclick={openModelsTab}
        >
          <Icon name="cpu" size={15} />
          <span>{t("settings.nav.models")}</span>
        </button>
      {/if}
    </nav>
  </aside>

  <div class="nk-settings-main">
    {#if errorMsg}
      <div class="nk-alert-error" role="alert">{errorMsg}</div>
    {/if}
    {#if infoMsg}
      <div class="nk-alert-success" role="status" data-testid="settings-info">{infoMsg}</div>
    {/if}

    {#if activeTab === "security"}
      {#if AccountSecurityComp}
        <AccountSecurityComp {t} {status} {user} {onLogout} {onRefreshStatus} />
      {:else}
        <section class="liquid-glass nk-settings-card" use:liquidGlass>
          <ViewStateBanner {t} state="loading" />
        </section>
      {/if}
    {:else}
      <section class="liquid-glass nk-settings-card nk-materialize" use:liquidGlass>
        {#if activeTab === "profile"}
          <h2>{t("settings.profile.title")}</h2>
          <form onsubmit={(e) => void saveProfile(e)} class="nk-settings-form">
            <div class="nk-field">
              <label for="nk-set-color">{t("settings.profile.avatar_color")}</label>
              <input id="nk-set-color" class="nk-input nk-color-input" type="color" bind:value={avatarColor} />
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
              <span class="nk-field-label">{t("app.locale.label")}</span>
              <div class="nk-row" role="group" aria-label={t("app.locale.label")}>
                {#each SUPPORTED_LOCALES as loc (loc)}
                  <button
                    type="button"
                    class={`nk-button nk-locale-pill ${locale === loc ? "liquid-glass-primary" : ""}`}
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
              class="nk-button liquid-glass-primary"
              disabled={busy}
              data-testid="save-profile-btn"
            >
              {t("ui.state.save_pref_btn")}
            </button>
          </form>

          {#if user.team_role === "root_admin"}
            <div class="nk-settings-divider"></div>
            <h2>{t("settings.workspace.title")}</h2>
            <form
              onsubmit={(e) => void saveWorkspaceSettings(e)}
              class="nk-settings-form"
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
                class="nk-button liquid-glass-primary"
                disabled={busy}
                data-testid="workspace-settings-save-btn"
              >
                {t("settings.workspace.save_btn")}
              </button>
            </form>

            <div class="nk-settings-divider"></div>
            {@render smtpSettingsPanel("nk-prof")}
          {/if}
        {:else if activeTab === "basic"}
          {#if user.team_role !== "root_admin"}
            <ViewStateBanner {t} state="forbidden" />
          {:else}
            <h2>{t("settings.workspace.title")}</h2>
            <form
              onsubmit={(e) => void saveWorkspaceSettings(e)}
              class="nk-settings-form"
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
                class="nk-button liquid-glass-primary"
                disabled={busy}
                data-testid="workspace-settings-save-btn"
              >
                {t("settings.workspace.save_btn")}
              </button>
            </form>

            <div class="nk-settings-divider"></div>
            {@render smtpSettingsPanel("nk-basic")}
          {/if}
        {:else if activeTab === "members"}
          {#if user.team_role !== "root_admin"}
            <ViewStateBanner {t} state="forbidden" />
          {:else}
            <h2>{t("settings.members.title")}</h2>
            <p class="nk-muted nk-set-section-desc">{t("settings.members.subtitle")}</p>

            <div class="nk-set-subpanel" data-testid="members-create-section">
              <h3>{t("settings.members.create_title")}</h3>
              <p class="nk-muted nk-set-subdesc">{t("settings.members.create_desc")}</p>
              <form
                onsubmit={(e) => void createMember(e)}
                class="nk-set-create-form"
                data-testid="members-create-form"
              >
                <div class="nk-set-form-grid">
                  <div class="nk-field">
                    <label for="nk-members-create-user">{t("auth.invite.username")}</label>
                    <input
                      id="nk-members-create-user"
                      class="nk-input"
                      type="text"
                      autocomplete="off"
                      required
                      placeholder={t("settings.members.create_username_placeholder")}
                      data-testid="members-create-username"
                      bind:value={newMemberUsername}
                    />
                  </div>
                  <div class="nk-field">
                    <label for="nk-members-create-pwd">{t("auth.invite.password")}</label>
                    <input
                      id="nk-members-create-pwd"
                      class="nk-input"
                      type="password"
                      autocomplete="new-password"
                      required
                      minlength="8"
                      placeholder={t("settings.members.create_password_placeholder")}
                      data-testid="members-create-password"
                      bind:value={newMemberPassword}
                    />
                  </div>
                  <div class="nk-field">
                    <label for="nk-members-create-role">{t("settings.members.create_role")}</label>
                    <select
                      id="nk-members-create-role"
                      class="nk-input"
                      data-testid="members-create-role"
                      bind:value={newMemberRole}
                    >
                      <option value="member">{t("settings.members.role_member_option")}</option>
                      <option value="root_admin">{t("settings.members.role_admin_option")}</option>
                    </select>
                  </div>
                  <div class="nk-field">
                    <label for="nk-members-create-email">{t("auth.invite.email")}</label>
                    <input
                      id="nk-members-create-email"
                      class="nk-input"
                      type="email"
                      autocomplete="off"
                      placeholder={t("settings.members.create_email_placeholder")}
                      data-testid="members-create-email"
                      bind:value={newMemberEmail}
                    />
                  </div>
                </div>

                {#if newMemberRole === "member"}
                  <label class="nk-smtp-check nk-set-create-check" for="nk-members-create-can-project">
                    <input
                      id="nk-members-create-can-project"
                      type="checkbox"
                      data-testid="members-create-can-project"
                      bind:checked={newMemberCanCreate}
                    />
                    <span>{t("settings.members.create_can_project")}</span>
                  </label>
                {:else}
                  <p class="nk-muted nk-set-admin-hint" data-testid="members-create-admin-hint">
                    {t("settings.members.create_admin_hint")}
                  </p>
                {/if}

                <div class="nk-row" style="margin-top: 0.35rem;">
                  <button
                    type="submit"
                    class="nk-button liquid-glass-primary"
                    disabled={busy}
                    data-testid="members-create-submit"
                  >
                    <Icon name="user" size={14} />
                    <span>
                      {newMemberRole === "root_admin"
                        ? t("settings.members.create_submit_admin")
                        : t("settings.members.create_submit_member")}
                    </span>
                  </button>
                </div>
              </form>
            </div>

            <div class="nk-settings-divider"></div>

            <h3>{t("settings.members.list_title")}</h3>
            {#if lastMemberTempPwd}
              <div class="nk-set-callout" role="status" data-testid="members-issued-temp-pwd">
                <span class="nk-mono">
                  {t("settings.members.temp_pwd_for", {
                    username: lastMemberTempPwd.username,
                    password: lastMemberTempPwd.password,
                  })}
                </span>
                <button
                  type="button"
                  class="nk-button nk-set-mini-btn"
                  onclick={() => {
                    lastMemberTempPwd = null;
                  }}
                >
                  {t("app.tools.close")}
                </button>
              </div>
            {/if}
            <ul class="nk-settings-list" data-testid="settings-members-list">
              {#each humanMembers as m (m.user_uid)}
                <li class="nk-settings-member-row" data-testid={`member-row-${m.username_norm}`}>
                  <div class="nk-settings-member-info">
                    <div class="nk-set-member-heading">
                      <strong>{m.username}</strong>
                      {#if m.email}
                        <span class="nk-muted nk-set-member-email">{m.email}</span>
                      {/if}
                    </div>
                    <div class="nk-settings-member-chips">
                      <span class={`liquid-glass-chip nk-set-chip ${m.team_role === "root_admin" ? "is-admin" : ""}`}>
                        {m.team_role === "root_admin"
                          ? t("settings.members.role_admin")
                          : t("settings.members.role_member")}
                      </span>
                      <span class={`liquid-glass-chip nk-set-chip ${m.can_create_project ? "is-ok" : ""}`}>
                        {m.can_create_project
                          ? t("settings.members.can_create_on")
                          : t("settings.members.can_create_off")}
                      </span>
                      {#if m.user_uid === user.user_uid}
                        <span class="liquid-glass-chip nk-set-chip is-self">
                          {t("settings.members.current_account")}
                        </span>
                      {/if}
                      {#if m.status !== "active"}
                        <span class="liquid-glass-chip nk-set-chip is-disabled">
                          {t("settings.members.status_disabled")}
                        </span>
                      {/if}
                    </div>
                  </div>
                  <div class="nk-row" style="gap: 0.4rem; flex-wrap: wrap;">
                    {#if m.status === "active"}
                      {#if m.team_role === "member"}
                        <button
                          type="button"
                          class="nk-button nk-set-mini-btn"
                          disabled={busy}
                          data-testid={`promote-${m.username_norm}`}
                          onclick={() => void updateMemberRole(m.user_uid, { team_role: "root_admin" })}
                        >
                          {t("settings.members.promote")}
                        </button>
                        <button
                          type="button"
                          class="nk-button nk-set-mini-btn"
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
                          class="nk-button nk-set-mini-btn"
                          disabled={busy}
                          data-testid={`demote-${m.username_norm}`}
                          onclick={() => void updateMemberRole(m.user_uid, { team_role: "member" })}
                        >
                          {t("settings.members.demote")}
                        </button>
                      {/if}
                      {#if m.user_uid !== user.user_uid}
                        <button
                          type="button"
                          class="nk-button nk-set-mini-btn"
                          disabled={busy}
                          data-testid={`temp-pwd-${m.username_norm}`}
                          onclick={() => void issueMemberTempPassword(m.user_uid, m.username)}
                        >
                          {t("auth.admin.issue_temp_pwd")}
                        </button>
                        <button
                          type="button"
                          class="nk-button nk-set-mini-btn"
                          disabled={busy}
                          data-testid={`offboard-${m.username_norm}`}
                          onclick={() => void openOffboardPreview(m.user_uid)}
                        >
                          {t("settings.offboard.btn")}
                        </button>
                        {#if m.account_kind === "human"}
                          <button
                            type="button"
                            class="nk-button nk-button-danger nk-set-mini-btn"
                            disabled={busy}
                            data-testid={`delete-${m.username_norm}`}
                            onclick={() => requestDeleteMember(m)}
                          >
                            {t("settings.members.delete")}
                          </button>
                        {/if}
                      {/if}
                    {:else}
                      <button
                        type="button"
                        class="nk-button nk-set-mini-btn"
                        disabled={busy}
                        data-testid={`enable-${m.username_norm}`}
                        onclick={() => void enableMember(m.user_uid)}
                      >
                        {t("settings.members.enable")}
                      </button>
                      {#if m.user_uid !== user.user_uid && m.account_kind === "human"}
                        <button
                          type="button"
                          class="nk-button nk-button-danger nk-set-mini-btn"
                          disabled={busy}
                          data-testid={`delete-${m.username_norm}`}
                          onclick={() => requestDeleteMember(m)}
                        >
                          {t("settings.members.delete")}
                        </button>
                      {/if}
                    {/if}
                  </div>
                </li>
              {/each}
            </ul>
            {#if pendingDeleteMember}
              <div
                class="nk-settings-danger-zone"
                role="alertdialog"
                aria-labelledby="nk-delete-member-title"
                aria-describedby="nk-delete-member-desc"
                data-testid="delete-member-panel"
              >
                <h3 id="nk-delete-member-title">
                  {t("settings.members.delete_confirm_title", { username: pendingDeleteMember.username })}
                </h3>
                <p id="nk-delete-member-desc" class="nk-muted" style="font-size: 0.88rem;">
                  {t("settings.members.delete_confirm_desc")}
                </p>
                <div class="nk-row" style="gap: 0.5rem; flex-wrap: wrap;">
                  <button
                    type="button"
                    class="nk-button nk-button-danger"
                    disabled={busy}
                    data-testid="confirm-delete-member-btn"
                    onclick={() => void confirmDeleteMember()}
                  >
                    {t("settings.members.delete_confirm_btn")}
                  </button>
                  <button
                    type="button"
                    class="nk-button"
                    disabled={busy}
                    data-testid="cancel-delete-member-btn"
                    onclick={() => {
                      pendingDeleteMember = null;
                    }}
                  >
                    {t("settings.members.delete_cancel")}
                  </button>
                </div>
              </div>
            {/if}
            {#if offboardPreview}
              <div class="nk-settings-danger-zone" data-testid="offboard-preview-panel">
                <h3>{t("settings.offboard.btn")}: {offboardPreview.username}</h3>
                <p class="nk-muted nk-tabular" data-testid="offboard-counts">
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

            <div class="nk-settings-divider"></div>

            <div class="nk-set-invite-section" data-testid="members-invite-section">
              <div class="nk-set-invite-head">
                <div>
                  <h3>{t("settings.members.invite_section_title")}</h3>
                  <p class="nk-muted nk-set-subdesc">{t("settings.members.invite_desc")}</p>
                </div>
                <button
                  type="button"
                  class="nk-button nk-set-mini-btn"
                  aria-expanded={showMemberInvitePanel}
                  data-testid="members-invite-toggle"
                  onclick={() => {
                    showMemberInvitePanel = !showMemberInvitePanel;
                  }}
                >
                  {showMemberInvitePanel
                    ? t("settings.members.invite_section_collapse")
                    : t("settings.members.invite_section_toggle")}
                </button>
              </div>
              {#if showMemberInvitePanel}
                <form
                  onsubmit={(e) => void createMemberInvite(e)}
                  class="nk-set-create-form"
                  data-testid="members-invite-form"
                >
                  <div class="nk-set-form-grid">
                    <div class="nk-field">
                      <label for="nk-members-inv-user">{t("auth.admin.invite_target_user")}</label>
                      <input
                        id="nk-members-inv-user"
                        class="nk-input"
                        type="text"
                        bind:value={memberInviteUser}
                      />
                    </div>
                    <div class="nk-field">
                      <label for="nk-members-inv-email">{t("auth.admin.invite_target_email")}</label>
                      <input
                        id="nk-members-inv-email"
                        class="nk-input"
                        type="email"
                        bind:value={memberInviteEmail}
                      />
                    </div>
                    <div class="nk-field">
                      <label for="nk-members-inv-role">{t("settings.members.invite_role")}</label>
                      <select
                        id="nk-members-inv-role"
                        class="nk-input"
                        data-testid="members-invite-role"
                        bind:value={memberInviteRole}
                      >
                        <option value="member">{t("settings.members.role_member_option")}</option>
                        <option value="root_admin">{t("settings.members.role_admin_option")}</option>
                      </select>
                    </div>
                  </div>
                  {#if status.mail_enabled}
                    <label class="nk-smtp-check nk-set-create-check" for="nk-members-inv-mail">
                      <input
                        id="nk-members-inv-mail"
                        type="checkbox"
                        bind:checked={memberInviteSendMail}
                      />
                      <span>{t("auth.admin.invite_send_mail")}</span>
                    </label>
                  {/if}
                  <button
                    type="submit"
                    class="nk-button liquid-glass-primary"
                    disabled={busy}
                    data-testid="members-invite-submit"
                  >
                    {t("auth.admin.invite_submit")}
                  </button>
                </form>
                {#if lastMemberInvitePath}
                  <p class="nk-mono nk-set-callout" data-testid="members-issued-invite-path">
                    {t("auth.admin.invite_created", { path: lastMemberInvitePath })}
                  </p>
                {/if}
              {/if}
            </div>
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
    {/if}
  </div>
</div>

<style>
  .nk-settings-layout {
    display: grid;
    grid-template-columns: 15.5rem minmax(0, 1fr);
    gap: 1.15rem;
    align-items: start;
    min-width: 0;
  }

  .nk-settings-nav-card {
    position: sticky;
    top: 5.25rem;
    border-radius: 1.25rem;
    padding: 1rem 0.75rem;
    display: flex;
    flex-direction: column;
    gap: 0.75rem;
    min-width: 0;
  }

  .nk-settings-nav-head {
    display: flex;
    align-items: center;
    gap: 0.5rem;
    padding: 0 0.5rem;
    color: var(--nk-text);
  }

  .nk-settings-nav-head h1 {
    margin: 0;
    font-size: 1.05rem;
    font-weight: 700;
    letter-spacing: -0.01em;
  }

  .nk-settings-nav {
    display: flex;
    flex-direction: column;
    gap: 0.2rem;
  }

  .nk-settings-nav-divider {
    height: 1px;
    background: rgba(148, 163, 184, 0.16);
    margin: 0.35rem 0.5rem;
  }

  .nk-settings-nav-btn {
    display: flex;
    align-items: center;
    gap: 0.55rem;
    width: 100%;
    padding: 0.5rem 0.72rem;
    border: none;
    border-radius: 0.75rem;
    background: transparent;
    color: var(--nk-text-muted);
    font: inherit;
    font-size: 0.89rem;
    font-weight: 500;
    text-align: left;
    cursor: pointer;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    transition:
      background-color 150ms ease,
      color 150ms ease,
      box-shadow 180ms ease;
  }

  .nk-settings-nav-btn span {
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .nk-settings-nav-btn:hover {
    background: rgba(148, 163, 184, 0.1);
    color: var(--nk-text);
  }

  .nk-settings-nav-btn.is-active {
    color: var(--nk-text);
    font-weight: 650;
    background: linear-gradient(135deg, rgba(56, 189, 248, 0.2), rgba(45, 212, 191, 0.12));
    box-shadow: inset 0 0 0 1px rgba(56, 189, 248, 0.45);
  }

  .nk-settings-main {
    display: flex;
    flex-direction: column;
    gap: 1rem;
    min-width: 0;
  }

  .nk-settings-card {
    border-radius: 1.25rem;
    padding: 1.35rem 1.4rem;
    min-width: 0;
  }

  .nk-settings-card h2 {
    margin: 0 0 1rem 0;
    font-size: 1.15rem;
    font-weight: 650;
    letter-spacing: -0.015em;
  }

  .nk-settings-form {
    max-width: 32rem;
  }

  .nk-color-input {
    width: 2.5rem;
    height: 2.5rem;
    padding: 0;
    border-radius: 999px;
    border: 1px solid var(--glass-border, rgba(255, 255, 255, 0.25));
    background: transparent;
    overflow: hidden;
    cursor: pointer;
    box-shadow:
      inset 0 1px 0 rgba(255, 255, 255, 0.3),
      0 2px 8px rgba(0, 0, 0, 0.18);
  }

  .nk-color-input::-webkit-color-swatch-wrapper {
    padding: 0;
  }

  .nk-color-input::-webkit-color-swatch {
    border: none;
    border-radius: 999px;
  }

  .nk-color-input::-moz-color-swatch {
    border: none;
    border-radius: 999px;
  }

  .nk-field-label {
    font-weight: 600;
    font-size: 0.92rem;
  }

  .nk-locale-pill {
    border-radius: 999px;
    padding: 0.38rem 0.95rem;
    font-size: 0.86rem;
  }

  .nk-settings-divider {
    height: 1px;
    background: rgba(148, 163, 184, 0.18);
    margin: 1.65rem 0;
  }

  /* SMTP panel */
  .nk-smtp-panel {
    display: flex;
    flex-direction: column;
    gap: 1rem;
  }

  .nk-smtp-head {
    display: flex;
    flex-wrap: wrap;
    align-items: flex-start;
    justify-content: space-between;
    gap: 0.75rem;
  }

  .nk-smtp-title {
    margin: 0 0 0.3rem 0 !important;
  }

  .nk-smtp-subtitle {
    margin: 0;
    font-size: 0.85rem;
    max-width: 38rem;
  }

  .nk-smtp-badges {
    display: flex;
    flex-wrap: wrap;
    gap: 0.4rem;
    align-items: center;
  }

  .nk-smtp-check {
    display: inline-flex;
    align-items: center;
    gap: 0.5rem;
    font-weight: 600;
    font-size: 0.88rem;
    cursor: pointer;
    margin-bottom: 0.85rem;
  }

  .nk-smtp-clear-check {
    font-weight: 500;
    color: var(--nk-text-muted);
  }

  .nk-smtp-row-grid {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 8.5rem;
    gap: 0.75rem;
  }

  .nk-smtp-reauth-box {
    max-width: 32rem;
    padding: 0.95rem 1.05rem;
    border-radius: var(--nk-radius);
    background: var(--nk-surface-subtle);
    border: 1px solid var(--nk-warning-border);
  }

  .nk-smtp-reauth-text {
    margin: 0 0 0.65rem 0;
    font-size: 0.86rem;
    font-weight: 550;
  }

  .nk-smtp-test-form {
    padding-top: 0.85rem;
    border-top: 1px solid var(--nk-hairline);
  }

  .nk-smtp-subhead {
    margin: 0 0 0.6rem 0;
    font-size: 0.96rem;
    font-weight: 650;
  }

  .nk-smtp-test-row {
    display: flex;
    flex-wrap: wrap;
    align-items: flex-end;
    gap: 0.65rem;
  }

  .nk-smtp-test-field {
    flex: 1 1 16rem;
    margin-bottom: 0;
  }

  .nk-settings-list {
    list-style: none;
    padding: 0;
    margin: 0;
    display: flex;
    flex-direction: column;
  }

  .nk-set-section-desc {
    margin: -0.55rem 0 1rem 0;
    font-size: 0.9rem;
  }

  .nk-set-subpanel {
    padding: 1rem 1.1rem;
    border-radius: 0.95rem;
    border: 1px solid rgba(148, 163, 184, 0.22);
    background: rgba(148, 163, 184, 0.05);
  }

  .nk-set-subpanel h3,
  .nk-set-invite-section h3,
  .nk-settings-card h3 {
    margin: 0 0 0.45rem 0;
    font-size: 0.98rem;
    font-weight: 650;
  }

  .nk-set-subdesc {
    margin: 0 0 0.85rem 0;
    font-size: 0.86rem;
  }

  .nk-set-create-form {
    display: flex;
    flex-direction: column;
    gap: 0.25rem;
  }

  .nk-set-form-grid {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 0.1rem 0.85rem;
  }

  .nk-set-create-check {
    margin-bottom: 0.45rem;
  }

  .nk-set-admin-hint {
    margin: 0 0 0.45rem 0;
    font-size: 0.85rem;
  }

  .nk-set-member-heading {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 0.45rem;
  }

  .nk-set-member-email {
    font-size: 0.83rem;
  }

  .nk-set-callout {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 0.5rem 0.75rem;
    margin: 0.55rem 0 0.75rem 0;
    padding: 0.65rem 0.8rem;
    border-radius: 0.75rem;
    background: rgba(56, 189, 248, 0.12);
    border: 1px solid rgba(56, 189, 248, 0.28);
    overflow-wrap: anywhere;
  }

  .nk-set-invite-head {
    display: flex;
    flex-wrap: wrap;
    align-items: flex-start;
    justify-content: space-between;
    gap: 0.5rem 1rem;
  }

  .nk-set-invite-head .nk-set-subdesc {
    margin-bottom: 0.6rem;
  }

  .nk-settings-member-row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 0.65rem 1rem;
    padding: 0.78rem 0.45rem;
    border-radius: 0.7rem;
    transition: background-color 140ms ease;
  }

  .nk-settings-member-row + .nk-settings-member-row {
    border-top: 1px solid rgba(148, 163, 184, 0.14);
    border-top-left-radius: 0;
    border-top-right-radius: 0;
  }

  .nk-settings-member-row:hover {
    background: rgba(148, 163, 184, 0.07);
  }

  .nk-settings-member-info {
    display: flex;
    flex-direction: column;
    gap: 0.3rem;
    min-width: 0;
  }

  .nk-settings-member-chips {
    display: flex;
    flex-wrap: wrap;
    gap: 0.35rem;
  }

  .nk-set-chip {
    font-size: 0.74rem;
    font-weight: 600;
    padding: 0.12rem 0.5rem;
    border-radius: 999px;
    color: var(--nk-text-muted);
    background: rgba(148, 163, 184, 0.14);
  }

  .nk-set-chip.is-admin {
    color: #4f46e5;
    background: rgba(129, 140, 248, 0.16);
  }

  .nk-set-chip.is-ok {
    color: #0f766e;
    background: rgba(45, 212, 191, 0.16);
  }

  .nk-set-chip.is-self {
    color: #0369a1;
    background: rgba(56, 189, 248, 0.16);
  }

  .nk-set-chip.is-disabled {
    color: #b91c1c;
    background: rgba(248, 113, 113, 0.18);
  }

  :global(html[data-theme="dark"]) .nk-set-chip.is-admin {
    color: #c4b5fd;
  }

  :global(html[data-theme="dark"]) .nk-set-chip.is-ok {
    color: #5eead4;
  }

  :global(html[data-theme="dark"]) .nk-set-chip.is-self {
    color: #7dd3fc;
  }

  :global(html[data-theme="dark"]) .nk-set-chip.is-disabled {
    color: #fca5a5;
  }

  .nk-set-mini-btn {
    padding: 0.32rem 0.7rem;
    font-size: 0.82rem;
    border-radius: 0.65rem;
  }

  .nk-settings-danger-zone {
    margin-top: 1.35rem;
    padding: 1.05rem 1.15rem 0.25rem;
    border-top: 2px solid rgba(248, 113, 113, 0.45);
  }

  .nk-settings-danger-zone h3 {
    margin: 0 0 0.4rem 0;
    font-size: 1rem;
    color: #b91c1c;
  }

  :global(html[data-theme="dark"]) .nk-settings-danger-zone h3 {
    color: #fca5a5;
  }

  .nk-tabular {
    font-variant-numeric: tabular-nums;
  }

  @media (max-width: 820px) {
    .nk-settings-layout {
      grid-template-columns: minmax(0, 1fr);
    }

    .nk-settings-nav-card {
      position: static;
      padding: 0.75rem;
      border-radius: 1.05rem;
    }

    .nk-settings-nav {
      flex-direction: row;
      overflow-x: auto;
      -webkit-overflow-scrolling: touch;
      scrollbar-width: none;
      gap: 0.35rem;
      padding-bottom: 0.1rem;
    }

    .nk-settings-nav::-webkit-scrollbar {
      display: none;
    }

    .nk-settings-nav-divider {
      width: 1px;
      height: 1.5rem;
      margin: auto 0.15rem;
      flex-shrink: 0;
    }

    .nk-settings-nav-btn {
      width: auto;
      border-radius: 999px;
      padding: 0.4rem 0.8rem;
      flex-shrink: 0;
    }

    .nk-settings-card {
      padding: 1.05rem 1rem;
      border-radius: 1.05rem;
    }

    .nk-smtp-row-grid {
      grid-template-columns: minmax(0, 1fr);
    }

    .nk-set-form-grid {
      grid-template-columns: minmax(0, 1fr);
    }
  }
</style>

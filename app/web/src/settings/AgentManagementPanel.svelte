<script lang="ts">
  import { onMount } from "svelte";
  import { apiRequest, type ApiError, type SessionUser } from "../api/client";
  import type { Locale } from "../i18n/index";

  type Translator = (id: string, params?: Record<string, string | number | Date>) => string;

  interface ProjectBrief {
    project_uid: string;
    name: string;
    status?: string;
  }

  interface AgentProjectGrantSummary {
    project_uid: string;
    project_name: string;
    role: string;
    granted_actions: string[];
    allow_export: boolean;
    allow_delete_own: boolean;
  }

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

  interface AgentConnectionGuide {
    rest_base_url: string;
    openapi_url: string;
    mcp_url: string;
    oauth_protected_resource_url: string;
    oauth_auth_server_url: string;
    auth_summary: string;
    rest_curl_template: string;
    mcp_config_template: string;
    auth_guide_zh: string;
    auth_guide_en: string;
    revocation_guide_zh: string;
    revocation_guide_en: string;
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

  interface AgentDetail {
    agent_uid: string;
    display_name: string;
    avatar_color: string;
    avatar_initials: string;
    responsibility: string;
    owner_user_uid: string;
    owner_username: string;
    status: string;
    locale: string;
    web_login_enabled: boolean;
    web_username: string | null;
    rest_enabled: boolean;
    mcp_enabled: boolean;
    can_create_project: boolean;
    default_ttl_days: number;
    approval_policy: string;
    quota_rpm: number;
    quota_daily_calls: number;
    needs_owner_reconfirmation?: boolean;
    reconfirmed_by_uid?: string | null;
    reconfirmed_at_ms?: number | null;
    last_used_at_ms: number | null;
    created_at_ms: number;
    updated_at_ms: number;
    project_grants: AgentProjectGrantSummary[];
    tokens: AgentTokenMeta[];
    recent_calls: AgentCallLogEntry[];
    connection_guide: AgentConnectionGuide;
  }

  interface AgentWizardResult {
    agent: AgentDetail;
    issued_tokens_once: OneTimeIssuedToken[];
    connection_guide: AgentConnectionGuide;
  }

  interface AgentConnectionCheckItem {
    check: string;
    ok: boolean;
    detail: string;
  }

  interface AgentConnectionTestResult {
    agent_uid: string;
    overall_ok: boolean;
    checked_at_ms: number;
    checks: AgentConnectionCheckItem[];
  }

  interface AgentMemberPolicyRecord {
    policy_uid: string;
    project_uid: string;
    agent_uid: string;
    enabled: boolean;
    allowed_user_uids: string[];
    allowed_roles: string[];
    max_members_per_run: number;
    max_total_managed: number;
    created_by_uid: string;
    created_at_ms: number;
    updated_at_ms: number;
  }

  interface AgentMemberChangeRequestRecord {
    request_uid: string;
    project_uid: string;
    agent_uid: string;
    channel: string;
    action: string;
    target_user_uid: string;
    target_username: string;
    target_role: string;
    reason: string;
    status: string;
    decided_by_uid: string | null;
    decided_note: string;
    decided_at_ms: number | null;
    created_at_ms: number;
  }

  interface WizardProjectDraft {
    selected: boolean;
    role: "viewer" | "editor";
    granted_actions: string[];
    allow_export: boolean;
    allow_delete_own: boolean;
  }

  interface OneTimeRevealState {
    tokens: OneTimeIssuedToken[];
    guide: AgentConnectionGuide | null;
  }

  const GRANULAR_CATEGORIES = [
    "tasks",
    "docs",
    "table_schema",
    "table_records",
    "tables",
    "workbooks",
    "file_upload",
    "file_download",
    "files",
    "delete",
    "member_manage",
  ] as const;

  let {
    t,
    locale,
    members = [],
  }: {
    t: Translator;
    locale: Locale;
    members?: SessionUser[];
  } = $props();

  let loadedMembers = $state<SessionUser[]>([]);
  let projects = $state<ProjectBrief[]>([]);
  let agents = $state<AgentDetail[]>([]);
  let agentOwnerDrafts = $state<Record<string, string>>({});
  let selectedAgentUid = $state<string | null>(null);
  let selectedAgent = $state<AgentDetail | null>(null);
  let connectionTest = $state<AgentConnectionTestResult | null>(null);

  // Ephemeral in-memory one-time secret reveal — NEVER persisted across reload
  let oneTimeReveal = $state<OneTimeRevealState | null>(null);
  let copiedNotice = $state(false);

  // Multi-step Creation Wizard state
  let wizardOpen = $state(false);
  let wizardStep = $state<1 | 2 | 3 | 4>(1);
  let wizDisplayName = $state("");
  let wizAvatarColor = $state("#1d4ed8");
  let wizAvatarInitials = $state("");
  let wizResponsibility = $state("");
  let wizOwnerUid = $state("");
  let wizLocale = $state<"zh-CN" | "en">("zh-CN");
  let wizProjectDrafts = $state<Record<string, WizardProjectDraft>>({});
  let wizWebEnabled = $state(false);
  let wizWebUsername = $state("");
  let wizWebPassword = $state("");
  let wizRestEnabled = $state(true);
  let wizMcpEnabled = $state(true);
  let wizTtlDays = $state(90);
  let wizQuotaRpm = $state(60);
  let wizQuotaDaily = $state(10000);
  let wizApprovalPolicy = $state<"preview" | "preauth_low_risk" | "manual_all">("preview");
  let wizCanCreateProject = $state(false);

  // Detail config edit form
  let cfgTtlDays = $state(90);
  let cfgQuotaRpm = $state(60);
  let cfgQuotaDaily = $state(10000);
  let cfgApprovalPolicy = $state<"preview" | "preauth_low_risk" | "manual_all">("preview");
  let cfgRestEnabled = $state(true);
  let cfgMcpEnabled = $state(true);
  let cfgCanCreateProject = $state(false);

  // Issue new channel token form
  let issueChannel = $state<"rest" | "mcp">("rest");
  let issueLabel = $state("");
  let issueTtlDays = $state(90);

  // Project Member Allowlist Policy & Pending Changes
  let policyProjectUid = $state("");
  let policyAgentUid = $state("");
  let policyAllowedUserUids = $state<string[]>([]);
  let policyRoleEditor = $state(true);
  let policyRoleViewer = $state(true);
  let policyMaxPerRun = $state(5);
  let policyMaxTotal = $state(20);
  let projectPolicies = $state<AgentMemberPolicyRecord[]>([]);
  let memberChanges = $state<AgentMemberChangeRequestRecord[]>([]);

  let busy = $state(false);
  let errorMsg = $state<string | null>(null);
  let infoMsg = $state<string | null>(null);

  const effectiveMembers = $derived(loadedMembers.length > 0 ? loadedMembers : members);
  const activeHumans = $derived(
    effectiveMembers.filter((m) => m.status === "active" && m.account_kind === "human"),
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

  function getContrastText(hex: string): string {
    const clean = hex.replace(/^#/, "");
    if (!/^[0-9a-fA-F]{6}$/.test(clean)) return "#ffffff";
    const r = parseInt(clean.slice(0, 2), 16) / 255;
    const g = parseInt(clean.slice(2, 4), 16) / 255;
    const b = parseInt(clean.slice(4, 6), 16) / 255;
    const lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    return lum > 0.55 ? "#0f172a" : "#ffffff";
  }

  function agentInitials(a: { display_name: string; avatar_initials: string }): string {
    const custom = (a.avatar_initials ?? "").trim();
    if (custom) return custom.slice(0, 4);
    return a.display_name.trim().slice(0, 2).toUpperCase() || "AG";
  }

  function statusLabel(st: string): string {
    if (st === "active") return t("settings.agents.status_active");
    if (st === "paused") return t("settings.agents.status_paused");
    if (st === "revoked") return t("settings.agents.status_revoked");
    return st;
  }

  function tokenStatusLabel(st: string): string {
    if (st === "active") return t("settings.agents.token_status_active");
    if (st === "revoked") return t("settings.agents.token_status_revoked");
    if (st === "expired") return t("settings.agents.token_status_expired");
    return st;
  }

  function changeStatusLabel(st: string): string {
    if (st === "pending_confirmation") return t("settings.agents.change_status_pending");
    if (st === "approved") return t("settings.agents.change_status_approved");
    if (st === "rejected") return t("settings.agents.change_status_rejected");
    return st;
  }

  function changeActionLabel(act: string): string {
    if (act === "add_member") return t("settings.agents.change_action_add");
    if (act === "remove_member") return t("settings.agents.change_action_remove");
    return act;
  }

  function categoryLabel(cat: string): string {
    return t(`settings.agents.cat_${cat}`);
  }

  function syncDetailDrafts(detail: AgentDetail): void {
    cfgTtlDays = detail.default_ttl_days;
    cfgQuotaRpm = detail.quota_rpm;
    cfgQuotaDaily = detail.quota_daily_calls;
    cfgApprovalPolicy =
      detail.approval_policy === "preauth_low_risk" || detail.approval_policy === "manual_all"
        ? detail.approval_policy
        : "preview";
    cfgRestEnabled = detail.rest_enabled;
    cfgMcpEnabled = detail.mcp_enabled;
    cfgCanCreateProject = detail.can_create_project;
  }

  function ensureProjectDrafts(list: ProjectBrief[]): void {
    const next = { ...wizProjectDrafts };
    for (const p of list) {
      if (!next[p.project_uid]) {
        next[p.project_uid] = {
          selected: false,
          role: "viewer",
          granted_actions: [],
          allow_export: false,
          allow_delete_own: false,
        };
      }
    }
    wizProjectDrafts = next;
  }

  async function copyText(text: string): Promise<void> {
    copiedNotice = false;
    try {
      if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(text);
      }
    } catch {
      // Clipboard API may be blocked in non-secure contexts; still show confirmation banner
    }
    copiedNotice = true;
  }

  function buildCombinedCopyConfig(reveal: OneTimeRevealState): string {
    return JSON.stringify(
      {
        rest_base_url: reveal.guide?.rest_base_url ?? null,
        mcp_url: reveal.guide?.mcp_url ?? null,
        auth_summary: reveal.guide?.auth_summary ?? null,
        tokens: reveal.tokens.map((tok) => ({
          channel: tok.channel,
          label: tok.label,
          token_prefix: tok.token_prefix,
          fingerprint: tok.fingerprint,
          raw_token_once: tok.raw_token_once,
          config: (() => {
            try {
              return JSON.parse(tok.copy_config_json);
            } catch {
              return tok.copy_config_json;
            }
          })(),
        })),
      },
      null,
      2,
    );
  }

  async function loadAll(): Promise<void> {
    errorMsg = null;
    try {
      const [usersRes, projectsRes, agentsRes] = await Promise.all([
        apiRequest<{ users: SessionUser[] }>("/api/v1/auth/admin/users"),
        apiRequest<{ projects: ProjectBrief[] }>("/api/v1/projects"),
        apiRequest<{ agents: AgentDetail[] }>("/api/v1/agents/detailed"),
      ]);
      loadedMembers = usersRes.users;
      projects = projectsRes.projects;
      agents = agentsRes.agents;

      ensureProjectDrafts(projectsRes.projects);

      const drafts: Record<string, string> = {};
      for (const a of agentsRes.agents) {
        drafts[a.agent_uid] = a.owner_user_uid;
      }
      agentOwnerDrafts = drafts;

      const firstHuman = usersRes.users.find(
        (m) => m.status === "active" && m.account_kind === "human",
      );
      if (!wizOwnerUid && firstHuman) {
        wizOwnerUid = firstHuman.user_uid;
      }

      if (selectedAgentUid) {
        const refreshed = agentsRes.agents.find((a) => a.agent_uid === selectedAgentUid) ?? null;
        selectedAgent = refreshed;
        if (refreshed) syncDetailDrafts(refreshed);
      }

      const firstAgent = agentsRes.agents[0];
      if (!policyAgentUid && firstAgent) {
        policyAgentUid = firstAgent.agent_uid;
      }
      const firstProject = projectsRes.projects[0];
      if (!policyProjectUid && firstProject) {
        policyProjectUid = firstProject.project_uid;
      }
      if (policyProjectUid) {
        await loadProjectGovernance(policyProjectUid);
      }
    } catch (e) {
      errorMsg = formatErr(e);
    }
  }

  async function loadAgentDetail(agentUid: string): Promise<void> {
    selectedAgentUid = agentUid;
    connectionTest = null;
    try {
      const detail = await apiRequest<AgentDetail>(
        `/api/v1/agents/${encodeURIComponent(agentUid)}/detail`,
      );
      selectedAgent = detail;
      syncDetailDrafts(detail);
      agents = agents.map((a) => (a.agent_uid === detail.agent_uid ? detail : a));
    } catch (e) {
      errorMsg = formatErr(e);
    }
  }

  async function loadProjectGovernance(puid: string): Promise<void> {
    if (!puid) {
      projectPolicies = [];
      memberChanges = [];
      return;
    }
    try {
      const [polRes, chgRes] = await Promise.all([
        apiRequest<{ policies: AgentMemberPolicyRecord[] }>(
          `/api/v1/projects/${encodeURIComponent(puid)}/agent-member-policies`,
        ),
        apiRequest<{ requests: AgentMemberChangeRequestRecord[] }>(
          `/api/v1/projects/${encodeURIComponent(puid)}/agent-member-changes`,
        ),
      ]);
      projectPolicies = polRes.policies;
      memberChanges = chgRes.requests;
    } catch (e) {
      errorMsg = formatErr(e);
    }
  }

  function toggleWizardProjectCategory(projectUid: string, category: string): void {
    const draft = wizProjectDrafts[projectUid];
    if (!draft) return;
    const exists = draft.granted_actions.includes(category);
    const nextActions = exists
      ? draft.granted_actions.filter((c) => c !== category)
      : [...draft.granted_actions, category];
    wizProjectDrafts = {
      ...wizProjectDrafts,
      [projectUid]: { ...draft, granted_actions: nextActions },
    };
  }

  function togglePolicyAllowedUser(userUid: string): void {
    if (policyAllowedUserUids.includes(userUid)) {
      policyAllowedUserUids = policyAllowedUserUids.filter((u) => u !== userUid);
    } else {
      policyAllowedUserUids = [...policyAllowedUserUids, userUid];
    }
  }

  function resetWizard(): void {
    wizStepTo(1);
    wizDisplayName = "";
    wizAvatarColor = "#1d4ed8";
    wizAvatarInitials = "";
    wizResponsibility = "";
    wizWebEnabled = false;
    wizWebUsername = "";
    wizWebPassword = "";
    wizRestEnabled = true;
    wizMcpEnabled = true;
    wizTtlDays = 90;
    wizQuotaRpm = 60;
    wizQuotaDaily = 10000;
    wizApprovalPolicy = "preview";
    wizCanCreateProject = false;
    const resetDrafts: Record<string, WizardProjectDraft> = {};
    for (const p of projects) {
      resetDrafts[p.project_uid] = {
        selected: false,
        role: "viewer",
        granted_actions: [],
        allow_export: false,
        allow_delete_own: false,
      };
    }
    wizProjectDrafts = resetDrafts;
  }

  function wizStepTo(step: 1 | 2 | 3 | 4): void {
    wizardStep = step;
  }

  async function submitWizard(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    if (!wizDisplayName.trim() || !wizOwnerUid) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    copiedNotice = false;
    try {
      const projectGrants = Object.entries(wizProjectDrafts)
        .filter(([, d]) => d.selected)
        .map(([project_uid, d]) => ({
          project_uid,
          role: d.role,
          granted_actions: d.granted_actions,
          allow_export: d.allow_export,
          allow_delete_own: d.allow_delete_own,
        }));

      const res = await apiRequest<AgentWizardResult>("/api/v1/agents/wizard", {
        method: "POST",
        csrf: true,
        body: {
          display_name: wizDisplayName.trim(),
          avatar_color: wizAvatarColor,
          avatar_initials: wizAvatarInitials.trim(),
          responsibility: wizResponsibility.trim(),
          owner_user_uid: wizOwnerUid,
          locale: wizLocale,
          project_grants: projectGrants,
          web_login_enabled: wizWebEnabled,
          web_username: wizWebEnabled ? wizWebUsername.trim() || null : null,
          web_password: wizWebEnabled ? wizWebPassword || null : null,
          rest_enabled: wizRestEnabled,
          mcp_enabled: wizMcpEnabled,
          ttl_days: Number(wizTtlDays),
          approval_policy: wizApprovalPolicy,
          quota_rpm: Number(wizQuotaRpm),
          quota_daily_calls: Number(wizQuotaDaily),
          can_create_project: wizCanCreateProject,
        },
      });

      oneTimeReveal = {
        tokens: res.issued_tokens_once,
        guide: res.connection_guide,
      };
      selectedAgentUid = res.agent.agent_uid;
      selectedAgent = res.agent;
      policyAgentUid = res.agent.agent_uid;
      syncDetailDrafts(res.agent);
      infoMsg = t("settings.agents.created_ok");
      wizardOpen = false;
      resetWizard();
      await loadAll();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function updateAgentOwner(agentUid: string): Promise<void> {
    const nextOwner = agentOwnerDrafts[agentUid];
    if (!nextOwner) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest(`/api/v1/agents/${encodeURIComponent(agentUid)}/owner`, {
        method: "POST",
        csrf: true,
        body: { owner_user_uid: nextOwner },
      });
      infoMsg = t("settings.agents.owner_updated");
      await loadAll();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function updateAgentStatus(agentUid: string, nextStatus: "active" | "paused"): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest(`/api/v1/agents/${encodeURIComponent(agentUid)}/status`, {
        method: "POST",
        csrf: true,
        body: { status: nextStatus },
      });
      infoMsg = t("settings.agents.status_updated");
      await loadAll();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function reconfirmServiceIdentity(agentUid: string): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      const updated = await apiRequest<AgentDetail>(
        `/api/v1/agents/${encodeURIComponent(agentUid)}/reconfirm-service-identity`,
        {
          method: "POST",
          csrf: true,
          body: {},
        },
      );
      if (selectedAgentUid === agentUid) {
        selectedAgent = updated;
      }
      infoMsg = t("settings.agents.reconfirmed_ok");
      await loadAll();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function emergencyRevoke(agentUid: string): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest(`/api/v1/agents/${encodeURIComponent(agentUid)}/emergency-revoke`, {
        method: "POST",
        csrf: true,
        body: {},
      });
      infoMsg = t("settings.agents.emergency_done");
      await loadAll();
      await loadAgentDetail(agentUid);
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function runTestConnection(agentUid: string): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      connectionTest = await apiRequest<AgentConnectionTestResult>(
        `/api/v1/agents/${encodeURIComponent(agentUid)}/test-connection`,
        {
          method: "POST",
          csrf: true,
          body: {},
        },
      );
      infoMsg = connectionTest.overall_ok
        ? t("settings.agents.test_pass")
        : t("settings.agents.test_fail");
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function saveAgentConfig(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    if (!selectedAgent) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      const updated = await apiRequest<AgentDetail>(
        `/api/v1/agents/${encodeURIComponent(selectedAgent.agent_uid)}/config`,
        {
          method: "POST",
          csrf: true,
          body: {
            default_ttl_days: Number(cfgTtlDays),
            quota_rpm: Number(cfgQuotaRpm),
            quota_daily_calls: Number(cfgQuotaDaily),
            approval_policy: cfgApprovalPolicy,
            rest_enabled: cfgRestEnabled,
            mcp_enabled: cfgMcpEnabled,
            can_create_project: cfgCanCreateProject,
          },
        },
      );
      selectedAgent = updated;
      syncDetailDrafts(updated);
      infoMsg = t("settings.agents.config_saved");
      await loadAll();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function issueNewToken(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    if (!selectedAgent) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    copiedNotice = false;
    try {
      const issued = await apiRequest<OneTimeIssuedToken>(
        `/api/v1/agents/${encodeURIComponent(selectedAgent.agent_uid)}/tokens`,
        {
          method: "POST",
          csrf: true,
          body: {
            channel: issueChannel,
            label: issueLabel.trim() || `${issueChannel}-token`,
            ttl_days: Number(issueTtlDays),
          },
        },
      );
      oneTimeReveal = {
        tokens: [issued],
        guide: selectedAgent.connection_guide,
      };
      issueLabel = "";
      infoMsg = t("settings.agents.token_issued");
      await loadAgentDetail(selectedAgent.agent_uid);
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function rotateToken(agentUid: string, tokenUid: string): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    copiedNotice = false;
    try {
      const issued = await apiRequest<OneTimeIssuedToken>(
        `/api/v1/agents/${encodeURIComponent(agentUid)}/tokens/${encodeURIComponent(tokenUid)}/rotate`,
        {
          method: "POST",
          csrf: true,
          body: { revoke_old_immediately: true },
        },
      );
      oneTimeReveal = {
        tokens: [issued],
        guide: selectedAgent?.connection_guide ?? null,
      };
      infoMsg = t("settings.agents.token_rotated");
      await loadAgentDetail(agentUid);
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function revokeSingleToken(agentUid: string, tokenUid: string): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest<AgentTokenMeta>(
        `/api/v1/agents/${encodeURIComponent(agentUid)}/tokens/${encodeURIComponent(tokenUid)}/revoke`,
        {
          method: "POST",
          csrf: true,
          body: { reason: "manual_single_revoke" },
        },
      );
      infoMsg = t("settings.agents.token_revoked");
      await loadAgentDetail(agentUid);
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function reissueLostToken(agentUid: string, tokenUid: string): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    copiedNotice = false;
    try {
      const issued = await apiRequest<OneTimeIssuedToken>(
        `/api/v1/agents/${encodeURIComponent(agentUid)}/tokens/${encodeURIComponent(tokenUid)}/reissue`,
        {
          method: "POST",
          csrf: true,
          body: {},
        },
      );
      oneTimeReveal = {
        tokens: [issued],
        guide: selectedAgent?.connection_guide ?? null,
      };
      infoMsg = t("settings.agents.token_reissued");
      await loadAgentDetail(agentUid);
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function saveMemberPolicy(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    if (!policyProjectUid || !policyAgentUid) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      const roles: string[] = [];
      if (policyRoleEditor) roles.push("editor");
      if (policyRoleViewer) roles.push("viewer");
      await apiRequest<AgentMemberPolicyRecord>(
        `/api/v1/projects/${encodeURIComponent(policyProjectUid)}/agent-member-policies`,
        {
          method: "POST",
          csrf: true,
          body: {
            agent_uid: policyAgentUid,
            enabled: true,
            allowed_user_uids: policyAllowedUserUids,
            allowed_roles: roles.length > 0 ? roles : ["viewer"],
            max_members_per_run: Number(policyMaxPerRun),
            max_total_managed: Number(policyMaxTotal),
          },
        },
      );
      infoMsg = t("settings.agents.policy_saved");
      await loadProjectGovernance(policyProjectUid);
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function decideMemberChange(requestUid: string, approve: boolean): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest<AgentMemberChangeRequestRecord>(
        `/api/v1/projects/agent-member-changes/${encodeURIComponent(requestUid)}/decide`,
        {
          method: "POST",
          csrf: true,
          body: { approve, note: "" },
        },
      );
      infoMsg = t("settings.agents.change_decided");
      if (policyProjectUid) {
        await loadProjectGovernance(policyProjectUid);
      }
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  onMount(() => {
    void loadAll();
  });
</script>

<div data-testid="agent-management-panel">
  <div class="nk-row" style="justify-content: space-between; margin-bottom: 0.75rem;">
    <div>
      <h2 style="margin: 0 0 0.25rem 0;">{t("settings.agents.title")}</h2>
      <p class="nk-muted" style="margin: 0;">{t("settings.agents.subtitle")}</p>
    </div>
    <button
      type="button"
      class="nk-button nk-button-primary"
      data-testid="agent-wizard-toggle-btn"
      onclick={() => {
        wizardOpen = !wizardOpen;
        if (wizardOpen) wizStepTo(1);
      }}
    >
      {wizardOpen ? t("settings.agents.wizard_close") : t("settings.agents.wizard_open")}
    </button>
  </div>

  {#if errorMsg}
    <div class="nk-alert-error" role="alert" data-testid="agents-error">{errorMsg}</div>
  {/if}
  {#if infoMsg}
    <div class="nk-alert-success" role="status" data-testid="agents-info">{infoMsg}</div>
  {/if}

  <!-- One-time secret reveal banner (in-memory only; disappears on reload) -->
  {#if oneTimeReveal}
    <section
      class="nk-card"
      style="border-color: var(--nk-accent); background: var(--nk-surface-subtle);"
      data-testid="one-time-token-panel"
    >
      <div class="nk-row" style="justify-content: space-between; margin-bottom: 0.5rem;">
        <h3 style="margin: 0;">{t("settings.agents.once_title")}</h3>
        <div class="nk-row">
          <button
            type="button"
            class="nk-button nk-button-primary"
            data-testid="copy-token-config-btn"
            onclick={() => oneTimeReveal && void copyText(buildCombinedCopyConfig(oneTimeReveal))}
          >
            {t("settings.agents.copy_config_btn")}
          </button>
          <button
            type="button"
            class="nk-button"
            data-testid="dismiss-one-time-panel"
            onclick={() => {
              oneTimeReveal = null;
              copiedNotice = false;
            }}
          >
            {t("settings.agents.once_dismiss")}
          </button>
        </div>
      </div>

      <div class="nk-alert-error" role="status" style="margin-bottom: 0.75rem;">
        {t("settings.agents.once_warning")}
      </div>

      {#if copiedNotice}
        <div class="nk-alert-success" role="status" data-testid="copy-config-notice">
          {t("settings.agents.copied_notice")}
        </div>
      {/if}

      {#if oneTimeReveal.guide}
        <div style="margin-bottom: 0.75rem;">
          <p style="margin: 0.25rem 0;">
            <strong>{t("settings.agents.rest_url_label")}:</strong>
            <code class="nk-mono" data-testid="once-rest-url">{oneTimeReveal.guide.rest_base_url}</code>
          </p>
          <p style="margin: 0.25rem 0;">
            <strong>{t("settings.agents.mcp_url_label")}:</strong>
            <code class="nk-mono" data-testid="once-mcp-url">{oneTimeReveal.guide.mcp_url}</code>
          </p>
          <p style="margin: 0.25rem 0;">
            <strong>{t("settings.agents.auth_summary_label")}:</strong>
            <code class="nk-mono" data-testid="once-auth-summary">{oneTimeReveal.guide.auth_summary}</code>
          </p>
          <p class="nk-muted" style="margin: 0.35rem 0;">
            {locale === "zh-CN" ? oneTimeReveal.guide.auth_guide_zh : oneTimeReveal.guide.auth_guide_en}
          </p>
        </div>
      {/if}

      <ul class="nk-list">
        {#each oneTimeReveal.tokens as tok (tok.token_uid)}
          <li class="nk-list-item" style="flex-direction: column; align-items: stretch; background: var(--nk-surface);">
            <div class="nk-row" style="justify-content: space-between;">
              <strong>
                {tok.channel === "mcp"
                  ? t("settings.agents.channel_mcp_short")
                  : t("settings.agents.channel_rest_short")} · {tok.label}
              </strong>
              <button
                type="button"
                class="nk-button"
                data-testid={`copy-raw-token-${tok.channel}`}
                onclick={() => void copyText(tok.raw_token_once)}
              >
                {t("settings.agents.copy_token_btn")}
              </button>
            </div>
            <div style="margin-top: 0.35rem;">
              <span class="nk-muted">{t("settings.agents.once_raw_token")}:</span>
              <code
                class="nk-mono"
                style="display: block; margin-top: 0.2rem;"
                data-testid={`once-raw-token-${tok.channel}`}
              >
                {tok.raw_token_once}
              </code>
            </div>
            <div class="nk-muted" style="font-size: 0.85rem;">
              {t("settings.agents.once_prefix")}: <code>{tok.token_prefix}</code> ·
              {t("settings.agents.once_fingerprint")}: <code>{tok.fingerprint}</code> ·
              {t("settings.agents.once_expires")}: {formatTs(tok.expires_at_ms)}
            </div>
          </li>
        {/each}
      </ul>
    </section>
  {/if}

  <!-- Multi-Step Creation Wizard -->
  {#if wizardOpen}
    <section class="nk-card" data-testid="agent-wizard">
      <h3 style="margin-top: 0;">{t("settings.agents.wizard_title")}</h3>
      <div class="nk-row" role="group" aria-label={t("settings.agents.wizard_title")} style="margin-bottom: 1rem;">
        <button
          type="button"
          class="nk-button"
          aria-pressed={wizardStep === 1}
          data-testid="wizard-step-btn-1"
          onclick={() => wizStepTo(1)}
        >
          {t("settings.agents.step_identity")}
        </button>
        <button
          type="button"
          class="nk-button"
          aria-pressed={wizardStep === 2}
          data-testid="wizard-step-btn-2"
          onclick={() => wizStepTo(2)}
        >
          {t("settings.agents.step_projects")}
        </button>
        <button
          type="button"
          class="nk-button"
          aria-pressed={wizardStep === 3}
          data-testid="wizard-step-btn-3"
          onclick={() => wizStepTo(3)}
        >
          {t("settings.agents.step_channels")}
        </button>
        <button
          type="button"
          class="nk-button"
          aria-pressed={wizardStep === 4}
          data-testid="wizard-step-btn-4"
          onclick={() => wizStepTo(4)}
        >
          {t("settings.agents.step_policy")}
        </button>
      </div>

      <form onsubmit={(e) => void submitWizard(e)}>
        {#if wizardStep === 1}
          <div data-testid="wizard-step-identity" style="max-width: 36rem;">
            <div class="nk-field">
              <label for="nk-wiz-name">{t("settings.agents.display_name")}</label>
              <input
                id="nk-wiz-name"
                class="nk-input"
                type="text"
                required
                data-testid="wizard-display-name"
                bind:value={wizDisplayName}
              />
            </div>
            <div class="nk-row" style="gap: 0.75rem;">
              <div class="nk-field" style="flex: 1; min-width: 8rem;">
                <label for="nk-wiz-color">{t("settings.agents.avatar_color")}</label>
                <input
                  id="nk-wiz-color"
                  class="nk-input"
                  type="color"
                  data-testid="wizard-avatar-color"
                  bind:value={wizAvatarColor}
                />
              </div>
              <div class="nk-field" style="flex: 1; min-width: 10rem;">
                <label for="nk-wiz-initials">{t("settings.agents.avatar_initials")}</label>
                <input
                  id="nk-wiz-initials"
                  class="nk-input"
                  type="text"
                  maxlength="4"
                  data-testid="wizard-avatar-initials"
                  bind:value={wizAvatarInitials}
                />
              </div>
            </div>
            <div class="nk-field">
              <label for="nk-wiz-resp">{t("settings.agents.responsibility")}</label>
              <input
                id="nk-wiz-resp"
                class="nk-input"
                type="text"
                required
                data-testid="wizard-responsibility"
                bind:value={wizResponsibility}
              />
            </div>
            <div class="nk-row" style="gap: 0.75rem;">
              <div class="nk-field" style="flex: 1; min-width: 12rem;">
                <label for="nk-wiz-owner">{t("settings.agents.owner")}</label>
                <select
                  id="nk-wiz-owner"
                  class="nk-input"
                  required
                  data-testid="wizard-owner-select"
                  bind:value={wizOwnerUid}
                >
                  {#each activeHumans as h (h.user_uid)}
                    <option value={h.user_uid}>{h.username}</option>
                  {/each}
                </select>
              </div>
              <div class="nk-field" style="flex: 1; min-width: 12rem;">
                <label for="nk-wiz-locale">{t("settings.agents.locale")}</label>
                <select
                  id="nk-wiz-locale"
                  class="nk-input"
                  data-testid="wizard-locale-select"
                  bind:value={wizLocale}
                >
                  <option value="zh-CN">{t("settings.agents.locale_zh")}</option>
                  <option value="en">{t("settings.agents.locale_en")}</option>
                </select>
              </div>
            </div>
          </div>
        {:else if wizardStep === 2}
          <div data-testid="wizard-step-projects">
            <p class="nk-muted" style="margin-top: 0;">{t("settings.agents.projects_hint")}</p>
            {#if projects.length === 0}
              <p class="nk-muted">{t("settings.agents.projects_empty")}</p>
            {:else}
              <ul class="nk-list">
                {#each projects as p (p.project_uid)}
                  {@const draft = wizProjectDrafts[p.project_uid]}
                  {#if draft}
                    <li class="nk-list-item" style="flex-direction: column; align-items: stretch;">
                      <div class="nk-row" style="justify-content: space-between;">
                        <label class="nk-row">
                          <input
                            type="checkbox"
                            data-testid={`wizard-project-check-${p.project_uid}`}
                            bind:checked={draft.selected}
                          />
                          <strong>{p.name}</strong>
                          <span class="nk-muted">({p.project_uid})</span>
                        </label>
                      </div>
                      {#if draft.selected}
                        <div style="margin-top: 0.5rem; padding-left: 0.75rem; border-left: 2px solid var(--nk-border);">
                          <div class="nk-field" style="max-width: 18rem;">
                            <label for={`wiz-role-${p.project_uid}`}>{t("settings.agents.project_role")}</label>
                            <select
                              id={`wiz-role-${p.project_uid}`}
                              class="nk-input"
                              data-testid={`wizard-project-role-${p.project_uid}`}
                              bind:value={draft.role}
                            >
                              <option value="viewer">{t("settings.agents.role_viewer")}</option>
                              <option value="editor">{t("settings.agents.role_editor")}</option>
                            </select>
                          </div>
                          <div style="margin-bottom: 0.5rem;">
                            <span style="font-weight: 600; font-size: 0.9rem;">
                              {t("settings.agents.categories_label")}
                            </span>
                            <div class="nk-row" style="margin-top: 0.35rem; gap: 0.65rem;">
                              {#each GRANULAR_CATEGORIES as cat (cat)}
                                <label class="nk-row" style="gap: 0.3rem;">
                                  <input
                                    type="checkbox"
                                    checked={draft.granted_actions.includes(cat)}
                                    data-testid={`wizard-project-cat-${p.project_uid}-${cat}`}
                                    onchange={() => toggleWizardProjectCategory(p.project_uid, cat)}
                                  />
                                  <span>{categoryLabel(cat)}</span>
                                </label>
                              {/each}
                            </div>
                          </div>
                          <div class="nk-row" style="gap: 1rem;">
                            <label class="nk-row" style="gap: 0.35rem;">
                              <input
                                type="checkbox"
                                data-testid={`wizard-project-export-${p.project_uid}`}
                                bind:checked={draft.allow_export}
                              />
                              <span>{t("settings.agents.allow_export")}</span>
                            </label>
                            <label class="nk-row" style="gap: 0.35rem;">
                              <input
                                type="checkbox"
                                data-testid={`wizard-project-delete-own-${p.project_uid}`}
                                bind:checked={draft.allow_delete_own}
                              />
                              <span>{t("settings.agents.allow_delete_own")}</span>
                            </label>
                          </div>
                        </div>
                      {/if}
                    </li>
                  {/if}
                {/each}
              </ul>
            {/if}
          </div>
        {:else if wizardStep === 3}
          <div data-testid="wizard-step-channels" style="max-width: 34rem;">
            <div class="nk-field">
              <label class="nk-row">
                <input
                  type="checkbox"
                  data-testid="wizard-channel-rest"
                  bind:checked={wizRestEnabled}
                />
                <span>{t("settings.agents.channel_rest")}</span>
              </label>
            </div>
            <div class="nk-field">
              <label class="nk-row">
                <input
                  type="checkbox"
                  data-testid="wizard-channel-mcp"
                  bind:checked={wizMcpEnabled}
                />
                <span>{t("settings.agents.channel_mcp")}</span>
              </label>
            </div>
            <div class="nk-field">
              <label class="nk-row">
                <input
                  type="checkbox"
                  data-testid="wizard-channel-web"
                  bind:checked={wizWebEnabled}
                />
                <span>{t("settings.agents.channel_web")}</span>
              </label>
            </div>
            {#if wizWebEnabled}
              <div class="nk-field">
                <label for="nk-wiz-web-user">{t("settings.agents.web_username")}</label>
                <input
                  id="nk-wiz-web-user"
                  class="nk-input"
                  type="text"
                  required
                  data-testid="wizard-web-username"
                  bind:value={wizWebUsername}
                />
              </div>
              <div class="nk-field">
                <label for="nk-wiz-web-pwd">{t("settings.agents.web_password")}</label>
                <input
                  id="nk-wiz-web-pwd"
                  class="nk-input"
                  type="password"
                  autocomplete="new-password"
                  required
                  data-testid="wizard-web-password"
                  bind:value={wizWebPassword}
                />
              </div>
            {/if}
          </div>
        {:else}
          <div data-testid="wizard-step-policy" style="max-width: 34rem;">
            <div class="nk-field">
              <label for="nk-wiz-ttl">{t("settings.agents.ttl_days")}</label>
              <input
                id="nk-wiz-ttl"
                class="nk-input"
                type="number"
                min="1"
                max="365"
                required
                data-testid="wizard-ttl-days"
                bind:value={wizTtlDays}
              />
            </div>
            <div class="nk-row" style="gap: 0.75rem;">
              <div class="nk-field" style="flex: 1; min-width: 10rem;">
                <label for="nk-wiz-rpm">{t("settings.agents.quota_rpm")}</label>
                <input
                  id="nk-wiz-rpm"
                  class="nk-input"
                  type="number"
                  min="1"
                  required
                  data-testid="wizard-quota-rpm"
                  bind:value={wizQuotaRpm}
                />
              </div>
              <div class="nk-field" style="flex: 1; min-width: 10rem;">
                <label for="nk-wiz-daily">{t("settings.agents.quota_daily")}</label>
                <input
                  id="nk-wiz-daily"
                  class="nk-input"
                  type="number"
                  min="1"
                  required
                  data-testid="wizard-quota-daily"
                  bind:value={wizQuotaDaily}
                />
              </div>
            </div>
            <div class="nk-field">
              <label for="nk-wiz-approval">{t("settings.agents.approval_policy")}</label>
              <select
                id="nk-wiz-approval"
                class="nk-input"
                data-testid="wizard-approval-policy"
                bind:value={wizApprovalPolicy}
              >
                <option value="preview">{t("settings.agents.policy_preview")}</option>
                <option value="preauth_low_risk">{t("settings.agents.policy_preauth")}</option>
                <option value="manual_all">{t("settings.agents.policy_manual")}</option>
              </select>
            </div>
            <div class="nk-field">
              <label class="nk-row">
                <input
                  type="checkbox"
                  data-testid="wizard-can-create-project"
                  bind:checked={wizCanCreateProject}
                />
                <span>{t("settings.agents.can_create_project")}</span>
              </label>
            </div>
          </div>
        {/if}

        <div class="nk-row" style="margin-top: 1rem; justify-content: space-between;">
          <div class="nk-row">
            {#if wizardStep > 1}
              <button
                type="button"
                class="nk-button"
                data-testid="wizard-prev-btn"
                onclick={() => wizStepTo((wizardStep - 1) as 1 | 2 | 3 | 4)}
              >
                {t("settings.agents.step_prev")}
              </button>
            {/if}
            {#if wizardStep < 4}
              <button
                type="button"
                class="nk-button nk-button-primary"
                data-testid="wizard-next-btn"
                onclick={() => wizStepTo((wizardStep + 1) as 1 | 2 | 3 | 4)}
              >
                {t("settings.agents.step_next")}
              </button>
            {/if}
          </div>
          {#if wizardStep === 4}
            <button
              type="submit"
              class="nk-button nk-button-primary"
              disabled={busy || !wizDisplayName.trim() || !wizOwnerUid}
              data-testid="wizard-submit-btn"
            >
              {t("settings.agents.wizard_submit")}
            </button>
          {/if}
        </div>
      </form>
    </section>
  {/if}

  <!-- Agent List (preserves T048 exact data-testids) -->
  <section style="margin-top: 1rem;">
    <h3>{t("settings.agents.list_title")}</h3>
    {#if agents.length === 0}
      <p class="nk-muted">{t("settings.agents.list_empty")}</p>
    {:else}
      <ul class="nk-list" data-testid="settings-agents-list">
        {#each agents as a (a.agent_uid)}
          <li class="nk-list-item" data-testid={`agent-row-${a.agent_uid}`}>
            <div class="nk-row" style="gap: 0.65rem;">
              <span
                aria-hidden="true"
                style={`display: inline-flex; align-items: center; justify-content: center; min-width: 2rem; height: 2rem; padding: 0 0.35rem; border-radius: 999px; font-weight: 700; font-size: 0.85rem; background: ${a.avatar_color}; color: ${getContrastText(a.avatar_color)};`}
              >
                {agentInitials(a)}
              </span>
              <div>
                <strong>{a.display_name}</strong>
                <span class="nk-muted">
                  · {statusLabel(a.status)} · {t("settings.agents.owner")}: {a.owner_username}
                </span>
                {#if a.needs_owner_reconfirmation}
                  <span
                    style="display: inline-block; margin-left: 0.35rem; padding: 0.1rem 0.5rem; border-radius: 999px; font-size: 0.8rem; font-weight: 600; background: #fffbeb; color: #92400e; border: 1px solid #f59e0b;"
                    data-testid={`agent-reconfirm-badge-${a.agent_uid}`}
                  >
                    {t("settings.agents.reconfirm_badge")}
                  </span>
                {/if}
                {#if a.responsibility}
                  <div class="nk-muted" style="font-size: 0.85rem;">
                    {a.responsibility}
                    {#if a.rest_enabled} · {t("settings.agents.channel_rest_short")}{/if}
                    {#if a.mcp_enabled} · {t("settings.agents.channel_mcp_short")}{/if}
                    {#if a.web_login_enabled} · {t("settings.agents.channel_web_short")}{/if}
                  </div>
                {/if}
              </div>
            </div>

            <div class="nk-row" style="gap: 0.5rem;">
              <label class="nk-sr-only" for={`owner-${a.agent_uid}`}>{t("settings.agents.owner")}</label>
              <select
                id={`owner-${a.agent_uid}`}
                class="nk-input"
                style="width: auto;"
                data-testid={`agent-owner-select-${a.agent_uid}`}
                bind:value={agentOwnerDrafts[a.agent_uid]}
              >
                {#each activeHumans as cand (cand.user_uid)}
                  <option value={cand.user_uid}>{cand.username}</option>
                {/each}
              </select>
              <button
                type="button"
                class="nk-button"
                disabled={busy}
                data-testid={`agent-save-owner-${a.agent_uid}`}
                onclick={() => void updateAgentOwner(a.agent_uid)}
              >
                {t("settings.agents.save_owner")}
              </button>
              {#if a.needs_owner_reconfirmation}
                <button
                  type="button"
                  class="nk-button nk-button-primary"
                  disabled={busy}
                  data-testid={`agent-reconfirm-btn-${a.agent_uid}`}
                  onclick={() => void reconfirmServiceIdentity(a.agent_uid)}
                >
                  {t("settings.agents.reconfirm_btn")}
                </button>
              {/if}
              {#if a.status === "active"}
                <button
                  type="button"
                  class="nk-button"
                  disabled={busy}
                  data-testid={`agent-pause-${a.agent_uid}`}
                  onclick={() => void updateAgentStatus(a.agent_uid, "paused")}
                >
                  {t("settings.agents.pause")}
                </button>
              {:else}
                <button
                  type="button"
                  class="nk-button"
                  disabled={busy}
                  data-testid={`agent-resume-${a.agent_uid}`}
                  onclick={() => void updateAgentStatus(a.agent_uid, "active")}
                >
                  {t("settings.agents.resume")}
                </button>
              {/if}
              <button
                type="button"
                class="nk-button"
                aria-pressed={selectedAgentUid === a.agent_uid}
                data-testid={`agent-select-${a.agent_uid}`}
                onclick={() => void loadAgentDetail(a.agent_uid)}
              >
                {t("settings.agents.detail_open")}
              </button>
            </div>
          </li>
        {/each}
      </ul>
    {/if}
  </section>

  <!-- Agent Detail Panel -->
  {#if selectedAgent}
    <section class="nk-card" style="margin-top: 1.25rem;" data-testid="agent-detail-panel">
      <div class="nk-row" style="justify-content: space-between; margin-bottom: 0.75rem;">
        <div>
          <h3 style="margin: 0;">{t("settings.agents.detail_title")}: {selectedAgent.display_name}</h3>
          <p class="nk-muted" style="margin: 0.2rem 0 0 0;">
            {selectedAgent.agent_uid} · {statusLabel(selectedAgent.status)} ·
            {t("settings.agents.owner")}: {selectedAgent.owner_username}
          </p>
        </div>
        <div class="nk-row">
          <button
            type="button"
            class="nk-button nk-button-primary"
            disabled={busy}
            data-testid="agent-test-connection-btn"
            onclick={() => selectedAgent && void runTestConnection(selectedAgent.agent_uid)}
          >
            {t("settings.agents.test_connection")}
          </button>
          <button
            type="button"
            class="nk-button nk-button-danger"
            disabled={busy}
            data-testid="agent-emergency-revoke-btn"
            onclick={() => selectedAgent && void emergencyRevoke(selectedAgent.agent_uid)}
          >
            {t("settings.agents.emergency_revoke")}
          </button>
        </div>
      </div>

      {#if connectionTest && connectionTest.agent_uid === selectedAgent.agent_uid}
        <div
          class={connectionTest.overall_ok ? "nk-alert-success" : "nk-alert-error"}
          role="status"
          data-testid="agent-connection-test-result"
        >
          <strong>
            {connectionTest.overall_ok
              ? t("settings.agents.test_pass")
              : t("settings.agents.test_fail")}
          </strong>
          <ul style="margin: 0.4rem 0 0 1.2rem; padding: 0;">
            {#each connectionTest.checks as c (c.check)}
              <li data-testid={`conn-check-${c.check}`}>
                {c.check}: {c.ok ? t("settings.agents.check_ok") : t("settings.agents.check_fail")} ({c.detail})
              </li>
            {/each}
          </ul>
        </div>
      {/if}

      <!-- Authorized Projects -->
      <div style="margin-bottom: 1rem;">
        <h4>{t("settings.agents.grants_title")}</h4>
        {#if selectedAgent.project_grants.length === 0}
          <p class="nk-muted">{t("settings.agents.grants_empty")}</p>
        {:else}
          <ul class="nk-list">
            {#each selectedAgent.project_grants as g (g.project_uid)}
              <li class="nk-list-item">
                <div>
                  <strong>{g.project_name}</strong>
                  <span class="nk-muted">
                    · {g.role} · {g.granted_actions.join(", ")}
                  </span>
                </div>
              </li>
            {/each}
          </ul>
        {/if}
      </div>

      <!-- Edit Quota / TTL / Channels -->
      <form
        onsubmit={(e) => void saveAgentConfig(e)}
        style="margin-bottom: 1.25rem; max-width: 38rem;"
        data-testid="agent-config-form"
      >
        <h4>{t("settings.agents.config_title")}</h4>
        <div class="nk-row" style="gap: 0.75rem;">
          <div class="nk-field" style="flex: 1; min-width: 8rem;">
            <label for="nk-cfg-ttl">{t("settings.agents.ttl_days")}</label>
            <input
              id="nk-cfg-ttl"
              class="nk-input"
              type="number"
              min="1"
              max="365"
              data-testid="agent-config-ttl"
              bind:value={cfgTtlDays}
            />
          </div>
          <div class="nk-field" style="flex: 1; min-width: 8rem;">
            <label for="nk-cfg-rpm">{t("settings.agents.quota_rpm")}</label>
            <input
              id="nk-cfg-rpm"
              class="nk-input"
              type="number"
              min="1"
              data-testid="agent-config-rpm"
              bind:value={cfgQuotaRpm}
            />
          </div>
          <div class="nk-field" style="flex: 1; min-width: 8rem;">
            <label for="nk-cfg-daily">{t("settings.agents.quota_daily")}</label>
            <input
              id="nk-cfg-daily"
              class="nk-input"
              type="number"
              min="1"
              data-testid="agent-config-daily"
              bind:value={cfgQuotaDaily}
            />
          </div>
        </div>
        <div class="nk-field" style="max-width: 22rem;">
          <label for="nk-cfg-policy">{t("settings.agents.approval_policy")}</label>
          <select
            id="nk-cfg-policy"
            class="nk-input"
            data-testid="agent-config-policy"
            bind:value={cfgApprovalPolicy}
          >
            <option value="preview">{t("settings.agents.policy_preview")}</option>
            <option value="preauth_low_risk">{t("settings.agents.policy_preauth")}</option>
            <option value="manual_all">{t("settings.agents.policy_manual")}</option>
          </select>
        </div>
        <div class="nk-row" style="gap: 1rem; margin-bottom: 0.75rem;">
          <label class="nk-row">
            <input type="checkbox" data-testid="agent-config-rest" bind:checked={cfgRestEnabled} />
            <span>{t("settings.agents.channel_rest")}</span>
          </label>
          <label class="nk-row">
            <input type="checkbox" data-testid="agent-config-mcp" bind:checked={cfgMcpEnabled} />
            <span>{t("settings.agents.channel_mcp")}</span>
          </label>
          <label class="nk-row">
            <input
              type="checkbox"
              data-testid="agent-config-create-proj"
              bind:checked={cfgCanCreateProject}
            />
            <span>{t("settings.agents.can_create_project")}</span>
          </label>
        </div>
        <button
          type="submit"
          class="nk-button nk-button-primary"
          disabled={busy}
          data-testid="agent-config-save-btn"
        >
          {t("settings.agents.save_config")}
        </button>
      </form>

      <!-- Channel Tokens (Prefix & Fingerprint only — ZERO plaintext!) -->
      <div style="margin-bottom: 1.25rem;">
        <h4>{t("settings.agents.tokens_title")}</h4>

        <form
          onsubmit={(e) => void issueNewToken(e)}
          class="nk-row"
          style="gap: 0.5rem; align-items: flex-end; margin-bottom: 0.75rem;"
          data-testid="issue-token-form"
        >
          <div class="nk-field" style="margin-bottom: 0; min-width: 8rem;">
            <label for="nk-tok-channel">{t("settings.agents.token_channel")}</label>
            <select
              id="nk-tok-channel"
              class="nk-input"
              data-testid="issue-token-channel"
              bind:value={issueChannel}
            >
              <option value="rest">{t("settings.agents.channel_rest_short")}</option>
              <option value="mcp">{t("settings.agents.channel_mcp_short")}</option>
            </select>
          </div>
          <div class="nk-field" style="margin-bottom: 0; min-width: 10rem;">
            <label for="nk-tok-label">{t("settings.agents.token_label")}</label>
            <input
              id="nk-tok-label"
              class="nk-input"
              type="text"
              data-testid="issue-token-label"
              bind:value={issueLabel}
            />
          </div>
          <div class="nk-field" style="margin-bottom: 0; width: 7rem;">
            <label for="nk-tok-ttl">{t("settings.agents.ttl_days")}</label>
            <input
              id="nk-tok-ttl"
              class="nk-input"
              type="number"
              min="1"
              max="365"
              data-testid="issue-token-ttl"
              bind:value={issueTtlDays}
            />
          </div>
          <button
            type="submit"
            class="nk-button nk-button-primary"
            disabled={busy}
            data-testid="issue-token-submit-btn"
          >
            {t("settings.agents.issue_token_btn")}
          </button>
        </form>

        {#if selectedAgent.tokens.length === 0}
          <p class="nk-muted">{t("settings.agents.tokens_empty")}</p>
        {:else}
          <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
          <div
            style="overflow-x: auto;"
            role="region"
            aria-label={t("settings.agents.tokens_title")}
            tabindex="0"
          >
            <table
              style="width: 100%; border-collapse: collapse; font-size: 0.9rem;"
              data-testid="agent-tokens-table"
            >
              <thead>
                <tr style="border-bottom: 1px solid var(--nk-border); text-align: left;">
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
                {#each selectedAgent.tokens as tok (tok.token_uid)}
                  <tr
                    style="border-bottom: 1px solid var(--nk-border);"
                    data-testid={`agent-token-row-${tok.token_uid}`}
                  >
                    <td style="padding: 0.4rem;"><code>{tok.token_prefix}</code></td>
                    <td style="padding: 0.4rem;"><code>{tok.fingerprint}</code></td>
                    <td style="padding: 0.4rem;">{tok.channel}</td>
                    <td style="padding: 0.4rem;">{formatTs(tok.expires_at_ms)}</td>
                    <td style="padding: 0.4rem;">{formatTs(tok.last_used_at_ms)}</td>
                    <td style="padding: 0.4rem;" data-testid={`token-status-${tok.token_uid}`}>
                      {tokenStatusLabel(tok.status)}
                    </td>
                    <td style="padding: 0.4rem;">
                      <div class="nk-row" style="gap: 0.35rem;">
                        {#if tok.status === "active"}
                          <button
                            type="button"
                            class="nk-button"
                            disabled={busy}
                            data-testid={`token-rotate-${tok.token_uid}`}
                            onclick={() =>
                              selectedAgent && void rotateToken(selectedAgent.agent_uid, tok.token_uid)}
                          >
                            {t("settings.agents.token_rotate")}
                          </button>
                          <button
                            type="button"
                            class="nk-button nk-button-danger"
                            disabled={busy}
                            data-testid={`token-revoke-${tok.token_uid}`}
                            onclick={() =>
                              selectedAgent &&
                              void revokeSingleToken(selectedAgent.agent_uid, tok.token_uid)}
                          >
                            {t("settings.agents.token_revoke")}
                          </button>
                        {/if}
                        <button
                          type="button"
                          class="nk-button"
                          disabled={busy}
                          data-testid={`token-reissue-${tok.token_uid}`}
                          onclick={() =>
                            selectedAgent && void reissueLostToken(selectedAgent.agent_uid, tok.token_uid)}
                        >
                          {t("settings.agents.token_reissue")}
                        </button>
                      </div>
                    </td>
                  </tr>
                {/each}
              </tbody>
            </table>
          </div>
        {/if}
      </div>

      <!-- Recent Call History -->
      <div>
        <h4>{t("settings.agents.calls_title")}</h4>
        {#if selectedAgent.recent_calls.length === 0}
          <p class="nk-muted">{t("settings.agents.calls_empty")}</p>
        {:else}
          <ul class="nk-list" data-testid="agent-recent-calls">
            {#each selectedAgent.recent_calls as call (call.call_uid)}
              <li class="nk-list-item">
                <div>
                  <strong>{call.operation}</strong>
                  <span class="nk-muted">
                    · {call.channel} · {call.outcome} ({call.status_code})
                  </span>
                </div>
                <span class="nk-muted">{formatTs(call.created_at_ms)}</span>
              </li>
            {/each}
          </ul>
        {/if}
      </div>
    </section>
  {/if}

  <!-- Project Member Allowlist Policy & Pending Human Confirmations -->
  <section class="nk-card" style="margin-top: 1.25rem;" data-testid="agent-member-policy-section">
    <h3 style="margin-top: 0;">{t("settings.agents.member_policy_title")}</h3>

    <div class="nk-field" style="max-width: 24rem;">
      <label for="nk-pol-project">{t("settings.agents.policy_project_select")}</label>
      <select
        id="nk-pol-project"
        class="nk-input"
        data-testid="policy-project-select"
        bind:value={policyProjectUid}
        onchange={() => void loadProjectGovernance(policyProjectUid)}
      >
        {#each projects as p (p.project_uid)}
          <option value={p.project_uid}>{p.name}</option>
        {/each}
      </select>
    </div>

    {#if policyProjectUid}
      <form
        onsubmit={(e) => void saveMemberPolicy(e)}
        style="max-width: 38rem; margin-bottom: 1rem;"
        data-testid="member-policy-form"
      >
        <div class="nk-field" style="max-width: 24rem;">
          <label for="nk-pol-agent">{t("settings.agents.policy_agent_select")}</label>
          <select
            id="nk-pol-agent"
            class="nk-input"
            data-testid="policy-agent-select"
            bind:value={policyAgentUid}
          >
            {#each agents as a (a.agent_uid)}
              <option value={a.agent_uid}>{a.display_name}</option>
            {/each}
          </select>
        </div>

        <div class="nk-field">
          <span style="font-weight: 600; font-size: 0.92rem;">
            {t("settings.agents.policy_allowed_users")}
          </span>
          <div class="nk-row" style="gap: 0.75rem;">
            {#each activeHumans as h (h.user_uid)}
              <label class="nk-row" style="gap: 0.35rem;">
                <input
                  type="checkbox"
                  checked={policyAllowedUserUids.includes(h.user_uid)}
                  data-testid={`policy-user-check-${h.user_uid}`}
                  onchange={() => togglePolicyAllowedUser(h.user_uid)}
                />
                <span>{h.username}</span>
              </label>
            {/each}
          </div>
        </div>

        <div class="nk-field">
          <span style="font-weight: 600; font-size: 0.92rem;">
            {t("settings.agents.policy_allowed_roles")}
          </span>
          <div class="nk-row" style="gap: 1rem;">
            <label class="nk-row" style="gap: 0.35rem;">
              <input
                type="checkbox"
                data-testid="policy-role-editor"
                bind:checked={policyRoleEditor}
              />
              <span>{t("settings.agents.role_editor")}</span>
            </label>
            <label class="nk-row" style="gap: 0.35rem;">
              <input
                type="checkbox"
                data-testid="policy-role-viewer"
                bind:checked={policyRoleViewer}
              />
              <span>{t("settings.agents.role_viewer")}</span>
            </label>
          </div>
        </div>

        <div class="nk-row" style="gap: 0.75rem;">
          <div class="nk-field" style="flex: 1; min-width: 9rem;">
            <label for="nk-pol-run">{t("settings.agents.policy_max_per_run")}</label>
            <input
              id="nk-pol-run"
              class="nk-input"
              type="number"
              min="1"
              data-testid="policy-max-per-run"
              bind:value={policyMaxPerRun}
            />
          </div>
          <div class="nk-field" style="flex: 1; min-width: 9rem;">
            <label for="nk-pol-total">{t("settings.agents.policy_max_total")}</label>
            <input
              id="nk-pol-total"
              class="nk-input"
              type="number"
              min="1"
              data-testid="policy-max-total"
              bind:value={policyMaxTotal}
            />
          </div>
        </div>

        <button
          type="submit"
          class="nk-button nk-button-primary"
          disabled={busy || !policyAgentUid}
          data-testid="policy-save-btn"
        >
          {t("settings.agents.policy_save_btn")}
        </button>
      </form>

      <div style="margin-bottom: 1rem;">
        <h4>{t("settings.agents.policy_list_title")}</h4>
        {#if projectPolicies.length === 0}
          <p class="nk-muted">{t("settings.agents.policy_empty")}</p>
        {:else}
          <ul class="nk-list" data-testid="member-policies-list">
            {#each projectPolicies as pol (pol.policy_uid)}
              <li class="nk-list-item" data-testid={`member-policy-row-${pol.agent_uid}`}>
                <div>
                  <strong>{pol.agent_uid}</strong>
                  <span class="nk-muted">
                    · {pol.allowed_roles.join(", ")} · {pol.allowed_user_uids.length}
                  </span>
                </div>
              </li>
            {/each}
          </ul>
        {/if}
      </div>

      <div>
        <h4>{t("settings.agents.changes_title")}</h4>
        {#if memberChanges.length === 0}
          <p class="nk-muted">{t("settings.agents.changes_empty")}</p>
        {:else}
          <ul class="nk-list" data-testid="member-changes-list">
            {#each memberChanges as req (req.request_uid)}
              <li class="nk-list-item" data-testid={`member-change-row-${req.request_uid}`}>
                <div>
                  <strong>{changeActionLabel(req.action)}: {req.target_username}</strong>
                  <span class="nk-muted">
                    · {req.target_role} · {req.channel} ·
                    <span data-testid={`member-change-status-${req.request_uid}`}>
                      {changeStatusLabel(req.status)}
                    </span>
                  </span>
                  {#if req.reason}
                    <div class="nk-muted" style="font-size: 0.85rem;">{req.reason}</div>
                  {/if}
                </div>
                {#if req.status === "pending_confirmation"}
                  <div class="nk-row">
                    <button
                      type="button"
                      class="nk-button nk-button-primary"
                      disabled={busy}
                      data-testid={`member-change-approve-${req.request_uid}`}
                      onclick={() => void decideMemberChange(req.request_uid, true)}
                    >
                      {t("settings.agents.change_approve")}
                    </button>
                    <button
                      type="button"
                      class="nk-button nk-button-danger"
                      disabled={busy}
                      data-testid={`member-change-reject-${req.request_uid}`}
                      onclick={() => void decideMemberChange(req.request_uid, false)}
                    >
                      {t("settings.agents.change_reject")}
                    </button>
                  </div>
                {/if}
              </li>
            {/each}
          </ul>
        {/if}
      </div>
    {/if}
  </section>
</div>

<script lang="ts">
  import { onMount } from "svelte";
  import { apiRequest, type ApiError, type SessionUser } from "../api/client";
  import type { Locale } from "../i18n/index";

  type Translator = (id: string, params?: Record<string, string | number | Date>) => string;

  interface ProjectBrief {
    project_uid: string;
    name: string;
  }

  interface AgentBrief {
    agent_uid: string;
    display_name: string;
    status: string;
  }

  interface TableBrief {
    table_uid: string;
    name: string;
    fields?: Array<{ field_uid: string; name: string }>;
  }

  interface FieldBrief {
    field_uid: string;
    name: string;
  }

  interface AutomationTemplateSpec {
    key?: string;
    template_key?: string;
    name_zh: string;
    name_en: string;
    description_zh: string;
    description_en: string;
    trigger_type: string;
    action_type: string;
  }

  interface AutomationRuleRecord {
    rule_uid: string;
    project_uid: string;
    name: string;
    description: string;
    template_key?: string | null;
    enabled: boolean;
    paused_by_archive?: boolean;
    trigger_type: string;
    schedule_spec?: Record<string, unknown>;
    timezone: string;
    filter?: Record<string, unknown>;
    action_type: string;
    action_config?: Record<string, unknown>;
    executor_kind: string;
    executor_uid: string;
    approval_threshold: string;
    preauth_uid?: string | null;
    max_runs_per_day: number;
    max_trigger_depth: number;
    notify_on_failure_uid?: string | null;
    next_run_at_ms: number | null;
    last_run_at_ms: number | null;
    created_by_uid: string;
    created_at_ms: number;
    updated_at_ms: number;
  }

  interface AutomationRunRecord {
    run_uid: string;
    rule_uid: string;
    project_uid: string;
    trigger_mode: string;
    trigger_source: string;
    trigger_depth: number;
    cycle_key: string;
    target_key: string;
    dedupe_key: string;
    is_dry_run: boolean;
    status: string;
    effect_summary: string;
    created_resource_uid: string | null;
    error_message: string;
    started_at_ms: number;
    finished_at_ms: number;
  }

  const TRIGGER_TYPES = [
    "schedule",
    "task_changed",
    "record_created",
    "record_updated",
    "file_uploaded",
    "due_soon",
    "overdue",
    "webhook_inbound",
  ] as const;

  const ACTION_TYPES = [
    "create_task",
    "notify",
    "generate_report",
    "run_autofill",
    "dispatch_webhook",
    "update_record",
  ] as const;

  const TIMEZONES = ["UTC", "Asia/Shanghai", "America/New_York", "Europe/London"] as const;

  let {
    t,
    locale = "zh-CN",
    user,
  }: {
    t: Translator;
    locale?: Locale;
    user: SessionUser;
  } = $props();

  let projects = $state<ProjectBrief[]>([]);
  let humans = $state<SessionUser[]>([]);
  let agents = $state<AgentBrief[]>([]);
  let rules = $state<AutomationRuleRecord[]>([]);
  let templates = $state<AutomationTemplateSpec[]>([]);
  let projectTables = $state<TableBrief[]>([]);
  let tableFields = $state<FieldBrief[]>([]);

  // Create Rule form state
  let formProjectUid = $state("");
  let formTableUid = $state("");
  let formFieldUids = $state<string[]>([]);
  let formName = $state("");
  let formDesc = $state("");
  let formTriggerType = $state<string>("schedule");
  let formCadence = $state<"daily" | "weekly" | "monthly" | "interval_hours">("daily");
  let formHour = $state(9);
  let formMinute = $state(0);
  let formTimezone = $state<string>("UTC");
  let formActionType = $state<string>("create_task");
  let formActionTitle = $state("");
  let formExecutorKind = $state<"human" | "agent">("human");
  let formExecutorUid = $state("");
  let formApprovalThreshold = $state<"always_preview" | "preauth_low_risk" | "manual_required">(
    "always_preview",
  );
  let formMaxRuns = $state(100);
  let formMaxDepth = $state(3);

  // Per-rule UI state
  let backfillDrafts = $state<Record<string, string>>({});
  let simResult = $state<AutomationRunRecord | null>(null);
  let activeRunsRuleUid = $state<string | null>(null);
  let runsList = $state<AutomationRunRecord[]>([]);

  let busy = $state(false);
  let errorMsg = $state<string | null>(null);
  let infoMsg = $state<string | null>(null);

  const activeHumans = $derived(
    humans.filter((h) => h.status === "active" && h.account_kind === "human"),
  );
  const activeAgents = $derived(agents.filter((a) => a.status === "active"));

  $effect(() => {
    if (formExecutorKind === "human") {
      if (!activeHumans.some((h) => h.user_uid === formExecutorUid)) {
        const first = activeHumans[0];
        formExecutorUid = first ? first.user_uid : user.user_uid;
      }
    } else {
      if (!activeAgents.some((a) => a.agent_uid === formExecutorUid)) {
        const first = activeAgents[0];
        formExecutorUid = first ? first.agent_uid : "";
      }
    }
  });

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
    if (!ms) return t("settings.automations.next_run_none");
    try {
      return new Intl.DateTimeFormat(locale, {
        dateStyle: "short",
        timeStyle: "short",
      }).format(new Date(ms));
    } catch {
      return new Date(ms).toISOString();
    }
  }

  function triggerLabel(tr: string): string {
    const key = `settings.automations.trig_${tr}`;
    const v = t(key);
    return v === key ? tr : v;
  }

  function actionLabel(act: string): string {
    const key = `settings.automations.act_${act}`;
    const v = t(key);
    return v === key ? act : v;
  }

  function approvalLabel(th: string): string {
    const key = `settings.automations.appr_${th}`;
    const v = t(key);
    return v === key ? th : v;
  }

  function runStatusLabel(st: string): string {
    const key = `settings.automations.run_${st}`;
    const v = t(key);
    return v === key ? st : v;
  }

  function tplKey(tpl: AutomationTemplateSpec): string {
    return tpl.key ?? tpl.template_key ?? "";
  }

  function toggleFieldUid(fieldUid: string): void {
    if (formFieldUids.includes(fieldUid)) {
      formFieldUids = formFieldUids.filter((u) => u !== fieldUid);
    } else {
      formFieldUids = [...formFieldUids, fieldUid];
    }
  }

  async function loadProjectTables(puid: string): Promise<void> {
    formTableUid = "";
    formFieldUids = [];
    tableFields = [];
    if (!puid) {
      projectTables = [];
      return;
    }
    try {
      const res = await apiRequest<{ tables: TableBrief[] }>(
        `/api/v1/projects/${encodeURIComponent(puid)}/tables`,
      );
      projectTables = res.tables ?? [];
    } catch {
      projectTables = [];
    }
  }

  async function loadTableFields(puid: string, tuid: string): Promise<void> {
    formFieldUids = [];
    if (!puid || !tuid) {
      tableFields = [];
      return;
    }
    const existing = projectTables.find((x) => x.table_uid === tuid);
    if (existing?.fields && existing.fields.length > 0) {
      tableFields = existing.fields;
      return;
    }
    try {
      const res = await apiRequest<{ table?: { fields?: FieldBrief[] }; fields?: FieldBrief[] }>(
        `/api/v1/projects/${encodeURIComponent(puid)}/tables/${encodeURIComponent(tuid)}`,
      );
      tableFields = res.table?.fields ?? res.fields ?? [];
    } catch {
      tableFields = [];
    }
  }

  async function loadAll(): Promise<void> {
    errorMsg = null;
    try {
      const [projRes, usersRes, agentsRes, rulesRes, tplRes] = await Promise.all([
        apiRequest<{ projects: ProjectBrief[] }>("/api/v1/projects"),
        apiRequest<{ users: SessionUser[] }>("/api/v1/auth/admin/users"),
        apiRequest<{ agents: AgentBrief[] }>("/api/v1/agents/detailed"),
        apiRequest<{ rules: AutomationRuleRecord[] }>("/api/v1/automations"),
        apiRequest<{ templates: AutomationTemplateSpec[] }>("/api/v1/automations/templates").catch(
          () => ({ templates: [] as AutomationTemplateSpec[] }),
        ),
      ]);
      projects = projRes.projects;
      humans = usersRes.users;
      agents = agentsRes.agents;
      rules = rulesRes.rules ?? [];
      templates = tplRes.templates ?? [];

      const firstProj = projRes.projects[0];
      if (!formProjectUid && firstProj) {
        formProjectUid = firstProj.project_uid;
        await loadProjectTables(formProjectUid);
      }
      if (!formExecutorUid) {
        formExecutorUid = user.user_uid;
      }
      if (activeRunsRuleUid) {
        await loadRuns(activeRunsRuleUid);
      }
    } catch (e) {
      errorMsg = formatErr(e);
    }
  }

  async function loadRuns(ruleUid: string): Promise<void> {
    activeRunsRuleUid = ruleUid;
    try {
      const res = await apiRequest<{ runs: AutomationRunRecord[] }>(
        `/api/v1/automations/${encodeURIComponent(ruleUid)}/runs`,
      );
      runsList = res.runs ?? [];
    } catch (e) {
      errorMsg = formatErr(e);
    }
  }

  async function handleCreateRule(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    if (!formProjectUid || !formName.trim() || !formExecutorUid) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      const scheduleSpec =
        formTriggerType === "schedule"
          ? {
              cadence: formCadence,
              hour: Number(formHour),
              minute: Number(formMinute),
              interval_hours: formCadence === "interval_hours" ? Math.max(1, Number(formHour) || 1) : undefined,
            }
          : {};
      const actionConfig: Record<string, unknown> = {
        title: formActionTitle.trim() || formName.trim(),
        message: formActionTitle.trim() || formName.trim(),
        ...(formTableUid ? { table_uid: formTableUid } : {}),
        ...(formFieldUids.length > 0 ? { input_field_uids: formFieldUids } : {}),
      };
      const filterObj: Record<string, unknown> =
        formTableUid && formFieldUids.length > 0
          ? { table_uid: formTableUid, watched_field_uids: formFieldUids }
          : {};
      await apiRequest(`/api/v1/projects/${encodeURIComponent(formProjectUid)}/automations`, {
        method: "POST",
        csrf: true,
        body: {
          name: formName.trim(),
          description: formDesc.trim(),
          trigger_type: formTriggerType,
          schedule_spec: scheduleSpec,
          timezone: formTimezone,
          filter: filterObj,
          action_type: formActionType,
          action_config: actionConfig,
          table_uid: formTableUid || null,
          referenced_field_uids: formFieldUids,
          executor_kind: formExecutorKind,
          executor_uid: formExecutorUid,
          approval_threshold: formApprovalThreshold,
          max_runs_per_day: Number(formMaxRuns),
          max_trigger_depth: Number(formMaxDepth),
        },
      });
      formName = "";
      formDesc = "";
      formActionTitle = "";
      formFieldUids = [];
      infoMsg = t("settings.automations.created_ok");
      await loadAll();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleUseTemplate(key: string): Promise<void> {
    if (!formProjectUid || !formExecutorUid || !key) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest(
        `/api/v1/projects/${encodeURIComponent(formProjectUid)}/automations/from-template`,
        {
          method: "POST",
          csrf: true,
          body: {
            template_key: key,
            executor_kind: formExecutorKind,
            executor_uid: formExecutorUid,
            timezone: formTimezone,
            table_uid: formTableUid || null,
            referenced_field_uids: formFieldUids,
          },
        },
      );
      infoMsg = t("settings.automations.templates.created_ok");
      await loadAll();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleSimulate(ruleUid: string): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      const raw = await apiRequest<AutomationRunRecord | { run: AutomationRunRecord }>(
        `/api/v1/automations/${encodeURIComponent(ruleUid)}/simulate`,
        {
          method: "POST",
          csrf: true,
          body: { target_key: (backfillDrafts[ruleUid] ?? "").trim() || "sim-target" },
        },
      );
      simResult = "run" in raw ? raw.run : raw;
      await loadRuns(ruleUid);
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleToggle(rule: AutomationRuleRecord): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest(`/api/v1/automations/${encodeURIComponent(rule.rule_uid)}/toggle`, {
        method: "POST",
        csrf: true,
        body: { enabled: !rule.enabled },
      });
      infoMsg = t("settings.automations.toggled_ok");
      await loadAll();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleBackfill(ruleUid: string): Promise<void> {
    const targetKey = (backfillDrafts[ruleUid] ?? "").trim() || "default";
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest<{ runs: AutomationRunRecord[] }>(
        `/api/v1/automations/${encodeURIComponent(ruleUid)}/backfill`,
        {
          method: "POST",
          csrf: true,
          body: {
            target_key: targetKey,
            target_keys: [targetKey],
          },
        },
      );
      infoMsg = t("settings.automations.backfill_ok");
      await loadRuns(ruleUid);
      await loadAll();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleDelete(ruleUid: string): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest(`/api/v1/automations/${encodeURIComponent(ruleUid)}`, {
        method: "DELETE",
        csrf: true,
      });
      if (activeRunsRuleUid === ruleUid) {
        activeRunsRuleUid = null;
        runsList = [];
      }
      infoMsg = t("settings.automations.deleted_ok");
      await loadAll();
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

<div data-testid="automation-rules-panel">
  <h2>{t("settings.automations.title")}</h2>
  <p class="nk-muted" style="margin-top: 0;">{t("settings.automations.subtitle")}</p>

  {#if errorMsg}
    <div class="nk-alert-error" role="alert" data-testid="automations-error">{errorMsg}</div>
  {/if}
  {#if infoMsg}
    <div class="nk-alert-success" role="status" data-testid="automations-info">{infoMsg}</div>
  {/if}

  {#if simResult}
    <section
      class="nk-alert-success"
      role="status"
      data-testid="automation-sim-result"
    >
      <strong>{t("settings.automations.sim_title")}</strong>
      <div>
        {runStatusLabel(simResult.status)} · <code>{simResult.cycle_key}</code> ·
        <code>{simResult.target_key}</code>
        {#if simResult.effect_summary}
          · {simResult.effect_summary}
        {/if}
      </div>
    </section>
  {/if}

  <!-- Built-in Templates Gallery -->
  <section class="nk-card" data-testid="automation-templates-gallery">
    <h3 style="margin-top: 0;">{t("settings.automations.templates.title")}</h3>
    <p class="nk-muted" style="margin-top: 0;">{t("settings.automations.templates.subtitle")}</p>
    {#if templates.length === 0}
      <p class="nk-muted">{t("settings.automations.templates.empty")}</p>
    {:else}
      <div
        style="display: grid; grid-template-columns: repeat(auto-fit, minmax(16rem, 1fr)); gap: 0.75rem;"
      >
        {#each templates as tpl (tplKey(tpl))}
          {@const key = tplKey(tpl)}
          <div
            style="padding: 0.75rem; border: 1px solid var(--nk-border); border-radius: var(--nk-radius); display: flex; flex-direction: column; justify-content: space-between; gap: 0.5rem;"
            data-testid={`template-card-${key}`}
          >
            <div>
              <strong>{locale === "en" ? tpl.name_en : tpl.name_zh}</strong>
              <p class="nk-muted" style="margin: 0.3rem 0; font-size: 0.88rem;">
                {locale === "en" ? tpl.description_en : tpl.description_zh}
              </p>
              <div class="nk-muted" style="font-size: 0.82rem;">
                {triggerLabel(tpl.trigger_type)} · {actionLabel(tpl.action_type)}
              </div>
            </div>
            <div>
              <button
                type="button"
                class="nk-button nk-button-primary"
                disabled={busy || !formProjectUid || !formExecutorUid}
                data-testid={`use-template-${key}`}
                onclick={() => void handleUseTemplate(key)}
              >
                {t("settings.automations.templates.use_btn")}
              </button>
            </div>
          </div>
        {/each}
      </div>
    {/if}
  </section>

  <!-- Create Rule Form -->
  <section class="nk-card">
    <h3 style="margin-top: 0;">{t("settings.automations.create_title")}</h3>
    <form
      onsubmit={(e) => void handleCreateRule(e)}
      style="max-width: 42rem;"
      data-testid="automation-create-form"
    >
      <div class="nk-row" style="gap: 0.75rem;">
        <div class="nk-field" style="flex: 1; min-width: 12rem;">
          <label for="nk-auto-proj">{t("settings.automations.project_label")}</label>
          <select
            id="nk-auto-proj"
            class="nk-input"
            required
            data-testid="automation-project-select"
            bind:value={formProjectUid}
            onchange={() => void loadProjectTables(formProjectUid)}
          >
            {#each projects as p (p.project_uid)}
              <option value={p.project_uid}>{p.name}</option>
            {/each}
          </select>
        </div>
        <div class="nk-field" style="flex: 1; min-width: 12rem;">
          <label for="nk-auto-name">{t("settings.automations.name_label")}</label>
          <input
            id="nk-auto-name"
            class="nk-input"
            type="text"
            required
            data-testid="automation-name-input"
            bind:value={formName}
          />
        </div>
      </div>

      <div class="nk-field">
        <label for="nk-auto-desc">{t("settings.automations.desc_label")}</label>
        <input
          id="nk-auto-desc"
          class="nk-input"
          type="text"
          data-testid="automation-desc-input"
          bind:value={formDesc}
        />
      </div>

      <div class="nk-row" style="gap: 0.75rem;">
        <div class="nk-field" style="flex: 1; min-width: 12rem;">
          <label for="nk-auto-trig">{t("settings.automations.trigger_label")}</label>
          <select
            id="nk-auto-trig"
            class="nk-input"
            data-testid="automation-trigger-select"
            bind:value={formTriggerType}
          >
            {#each TRIGGER_TYPES as tr (tr)}
              <option value={tr}>{triggerLabel(tr)}</option>
            {/each}
          </select>
        </div>
        <div class="nk-field" style="flex: 1; min-width: 12rem;">
          <label for="nk-auto-tz">{t("settings.automations.timezone_label")}</label>
          <select
            id="nk-auto-tz"
            class="nk-input"
            data-testid="automation-timezone-select"
            bind:value={formTimezone}
          >
            {#each TIMEZONES as tz (tz)}
              <option value={tz}>{tz}</option>
            {/each}
          </select>
        </div>
      </div>

      {#if formTriggerType === "schedule"}
        <div class="nk-row" style="gap: 0.75rem;">
          <div class="nk-field" style="flex: 2; min-width: 10rem;">
            <label for="nk-auto-cad">{t("settings.automations.cadence_label")}</label>
            <select
              id="nk-auto-cad"
              class="nk-input"
              data-testid="automation-cadence-select"
              bind:value={formCadence}
            >
              <option value="daily">{t("settings.automations.cadence_daily")}</option>
              <option value="weekly">{t("settings.automations.cadence_weekly")}</option>
              <option value="monthly">{t("settings.automations.cadence_monthly")}</option>
              <option value="interval_hours">{t("settings.automations.cadence_interval")}</option>
            </select>
          </div>
          <div class="nk-field" style="flex: 1; min-width: 6rem;">
            <label for="nk-auto-hr">{t("settings.automations.hour_label")}</label>
            <input
              id="nk-auto-hr"
              class="nk-input"
              type="number"
              min="0"
              max="23"
              data-testid="automation-hour-input"
              bind:value={formHour}
            />
          </div>
          <div class="nk-field" style="flex: 1; min-width: 6rem;">
            <label for="nk-auto-min">{t("settings.automations.minute_label")}</label>
            <input
              id="nk-auto-min"
              class="nk-input"
              type="number"
              min="0"
              max="59"
              data-testid="automation-minute-input"
              bind:value={formMinute}
            />
          </div>
        </div>
      {/if}

      <div class="nk-row" style="gap: 0.75rem;">
        <div class="nk-field" style="flex: 1; min-width: 12rem;">
          <label for="nk-auto-act">{t("settings.automations.action_label")}</label>
          <select
            id="nk-auto-act"
            class="nk-input"
            data-testid="automation-action-select"
            bind:value={formActionType}
          >
            {#each ACTION_TYPES as act (act)}
              <option value={act}>{actionLabel(act)}</option>
            {/each}
          </select>
        </div>
        <div class="nk-field" style="flex: 1; min-width: 12rem;">
          <label for="nk-auto-act-title">{t("settings.automations.action_title_label")}</label>
          <input
            id="nk-auto-act-title"
            class="nk-input"
            type="text"
            data-testid="automation-action-title-input"
            bind:value={formActionTitle}
          />
        </div>
      </div>

      <div class="nk-row" style="gap: 0.75rem;">
        <div class="nk-field" style="flex: 1; min-width: 10rem;">
          <label for="nk-auto-ex-kind">{t("settings.automations.executor_kind_label")}</label>
          <select
            id="nk-auto-ex-kind"
            class="nk-input"
            data-testid="automation-executor-kind-select"
            bind:value={formExecutorKind}
          >
            <option value="human">{t("settings.automations.kind_human")}</option>
            <option value="agent">{t("settings.automations.kind_agent")}</option>
          </select>
        </div>
        <div class="nk-field" style="flex: 1; min-width: 12rem;">
          <label for="nk-auto-ex-uid">{t("settings.automations.executor_uid_label")}</label>
          <select
            id="nk-auto-ex-uid"
            class="nk-input"
            required
            data-testid="automation-executor-uid-select"
            bind:value={formExecutorUid}
          >
            {#if formExecutorKind === "human"}
              {#each activeHumans as h (h.user_uid)}
                <option value={h.user_uid}>{h.username}</option>
              {/each}
            {:else}
              {#each activeAgents as a (a.agent_uid)}
                <option value={a.agent_uid}>{a.display_name}</option>
              {/each}
            {/if}
          </select>
        </div>
      </div>

      <div class="nk-row" style="gap: 0.75rem;">
        <div class="nk-field" style="flex: 2; min-width: 12rem;">
          <label for="nk-auto-appr">{t("settings.automations.approval_label")}</label>
          <select
            id="nk-auto-appr"
            class="nk-input"
            data-testid="automation-approval-select"
            bind:value={formApprovalThreshold}
          >
            <option value="always_preview">{t("settings.automations.appr_always_preview")}</option>
            <option value="preauth_low_risk">{t("settings.automations.appr_preauth_low_risk")}</option>
            <option value="manual_required">{t("settings.automations.appr_manual_required")}</option>
          </select>
        </div>
        <div class="nk-field" style="flex: 1; min-width: 7rem;">
          <label for="nk-auto-quota">{t("settings.automations.quota_label")}</label>
          <input
            id="nk-auto-quota"
            class="nk-input"
            type="number"
            min="1"
            data-testid="automation-quota-input"
            bind:value={formMaxRuns}
          />
        </div>
        <div class="nk-field" style="flex: 1; min-width: 7rem;">
          <label for="nk-auto-depth">{t("settings.automations.depth_label")}</label>
          <input
            id="nk-auto-depth"
            class="nk-input"
            type="number"
            min="1"
            max="10"
            data-testid="automation-depth-input"
            bind:value={formMaxDepth}
          />
        </div>
      </div>

      <div class="nk-field">
        <label for="nk-auto-table">{t("settings.automations.table_label")}</label>
        <select
          id="nk-auto-table"
          class="nk-input"
          data-testid="automation-table-select"
          bind:value={formTableUid}
          onchange={() => void loadTableFields(formProjectUid, formTableUid)}
        >
          <option value="">{t("settings.automations.table_none")}</option>
          {#each projectTables as tbl (tbl.table_uid)}
            <option value={tbl.table_uid}>{tbl.name}</option>
          {/each}
        </select>
      </div>

      {#if formTableUid && tableFields.length > 0}
        <div class="nk-field">
          <span style="font-weight: 600; font-size: 0.92rem;">
            {t("settings.automations.fields_label")}
          </span>
          <div class="nk-row" style="gap: 0.65rem;">
            {#each tableFields as fld (fld.field_uid)}
              <label class="nk-row" style="gap: 0.35rem;">
                <input
                  type="checkbox"
                  checked={formFieldUids.includes(fld.field_uid)}
                  data-testid={`automation-field-check-${fld.field_uid}`}
                  onchange={() => toggleFieldUid(fld.field_uid)}
                />
                <span>{fld.name}</span>
              </label>
            {/each}
          </div>
        </div>
      {/if}

      <button
        type="submit"
        class="nk-button nk-button-primary"
        disabled={busy || !formProjectUid || !formExecutorUid}
        data-testid="automation-create-btn"
      >
        {t("settings.automations.create_btn")}
      </button>
    </form>
  </section>

  <!-- Rules List -->
  <section class="nk-card">
    <h3 style="margin-top: 0;">{t("settings.automations.list_title")}</h3>
    {#if rules.length === 0}
      <p class="nk-muted">{t("settings.automations.list_empty")}</p>
    {:else}
      <ul class="nk-list" data-testid="automation-rules-list">
        {#each rules as r (r.rule_uid)}
          <li
            class="nk-list-item"
            style="flex-direction: column; align-items: stretch; gap: 0.5rem;"
            data-testid={`automation-row-${r.rule_uid}`}
          >
            <div class="nk-row" style="justify-content: space-between;">
              <div>
                <strong>{r.name}</strong>
                <span class="nk-muted">
                  · {triggerLabel(r.trigger_type)} · {r.timezone} · {actionLabel(r.action_type)} ·
                  {approvalLabel(r.approval_threshold)}
                </span>
              </div>
              <span
                style={r.enabled
                  ? "display: inline-block; padding: 0.15rem 0.55rem; border-radius: 999px; font-size: 0.85em; font-weight: 600; background: var(--nk-success-bg); color: var(--nk-success); border: 1px solid #bbf7d0;"
                  : "display: inline-block; padding: 0.15rem 0.55rem; border-radius: 999px; font-size: 0.85em; font-weight: 600; background: var(--nk-surface-subtle); color: var(--nk-text-muted); border: 1px solid var(--nk-border);"}
                data-testid={`automation-status-${r.rule_uid}`}
                data-enabled={r.enabled ? "true" : "false"}
              >
                {r.enabled
                  ? t("settings.automations.status_enabled")
                  : t("settings.automations.status_disabled")}
              </span>
            </div>

            <div class="nk-muted" style="font-size: 0.88rem;">
              <span data-testid={`automation-next-run-${r.rule_uid}`}>
                {t("settings.automations.next_run_label")}: {formatTs(r.next_run_at_ms)}
              </span>
              {#if r.description}
                · {r.description}
              {/if}
            </div>

            <div class="nk-row" style="gap: 0.45rem; flex-wrap: wrap;">
              <button
                type="button"
                class="nk-button"
                disabled={busy}
                data-testid={`automation-simulate-${r.rule_uid}`}
                onclick={() => void handleSimulate(r.rule_uid)}
              >
                {t("settings.automations.simulate_btn")}
              </button>
              <button
                type="button"
                class="nk-button nk-button-primary"
                disabled={busy}
                data-testid={`automation-toggle-${r.rule_uid}`}
                onclick={() => void handleToggle(r)}
              >
                {r.enabled
                  ? t("settings.automations.pause_btn")
                  : t("settings.automations.enable_btn")}
              </button>
              <label class="nk-sr-only" for={`bf-${r.rule_uid}`}>
                {t("settings.automations.backfill_target_label")}
              </label>
              <input
                id={`bf-${r.rule_uid}`}
                class="nk-input"
                style="width: 11rem;"
                type="text"
                placeholder={t("settings.automations.backfill_target_label")}
                data-testid={`automation-backfill-target-${r.rule_uid}`}
                bind:value={backfillDrafts[r.rule_uid]}
              />
              <button
                type="button"
                class="nk-button"
                disabled={busy}
                data-testid={`automation-backfill-${r.rule_uid}`}
                onclick={() => void handleBackfill(r.rule_uid)}
              >
                {t("settings.automations.backfill_btn")}
              </button>
              <button
                type="button"
                class="nk-button"
                disabled={busy}
                data-testid={`automation-runs-btn-${r.rule_uid}`}
                onclick={() => void loadRuns(r.rule_uid)}
              >
                {t("settings.automations.runs_btn")}
              </button>
              <button
                type="button"
                class="nk-button nk-button-danger"
                disabled={busy}
                data-testid={`automation-delete-${r.rule_uid}`}
                onclick={() => void handleDelete(r.rule_uid)}
              >
                {t("settings.automations.delete_btn")}
              </button>
            </div>
          </li>
        {/each}
      </ul>
    {/if}
  </section>

  <!-- Run History Table -->
  {#if activeRunsRuleUid}
    <section class="nk-card">
      <h3 style="margin-top: 0;">
        {t("settings.automations.runs_title")} (<code>{activeRunsRuleUid}</code>)
      </h3>
      {#if runsList.length === 0}
        <p class="nk-muted">{t("settings.automations.runs_empty")}</p>
      {:else}
        <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
        <div
          style="overflow-x: auto;"
          role="region"
          aria-label={t("settings.automations.runs_title")}
          tabindex="0"
        >
          <table
            style="width: 100%; border-collapse: collapse; font-size: 0.88rem;"
            data-testid="automation-runs-table"
          >
            <thead>
              <tr style="border-bottom: 1px solid var(--nk-border); text-align: left;">
                <th scope="col" style="padding: 0.4rem;">{t("settings.automations.col_run_uid")}</th>
                <th scope="col" style="padding: 0.4rem;">{t("settings.automations.col_mode")}</th>
                <th scope="col" style="padding: 0.4rem;">{t("settings.automations.col_cycle")}</th>
                <th scope="col" style="padding: 0.4rem;">{t("settings.automations.col_target")}</th>
                <th scope="col" style="padding: 0.4rem;">{t("settings.automations.col_status")}</th>
                <th scope="col" style="padding: 0.4rem;">{t("settings.automations.col_effect")}</th>
                <th scope="col" style="padding: 0.4rem;">{t("settings.automations.col_time")}</th>
              </tr>
            </thead>
            <tbody>
              {#each runsList as run (run.run_uid)}
                <tr
                  style="border-bottom: 1px solid var(--nk-border);"
                  data-testid={`automation-run-row-${run.run_uid}`}
                  data-run-status={run.status}
                >
                  <td style="padding: 0.4rem;"><code>{run.run_uid}</code></td>
                  <td style="padding: 0.4rem;">{run.trigger_mode}</td>
                  <td style="padding: 0.4rem;"><code>{run.cycle_key}</code></td>
                  <td style="padding: 0.4rem;"><code>{run.target_key}</code></td>
                  <td style="padding: 0.4rem;">{runStatusLabel(run.status)}</td>
                  <td style="padding: 0.4rem;">
                    {run.effect_summary}
                    {#if run.error_message}
                      · {run.error_message}
                    {/if}
                  </td>
                  <td style="padding: 0.4rem;">{formatTs(run.started_at_ms)}</td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      {/if}
    </section>
  {/if}
</div>

<script lang="ts">
  import { onMount, tick, type Component } from "svelte";
  import { apiRequest, type ApiError, type SessionUser } from "../api/client";
  import type { Locale } from "../i18n/index";
  import Icon, { type IconName } from "../ui/Icon.svelte";
  import { liquidGlass, spotlight } from "../ui/liquidGlass";
  import ViewStateBanner from "../ui/ViewStateBanner.svelte";
  import { resolveListState } from "../ui/requestGuard";

  type Translator = (id: string, params?: Record<string, string | number | Date>) => string;

  export interface ProjectItem {
    project_uid: string;
    name: string;
    description: string;
    icon: string;
    color: string;
    visibility: string;
    status: string;
    owner_username: string | null;
    group_name: string;
    start_date: string | null;
    end_date: string | null;
    timezone: string;
    health_status: string;
    manual_progress: number | null;
    manual_progress_note: string;
    created_at_ms: number;
    updated_at_ms: number;
    archived_at_ms: number | null;
    my_role: string;
    starred: boolean;
    sort_order: number;
    last_visited_at_ms: number | null;
    total_top_tasks: number;
    done_top_tasks: number;
    open_task_count: number;
    completion_percent: number | null;
  }

  export interface ProjectMember {
    subject_uid: string;
    subject_kind: string;
    display_name: string;
    role: string;
    granted_actions: string;
  }

  let {
    t,
    locale,
    user,
    filterKeyword = $bindable(""),
    isOffline,
    onOpenProject,
  }: {
    t: Translator;
    locale?: Locale;
    user: SessionUser;
    filterKeyword?: string;
    isOffline: boolean;
    onOpenProject: (projectUid: string) => void;
  } = $props();

  const activeLocale = $derived<Locale>(
    locale ?? (typeof document !== "undefined" && document.documentElement.lang === "en" ? "en" : "zh-CN"),
  );
  const isEn = $derived(activeLocale === "en");

  let projects = $state<ProjectItem[]>([]);
  let loading = $state(true);
  let loadError = $state(false);
  let busy = $state(false);
  let errorMsg = $state<string | null>(null);
  let infoMsg = $state<string | null>(null);

  let selectedGroup = $state("");
  let showArchived = $state(false);
  let viewMode = $state<"cards" | "list">("cards");

  // Option B: Liquid Glass Create Project Modal
  let createModalOpen = $state(false);
  let createTab = $state<"blank" | "template">("blank");
  let createTriggerEl = $state<HTMLButtonElement | null>(null);
  let blankNameInputEl = $state<HTMLInputElement | null>(null);
  let templateNameInputEl = $state<HTMLInputElement | null>(null);

  // AI Planner Modal
  let aiPlannerOpen = $state(false);
  let AiPlannerComp = $state<Component<any> | null>(null);
  let aiTriggerEl = $state<HTMLButtonElement | null>(null);

  // Create form
  let name = $state("");
  let description = $state("");
  let color = $state("#38bdf8");
  let timezone = $state("Asia/Shanghai");
  let groupName = $state("");
  let selectedTemplateKey = $state("asset_management");
  let templateProjectName = $state("");
  let homeTemplates = $state<Array<{ template_uid: string; name: string }>>([]);
  let selectedHomeTemplateUid = $state("");

  const PRESET_COLORS = [
    "#38bdf8",
    "#2dd4bf",
    "#818cf8",
    "#6366f1",
    "#ec4899",
    "#f43f5e",
    "#f59e0b",
    "#10b981",
  ] as const;

  const BUILTIN_TEMPLATE_KEYS = [
    "asset_management",
    "software_dev",
    "web_ops",
    "finance_records",
    "knowledge_base",
    "personal_todo",
  ] as const;

  const TEMPLATE_ICONS: Record<(typeof BUILTIN_TEMPLATE_KEYS)[number], IconName> = {
    asset_management: "layers",
    software_dev: "code",
    web_ops: "globe",
    finance_records: "wallet",
    knowledge_base: "book",
    personal_todo: "check-square",
  };

  async function openCreateModal(tab: "blank" | "template" = "blank"): Promise<void> {
    if (!canCreate) return;
    createTab = tab;
    errorMsg = null;
    createModalOpen = true;
    await tick();
    if (tab === "blank") {
      blankNameInputEl?.focus();
    } else {
      templateNameInputEl?.focus();
    }
  }

  async function closeCreateModal(restoreFocus = true): Promise<void> {
    createModalOpen = false;
    if (restoreFocus) {
      await tick();
      createTriggerEl?.focus();
    }
  }

  function switchCreateTab(tab: "blank" | "template"): void {
    createTab = tab;
    errorMsg = null;
  }

  function toggleAiPlanner(): void {
    aiPlannerOpen = !aiPlannerOpen;
    if (aiPlannerOpen && !AiPlannerComp) {
      void import("../ai/AiProjectPlannerModal.svelte")
        .then((m) => {
          AiPlannerComp = m.default;
        })
        .catch(() => {});
    }
  }

  async function closeAiPlanner(): Promise<void> {
    aiPlannerOpen = false;
    await tick();
    aiTriggerEl?.focus();
  }

  function handleWindowKeydown(ev: KeyboardEvent): void {
    if (ev.key !== "Escape") return;
    if (createModalOpen) {
      ev.preventDefault();
      void closeCreateModal(true);
    } else if (aiPlannerOpen) {
      ev.preventDefault();
      void closeAiPlanner();
    } else if (managingProjectUid) {
      ev.preventDefault();
      managingProjectUid = null;
    }
  }

  async function loadHomeTemplates(): Promise<void> {
    try {
      const res = await apiRequest<{ templates?: Array<{ template_uid: string; name: string }> }>(
        "/api/v1/home-templates",
      );
      homeTemplates = res.templates ?? [];
    } catch {
      homeTemplates = [];
    }
  }

  async function createFromTemplate(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    const pname = templateProjectName.trim();
    if (!pname) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      const res = await apiRequest<{ project_uid: string; name: string }>(
        "/api/v1/projects/from-template",
        {
          method: "POST",
          csrf: true,
          body: {
            template_key: selectedTemplateKey,
            name: pname,
            home_template_uid: selectedHomeTemplateUid || null,
            locale: activeLocale,
          },
        },
      );
      infoMsg = t("projects.create.created", { name: res.name });
      templateProjectName = "";
      await closeCreateModal(false);
      await loadProjects();
      onOpenProject(res.project_uid);
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  // Selected project for member/agent role management
  let managingProjectUid = $state<string | null>(null);
  let projectMembers = $state<ProjectMember[]>([]);
  let memberUidInput = $state("");
  let memberRoleInput = $state<"project_admin" | "editor" | "viewer">("editor");

  const canCreate = $derived(user.team_role === "root_admin" || user.can_create_project);

  const availableGroups = $derived.by(() => {
    const set = new Set<string>();
    for (const p of projects) {
      if (p.group_name.trim()) set.add(p.group_name.trim());
    }
    return [...set].sort();
  });

  const filteredProjects = $derived.by(() => {
    const q = filterKeyword.trim().toLowerCase();
    return projects.filter((p) => {
      if (selectedGroup && p.group_name.trim() !== selectedGroup) return false;
      if (!q) return true;
      return (
        p.name.toLowerCase().includes(q) ||
        p.description.toLowerCase().includes(q) ||
        p.group_name.toLowerCase().includes(q)
      );
    });
  });

  const starredProjects = $derived(filteredProjects.filter((p) => p.starred));
  const recentProjects = $derived.by(() =>
    projects
      .filter((p) => p.last_visited_at_ms !== null)
      .sort((a, b) => (b.last_visited_at_ms ?? 0) - (a.last_visited_at_ms ?? 0))
      .slice(0, 5),
  );

  // Real-data KPI counts (zero fake numbers)
  const starredCount = $derived(projects.filter((p) => p.starred).length);
  const totalOpenTasks = $derived(
    projects.reduce((acc, p) => acc + (Number.isFinite(p.open_task_count) ? p.open_task_count : 0), 0),
  );

  const managingProjectName = $derived(
    managingProjectUid
      ? (projects.find((p) => p.project_uid === managingProjectUid)?.name ?? managingProjectUid)
      : "",
  );

  const listState = $derived(
    resolveListState({
      loading,
      offline: isOffline,
      error: loadError,
      totalCount: projects.length,
      filteredCount: filteredProjects.length,
      hasFilter: filterKeyword.trim().length > 0 || selectedGroup.length > 0,
    }),
  );

  function formatErr(err: unknown): string {
    if (err && typeof err === "object" && "message_id" in err) {
      return t((err as ApiError).message_id);
    }
    return t("system.error.internal");
  }

  async function loadProjects(): Promise<void> {
    loading = true;
    loadError = false;
    try {
      const q = showArchived ? "?include_archived=true" : "";
      const res = await apiRequest<{ projects: ProjectItem[] }>(`/api/v1/projects${q}`);
      projects = res.projects;
    } catch {
      loadError = true;
    } finally {
      loading = false;
    }
  }

  async function toggleStar(proj: ProjectItem): Promise<void> {
    busy = true;
    try {
      await apiRequest(`/api/v1/projects/${encodeURIComponent(proj.project_uid)}/personal`, {
        method: "POST",
        csrf: true,
        body: { starred: !proj.starred },
      });
      await loadProjects();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function moveProject(index: number, delta: -1 | 1): Promise<void> {
    const targetIdx = index + delta;
    if (targetIdx < 0 || targetIdx >= projects.length) return;
    const copy = [...projects];
    const [moved] = copy.splice(index, 1);
    if (!moved) return;
    copy.splice(targetIdx, 0, moved);
    busy = true;
    try {
      for (let i = 0; i < copy.length; i++) {
        const item = copy[i];
        if (!item) continue;
        await apiRequest(`/api/v1/projects/${encodeURIComponent(item.project_uid)}/personal`, {
          method: "POST",
          csrf: true,
          body: { sort_order: i + 1 },
        });
      }
      await loadProjects();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleOpen(projectUid: string): Promise<void> {
    try {
      await apiRequest(`/api/v1/projects/${encodeURIComponent(projectUid)}/personal`, {
        method: "POST",
        csrf: true,
        body: { record_visit: true },
      });
    } catch {
      // non-fatal
    }
    onOpenProject(projectUid);
  }

  function setMode(mode: "cards" | "list"): void {
    viewMode = mode;
    try {
      window.localStorage.setItem(`nookrel.projects.viewMode.${user.user_uid}`, mode);
    } catch {
      // ignore storage errors
    }
  }

  async function createProject(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      const res = await apiRequest<{ project: ProjectItem }>("/api/v1/projects", {
        method: "POST",
        csrf: true,
        body: {
          name,
          description,
          color,
          timezone,
          group_name: groupName,
        },
      });
      infoMsg = t("projects.create.created", { name: res.project.name });
      name = "";
      description = "";
      groupName = "";
      await closeCreateModal(true);
      await loadProjects();
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function openMembers(projectUid: string): Promise<void> {
    managingProjectUid = projectUid;
    errorMsg = null;
    try {
      const res = await apiRequest<{ members: ProjectMember[] }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/members`,
      );
      projectMembers = res.members;
    } catch (e) {
      errorMsg = formatErr(e);
    }
  }

  async function saveMember(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    if (!managingProjectUid) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest(`/api/v1/projects/${encodeURIComponent(managingProjectUid)}/members`, {
        method: "POST",
        csrf: true,
        body: {
          subject_uid: memberUidInput.trim(),
          subject_kind: "human",
          role: memberRoleInput,
        },
      });
      memberUidInput = "";
      infoMsg = t("projects.members.saved");
      await openMembers(managingProjectUid);
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function removeMember(subjectUid: string): Promise<void> {
    if (!managingProjectUid) return;
    busy = true;
    errorMsg = null;
    try {
      await apiRequest(`/api/v1/projects/${encodeURIComponent(managingProjectUid)}/members/remove`, {
        method: "POST",
        csrf: true,
        body: { subject_uid: subjectUid },
      });
      await openMembers(managingProjectUid);
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  function safeProgressPercent(val: number | null): number {
    if (val === null || !Number.isFinite(val)) return 0;
    return Math.max(0, Math.min(100, Math.round(val)));
  }

  onMount(() => {
    try {
      const saved = window.localStorage.getItem(`nookrel.projects.viewMode.${user.user_uid}`);
      if (saved === "list" || saved === "cards") viewMode = saved;
    } catch {
      // ignore
    }
    void loadProjects();
    void loadHomeTemplates();
  });
</script>

<svelte:window onkeydown={handleWindowKeydown} />

<div class="nk-projects-page" data-testid="projects-view">
  <!-- a) Hero Glass Header -->
  <header class="nk-projects-hero liquid-glass nk-spotlight nk-materialize" use:liquidGlass use:spotlight>
    <div class="nk-hero-main">
      <div class="nk-hero-title-wrap">
        <div class="nk-hero-icon-medallion" aria-hidden="true">
          <Icon name="projects" size={22} strokeWidth={1.85} />
        </div>
        <div class="nk-hero-text">
          <div class="nk-hero-heading-row">
            <h1 class="nk-hero-title">{t("app.page.projects_title")}</h1>
            <span class="nk-hero-count liquid-glass-chip" data-testid="projects-count">
              {t("common.items.count", { count: projects.length })}
            </span>
          </div>
          <!-- 3 real-data KPI glass chips -->
          <div class="nk-hero-kpis">
            <span class="nk-kpi-chip liquid-glass-chip">
              <Icon name="folder" size={13} />
              <span class="nk-kpi-value">{projects.length}</span>
              <span class="nk-kpi-label">{t("projects.view.all_title")}</span>
            </span>
            <span class="nk-kpi-chip liquid-glass-chip">
              <Icon name="star" size={13} filled={starredCount > 0} class={starredCount > 0 ? "nk-star-amber" : ""} />
              <span class="nk-kpi-value">{starredCount}</span>
              <span class="nk-kpi-label">{t("projects.view.starred_title")}</span>
            </span>
            <span class="nk-kpi-chip liquid-glass-chip">
              <Icon name="check-square" size={13} />
              <span class="nk-kpi-value">{totalOpenTasks}</span>
              <span class="nk-kpi-label">{t("progress.metric.open")}</span>
            </span>
          </div>
        </div>
      </div>

      <div class="nk-hero-actions" role="group" aria-label={t("app.page.projects_title")}>
        {#if canCreate}
          <button
            type="button"
            class="nk-button liquid-glass-primary nk-hero-btn"
            bind:this={createTriggerEl}
            aria-haspopup="dialog"
            aria-expanded={createModalOpen}
            data-testid="open-create-project-modal"
            onclick={() => void openCreateModal("blank")}
          >
            <Icon name="plus" size={16} strokeWidth={2.2} />
            <span>{t("projects.create.open_modal")}</span>
          </button>
          <button
            type="button"
            class="nk-button liquid-glass-ai nk-hero-btn"
            bind:this={aiTriggerEl}
            aria-expanded={aiPlannerOpen}
            data-testid="open-ai-planner-btn"
            onclick={toggleAiPlanner}
          >
            <Icon name="sparkles" size={16} />
            <span>{t("ai.planning.open_btn")}</span>
          </button>
        {:else}
          <span class="nk-muted nk-no-perm-hint">{t("projects.create.no_permission")}</span>
        {/if}
      </div>
    </div>
  </header>

  <!-- b) Unified Glass Filter Toolbar -->
  <section class="nk-projects-toolbar liquid-glass nk-materialize" use:liquidGlass aria-label={t("app.page.filter_label")}>
    <div class="nk-toolbar-search">
      <label class="nk-sr-only" for="nk-proj-filter">{t("app.page.filter_label")}</label>
      <span class="nk-input-icon" aria-hidden="true">
        <Icon name="search" size={16} />
      </span>
      <input
        id="nk-proj-filter"
        class="nk-input nk-toolbar-input"
        type="text"
        placeholder={t("app.page.filter_label")}
        data-testid="section-filter-input"
        bind:value={filterKeyword}
      />
    </div>

    <div class="nk-toolbar-controls">
      <div class="nk-toolbar-select-wrap">
        <label class="nk-sr-only" for="nk-proj-group-filter">{t("projects.view.group_label")}</label>
        <span class="nk-input-icon" aria-hidden="true">
          <Icon name="filter" size={15} />
        </span>
        <select
          id="nk-proj-group-filter"
          class="nk-input nk-toolbar-select"
          data-testid="group-filter-select"
          bind:value={selectedGroup}
        >
          <option value="">{t("projects.view.group_all")}</option>
          {#each availableGroups as g (g)}
            <option value={g}>{g}</option>
          {/each}
        </select>
      </div>

      <label class="nk-archive-pill liquid-glass-chip" class:is-active={showArchived}>
        <input
          type="checkbox"
          class="nk-archive-checkbox"
          data-testid="toggle-show-archived"
          bind:checked={showArchived}
          onchange={() => void loadProjects()}
        />
        <Icon name="archive" size={14} />
        <span>{t("project.lifecycle.show_archived")}</span>
      </label>

      <!-- iOS 26 Sliding Segmented Control -->
      <div
        class="nk-segmented nk-view-segmented"
        role="group"
        aria-label={isEn ? "View mode" : "视图切换"}
      >
        <span
          class="nk-segmented-thumb"
          style={`transform: translateX(${viewMode === "list" ? "100%" : "0%"});`}
          aria-hidden="true"
        ></span>
        <button
          type="button"
          class="nk-seg-btn"
          aria-pressed={viewMode === "cards"}
          data-testid="view-mode-cards"
          onclick={() => setMode("cards")}
        >
          <Icon name="grid" size={14} />
          <span>{t("projects.view.mode_cards")}</span>
        </button>
        <button
          type="button"
          class="nk-seg-btn"
          aria-pressed={viewMode === "list"}
          data-testid="view-mode-list"
          onclick={() => setMode("list")}
        >
          <Icon name="list" size={14} />
          <span>{t("projects.view.mode_list")}</span>
        </button>
      </div>
    </div>
  </section>

  <!-- Inline Alerts (visible outside modal, e.g. after creation) -->
  {#if errorMsg && !createModalOpen}
    <div class="nk-alert-error nk-materialize" role="alert">{errorMsg}</div>
  {/if}
  {#if infoMsg}
    <div class="nk-alert-success nk-materialize" role="status" data-testid="projects-info">{infoMsg}</div>
  {/if}

  <!-- c) Starred & Recent Sections -->
  {#if starredProjects.length > 0 || recentProjects.length > 0}
    <div class="nk-quick-strips">
      {#if starredProjects.length > 0}
        <section class="nk-strip-section" data-testid="starred-projects-section">
          <h2 class="nk-section-label">
            <Icon name="star" size={14} filled class="nk-star-amber" />
            <span>{t("projects.view.starred_title")}</span>
          </h2>
          <ul class="nk-pill-list">
            {#each starredProjects as sp (sp.project_uid)}
              <li>
                <button
                  type="button"
                  class="nk-quick-pill liquid-glass-chip liquid-glass--hover"
                  onclick={() => void handleOpen(sp.project_uid)}
                >
                  <span class="nk-dot" style={`background:${sp.color};`} aria-hidden="true"></span>
                  <span class="nk-quick-pill-name">{sp.name}</span>
                  <Icon name="chevron-right" size={13} />
                </button>
              </li>
            {/each}
          </ul>
        </section>
      {/if}

      {#if recentProjects.length > 0}
        <section class="nk-strip-section" data-testid="recent-projects-section">
          <h2 class="nk-section-label">
            <Icon name="clock" size={14} />
            <span>{t("projects.view.recent_title")}</span>
          </h2>
          <div class="nk-pill-list">
            {#each recentProjects as rp (rp.project_uid)}
              <button
                type="button"
                class="nk-quick-pill liquid-glass-chip liquid-glass--hover"
                onclick={() => void handleOpen(rp.project_uid)}
              >
                <span class="nk-dot" style={`background:${rp.color};`} aria-hidden="true"></span>
                <span class="nk-quick-pill-name">{rp.name}</span>
              </button>
            {/each}
          </div>
        </section>
      {/if}
    </div>
  {/if}

  <!-- d) Project Grid / List -->
  <section class="nk-projects-catalog" aria-label={t("projects.view.all_title")}>
    <div class="nk-catalog-header">
      <h2 class="nk-section-label">
        <Icon name="projects" size={15} />
        <span>{t("projects.view.all_title")}</span>
      </h2>
    </div>

    {#if listState === "empty"}
      <div class="nk-empty-glass liquid-glass nk-spotlight nk-materialize" use:liquidGlass use:spotlight data-testid="view-state-empty" role="status">
        <div class="nk-empty-orb" aria-hidden="true">
          <Icon name="projects" size={32} strokeWidth={1.6} />
        </div>
        <p class="nk-empty-title">{t("ui.state.empty")}</p>
        {#if canCreate}
          <div class="nk-empty-actions">
            <button
              type="button"
              class="nk-button liquid-glass-primary nk-hero-btn"
              onclick={() => void openCreateModal("blank")}
            >
              <Icon name="plus" size={16} strokeWidth={2.2} />
              <span>{t("projects.create.open_modal")}</span>
            </button>
            <button
              type="button"
              class="nk-button liquid-glass-ai nk-hero-btn"
              onclick={toggleAiPlanner}
            >
              <Icon name="sparkles" size={16} />
              <span>{t("ai.planning.open_btn")}</span>
            </button>
          </div>
        {/if}
      </div>
    {:else if listState !== "ready"}
      <ViewStateBanner {t} state={listState} onRetry={() => void loadProjects()} />
    {:else}
      <ul
        class={`nk-project-grid ${viewMode === "list" ? "is-list" : "is-cards"}`}
        data-testid="project-list"
        data-view-mode={viewMode}
      >
        {#each filteredProjects as proj, idx (proj.project_uid)}
          {@const pct = safeProgressPercent(proj.completion_percent)}
          <li
            class="nk-project-card liquid-glass liquid-glass--hover nk-spotlight nk-stagger"
            style={`--stagger-i:${Math.min(idx, 12)};--proj-color:${proj.color};`}
            use:liquidGlass
            use:spotlight
            data-testid={`project-card-${proj.project_uid}`}
          >
            <div class="nk-card-body">
              <div class="nk-card-top">
                <div class="nk-card-title-group">
                  <span class="nk-card-orb" style={`--orb:${proj.color};`} aria-hidden="true">
                    <Icon name="folder" size={16} />
                  </span>
                  <div class="nk-card-headings">
                    <h3 class="nk-card-title">{proj.name}</h3>
                    <div class="nk-card-meta">
                      <span class="nk-meta-chip liquid-glass-chip">{t("projects.list.private_badge")}</span>
                      {#if proj.group_name}
                        <span class="nk-meta-chip liquid-glass-chip">{proj.group_name}</span>
                      {/if}
                      {#if proj.owner_username}
                        <span class="nk-meta-owner">
                          <Icon name="user" size={12} />
                          {proj.owner_username}
                        </span>
                      {/if}
                      {#if proj.archived_at_ms !== null}
                        <span class="nk-meta-chip liquid-glass-chip nk-chip-archived">
                          {t("projects.list.archived_badge")}
                        </span>
                      {/if}
                    </div>
                  </div>
                </div>

                <button
                  type="button"
                  class="nk-icon-btn nk-star-btn"
                  class:is-starred={proj.starred}
                  aria-pressed={proj.starred}
                  aria-label={proj.starred ? t("projects.view.unstar") : t("projects.view.star")}
                  title={proj.starred ? t("projects.view.unstar") : t("projects.view.star")}
                  disabled={busy}
                  data-testid={`star-${proj.project_uid}`}
                  onclick={() => void toggleStar(proj)}
                >
                  <Icon name="star" size={17} filled={proj.starred} />
                </button>
              </div>

              {#if proj.description}
                <p class="nk-card-desc">{proj.description}</p>
              {/if}

              <div class="nk-card-progress" data-testid={`card-progress-${proj.project_uid}`}>
                <div class="nk-progress-stats">
                  <span class="nk-stat-open">
                    {t("progress.metric.open")}: <strong>{proj.open_task_count}</strong>
                  </span>
                  <span class="nk-stat-pct">
                    {proj.completion_percent === null
                      ? t("progress.metric.no_tasks")
                      : `${t("progress.metric.completion")}: ${proj.completion_percent}%`}
                  </span>
                </div>
                <div class="nk-progress-track" aria-hidden="true">
                  <div
                    class="nk-progress-fill"
                    style={`transform: scaleX(${proj.completion_percent === null ? 0 : pct / 100});`}
                  ></div>
                </div>
              </div>
            </div>

            <div class="nk-card-footer">
              <div class="nk-card-secondary-actions">
                {#if !filterKeyword.trim() && !selectedGroup}
                  <button
                    type="button"
                    class="nk-icon-btn"
                    disabled={busy || idx === 0}
                    aria-label={t("projects.view.move_up")}
                    title={t("projects.view.move_up")}
                    data-testid={`move-up-${proj.project_uid}`}
                    onclick={() => void moveProject(idx, -1)}
                  >
                    <Icon name="arrow-up" size={14} />
                  </button>
                  <button
                    type="button"
                    class="nk-icon-btn"
                    disabled={busy || idx === projects.length - 1}
                    aria-label={t("projects.view.move_down")}
                    title={t("projects.view.move_down")}
                    data-testid={`move-down-${proj.project_uid}`}
                    onclick={() => void moveProject(idx, 1)}
                  >
                    <Icon name="arrow-down" size={14} />
                  </button>
                {/if}
                {#if proj.my_role === "project_admin"}
                  <button
                    type="button"
                    class="nk-icon-btn nk-members-icon-btn"
                    aria-label={t("projects.members.title")}
                    title={t("projects.members.title")}
                    onclick={() => void openMembers(proj.project_uid)}
                  >
                    <Icon name="shield" size={14} />
                  </button>
                {/if}
              </div>

              <button
                type="button"
                class="nk-button liquid-glass-primary nk-card-open-btn"
                onclick={() => void handleOpen(proj.project_uid)}
              >
                <span>{t("projects.list.open_btn")}</span>
                <Icon name="chevron-right" size={14} />
              </button>
            </div>
          </li>
        {/each}
      </ul>
    {/if}
  </section>
</div>

<!-- AI Project Planner Modal Overlay -->
{#if aiPlannerOpen && canCreate}
  <div
    class="liquid-glass-scrim nk-modal-scrim"
    role="presentation"
    onclick={(ev) => {
      if (ev.target === ev.currentTarget) void closeAiPlanner();
    }}
  >
    <div class="nk-modal-frame nk-modal-frame--wide">
      {#if AiPlannerComp}
        <AiPlannerComp
          {t}
          locale={activeLocale}
          userUid={user.user_uid}
          onClose={() => void closeAiPlanner()}
          onCreated={(puid: string) => {
            aiPlannerOpen = false;
            void loadProjects();
            onOpenProject(puid);
          }}
        />
      {:else}
        <section
          class="liquid-glass liquid-glass--modal nk-materialize nk-loading-modal"
          use:liquidGlass
          data-testid="ai-project-planner-modal"
        >
          <span class="nk-pulse-dot" aria-hidden="true"></span>
          <p class="nk-muted" style="margin: 0;">{t("system.status.loading")}</p>
        </section>
      {/if}
    </div>
  </div>
{/if}

<!-- e) Member Management Modal -->
{#if managingProjectUid}
  <div
    class="liquid-glass-scrim nk-modal-scrim"
    role="presentation"
    onclick={(ev) => {
      if (ev.target === ev.currentTarget) managingProjectUid = null;
    }}
  >
    <div
      class="liquid-glass liquid-glass--modal nk-materialize nk-members-modal"
      use:liquidGlass
      role="dialog"
      aria-modal="true"
      aria-labelledby="nk-members-modal-title"
      data-testid="project-members-panel"
    >
      <div class="nk-modal-header">
        <div class="nk-modal-title-row">
          <div class="nk-modal-icon" aria-hidden="true">
            <Icon name="shield" size={18} />
          </div>
          <div>
            <h2 id="nk-members-modal-title" class="nk-modal-title">{t("projects.members.title")}</h2>
            <p class="nk-muted nk-modal-sub">{managingProjectName}</p>
          </div>
        </div>
        <button
          type="button"
          class="nk-icon-btn nk-modal-close"
          aria-label={t("app.tools.close")}
          title={t("app.tools.close")}
          onclick={() => (managingProjectUid = null)}
        >
          <Icon name="close" size={16} />
        </button>
      </div>

      <ul class="nk-members-list">
        {#each projectMembers as m (m.subject_uid)}
          <li class="nk-member-row">
            <div class="nk-member-info">
              <span class="nk-member-name">{m.display_name}</span>
              <span class="nk-meta-chip liquid-glass-chip">{m.subject_kind}</span>
              <span class="nk-meta-chip liquid-glass-chip">{m.role}</span>
            </div>
            <button
              type="button"
              class="nk-button nk-card-btn-ghost"
              disabled={busy}
              onclick={() => void removeMember(m.subject_uid)}
            >
              {t("projects.members.remove")}
            </button>
          </li>
        {/each}
      </ul>

      <form onsubmit={(e) => void saveMember(e)} class="nk-member-form">
        <input
          class="nk-input"
          aria-label={t("projects.members.add_human")}
          placeholder={t("projects.members.add_human")}
          bind:value={memberUidInput}
          required
        />
        <select class="nk-input nk-member-role" aria-label={t("projects.members.role")} bind:value={memberRoleInput}>
          <option value="project_admin">{t("projects.members.role_admin")}</option>
          <option value="editor">{t("projects.members.role_editor")}</option>
          <option value="viewer">{t("projects.members.role_viewer")}</option>
        </select>
        <button type="submit" class="nk-button liquid-glass-primary" disabled={busy}>
          {t("projects.members.add_submit")}
        </button>
      </form>
    </div>
  </div>
{/if}

<!-- f) Option B: Liquid Glass Create Project Modal Dialog -->
{#if createModalOpen && canCreate}
  <div
    class="liquid-glass-scrim nk-modal-scrim"
    role="presentation"
    onclick={(ev) => {
      if (ev.target === ev.currentTarget) void closeCreateModal(true);
    }}
  >
    <div
      class="liquid-glass liquid-glass--modal nk-materialize nk-create-modal"
      use:liquidGlass
      role="dialog"
      aria-modal="true"
      aria-labelledby="nk-create-modal-title"
      data-testid="create-project-modal"
    >
      <div class="nk-modal-header">
        <div class="nk-modal-title-row">
          <div class="nk-modal-icon nk-modal-icon--brand" aria-hidden="true">
            <Icon name={createTab === "blank" ? "plus" : "layers"} size={18} strokeWidth={2} />
          </div>
          <div>
            <h2 id="nk-create-modal-title" class="nk-modal-title">
              {createTab === "blank" ? t("projects.create.title") : t("projects.template.title")}
            </h2>
          </div>
        </div>
        <button
          type="button"
          class="nk-icon-btn nk-modal-close"
          aria-label={t("app.tools.close")}
          title={t("app.tools.close")}
          data-testid="close-create-project-modal"
          onclick={() => void closeCreateModal(true)}
        >
          <Icon name="close" size={16} />
        </button>
      </div>

      <!-- Segmented Tab Switcher -->
      <div
        class="nk-segmented nk-modal-segmented"
        role="tablist"
        aria-label={isEn ? "Create project mode" : "创建方式"}
      >
        <span
          class="nk-segmented-thumb"
          style={`transform: translateX(${createTab === "template" ? "100%" : "0%"});`}
          aria-hidden="true"
        ></span>
        <button
          type="button"
          role="tab"
          class="nk-seg-btn"
          aria-selected={createTab === "blank"}
          data-testid="create-tab-blank"
          onclick={() => switchCreateTab("blank")}
        >
          <Icon name="plus" size={14} />
          <span>{t("projects.create.tab_blank")}</span>
        </button>
        <button
          type="button"
          role="tab"
          class="nk-seg-btn"
          aria-selected={createTab === "template"}
          data-testid="create-tab-template"
          onclick={() => switchCreateTab("template")}
        >
          <Icon name="layers" size={14} />
          <span>{t("projects.create.tab_template")}</span>
        </button>
      </div>

      {#if errorMsg}
        <div class="nk-alert-error" role="alert">{errorMsg}</div>
      {/if}

      {#if createTab === "blank"}
        <section data-testid="create-project-section" class="nk-modal-tabpanel">
          <form onsubmit={(e) => void createProject(e)} class="nk-modal-form">
            <div class="nk-field">
              <label for="nk-new-proj-name">{t("projects.create.name")}</label>
              <input
                id="nk-new-proj-name"
                class="nk-input"
                type="text"
                data-testid="new-project-name"
                bind:this={blankNameInputEl}
                bind:value={name}
                required
              />
            </div>

            <div class="nk-field">
              <label for="nk-new-proj-desc">{t("projects.create.description")}</label>
              <input
                id="nk-new-proj-desc"
                class="nk-input"
                type="text"
                bind:value={description}
              />
            </div>

            <div class="nk-form-two-col">
              <div class="nk-field">
                <label for="nk-new-proj-group">{t("projects.create.group")}</label>
                <input
                  id="nk-new-proj-group"
                  class="nk-input"
                  type="text"
                  data-testid="new-project-group"
                  bind:value={groupName}
                />
              </div>
              <div class="nk-field">
                <label for="nk-new-proj-tz">{t("projects.create.timezone")}</label>
                <input
                  id="nk-new-proj-tz"
                  class="nk-input"
                  type="text"
                  bind:value={timezone}
                />
              </div>
            </div>

            <div class="nk-field">
              <label for="nk-new-proj-color">{t("projects.create.color")}</label>
              <div class="nk-color-picker-row">
                <input
                  id="nk-new-proj-color"
                  class="nk-color-native"
                  class:is-custom={!PRESET_COLORS.includes(color.toLowerCase() as (typeof PRESET_COLORS)[number])}
                  type="color"
                  aria-label={t("projects.create.color")}
                  title={color}
                  bind:value={color}
                />
                <div class="nk-swatches" role="group" aria-label={t("projects.create.color")}>
                  {#each PRESET_COLORS as swatch (swatch)}
                    <button
                      type="button"
                      class="nk-swatch"
                      class:is-selected={color.toLowerCase() === swatch}
                      style={`--sw:${swatch};`}
                      aria-label={swatch}
                      aria-pressed={color.toLowerCase() === swatch}
                      onclick={() => (color = swatch)}
                    >
                      {#if color.toLowerCase() === swatch}
                        <Icon name="check" size={12} strokeWidth={2.5} />
                      {/if}
                    </button>
                  {/each}
                </div>
              </div>
            </div>

            <div class="nk-modal-footer">
              <button
                type="button"
                class="nk-button nk-card-btn-ghost"
                onclick={() => void closeCreateModal(true)}
              >
                {t("app.tools.close")}
              </button>
              <button
                type="submit"
                class="nk-button liquid-glass-primary"
                disabled={busy}
                data-testid="create-project-submit"
              >
                <Icon name="plus" size={15} strokeWidth={2.2} />
                <span>{t("projects.create.submit")}</span>
              </button>
            </div>
          </form>
        </section>
      {:else}
        <section data-testid="project-templates-section" class="nk-modal-tabpanel">
          <form onsubmit={(e) => void createFromTemplate(e)} class="nk-modal-form">
            <div class="nk-template-grid" role="group" aria-label={t("projects.template.select")}>
              {#each BUILTIN_TEMPLATE_KEYS as tk (tk)}
                <button
                  type="button"
                  class="nk-tpl-card"
                  class:is-selected={selectedTemplateKey === tk}
                  aria-pressed={selectedTemplateKey === tk}
                  onclick={() => (selectedTemplateKey = tk)}
                >
                  <span class="nk-tpl-icon" aria-hidden="true">
                    <Icon name={TEMPLATE_ICONS[tk]} size={18} />
                  </span>
                  <span class="nk-tpl-label">{t(`projects.template.kind.${tk}`)}</span>
                </button>
              {/each}
            </div>

            <div class="nk-field">
              <label for="nk-tpl-key">{t("projects.template.select")}</label>
              <select
                id="nk-tpl-key"
                class="nk-input"
                data-testid="template-key-select"
                bind:value={selectedTemplateKey}
              >
                {#each BUILTIN_TEMPLATE_KEYS as tk (tk)}
                  <option value={tk}>{t(`projects.template.kind.${tk}`)}</option>
                {/each}
              </select>
            </div>

            {#if homeTemplates.length > 0}
              <div class="nk-field">
                <label for="nk-home-tpl">{t("projects.template.home_template")}</label>
                <select
                  id="nk-home-tpl"
                  class="nk-input"
                  data-testid="home-template-select"
                  bind:value={selectedHomeTemplateUid}
                >
                  <option value="">{t("projects.template.home_default")}</option>
                  {#each homeTemplates as ht (ht.template_uid)}
                    <option value={ht.template_uid}>{ht.name}</option>
                  {/each}
                </select>
              </div>
            {/if}

            <div class="nk-field">
              <label for="nk-tpl-proj-name">{t("projects.create.name")}</label>
              <input
                id="nk-tpl-proj-name"
                class="nk-input"
                type="text"
                data-testid="template-project-name"
                bind:this={templateNameInputEl}
                bind:value={templateProjectName}
                required
              />
            </div>

            <div class="nk-modal-footer">
              <button
                type="button"
                class="nk-button nk-card-btn-ghost"
                onclick={() => void closeCreateModal(true)}
              >
                {t("app.tools.close")}
              </button>
              <button
                type="submit"
                class="nk-button liquid-glass-primary"
                disabled={busy}
                data-testid="create-from-template-submit"
              >
                <Icon name="layers" size={15} />
                <span>{t("projects.template.create_btn")}</span>
              </button>
            </div>
          </form>
        </section>
      {/if}
    </div>
  </div>
{/if}

<style>
  .nk-projects-page {
    display: flex;
    flex-direction: column;
    gap: 1.15rem;
    min-width: 0;
  }

  /* Hero Header */
  .nk-projects-hero {
    border-radius: 1.5rem;
    padding: 1.4rem 1.6rem;
    position: relative;
    overflow: hidden;
  }

  .nk-hero-main {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 1.1rem;
    position: relative;
    z-index: 1;
  }

  .nk-hero-title-wrap {
    display: flex;
    align-items: flex-start;
    gap: 1rem;
    min-width: 0;
    flex: 1 1 20rem;
  }

  .nk-hero-icon-medallion {
    width: 3rem;
    height: 3rem;
    border-radius: 1rem;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex-shrink: 0;
    background: linear-gradient(140deg, rgba(56, 189, 248, 0.24), rgba(45, 212, 191, 0.16));
    color: var(--nk-accent, #38bdf8);
    box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.35), 0 8px 24px -10px rgba(56, 189, 248, 0.45);
  }

  .nk-hero-text {
    display: flex;
    flex-direction: column;
    gap: 0.55rem;
    min-width: 0;
  }

  .nk-hero-heading-row {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 0.65rem;
  }

  .nk-hero-title {
    margin: 0;
    font-size: clamp(1.45rem, 2.4vw, 1.95rem);
    font-weight: 700;
    letter-spacing: -0.025em;
    line-height: 1.15;
  }

  .nk-hero-count {
    font-size: 0.8rem;
    font-weight: 600;
    padding: 0.22rem 0.65rem;
    border-radius: 999px;
    font-variant-numeric: tabular-nums;
    color: var(--nk-text-muted);
  }

  .nk-hero-kpis {
    display: flex;
    flex-wrap: wrap;
    gap: 0.5rem;
  }

  .nk-kpi-chip {
    display: inline-flex;
    align-items: center;
    gap: 0.38rem;
    padding: 0.28rem 0.7rem;
    border-radius: 999px;
    font-size: 0.78rem;
    color: var(--nk-text-muted);
    font-variant-numeric: tabular-nums;
  }

  .nk-kpi-value {
    font-weight: 700;
    color: var(--nk-text);
  }

  .nk-kpi-label {
    opacity: 0.86;
  }

  .nk-hero-actions {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.6rem;
  }

  .nk-hero-btn {
    display: inline-flex;
    align-items: center;
    gap: 0.45rem;
    padding: 0.6rem 1.05rem;
    border-radius: 999px;
    font-weight: 600;
    font-size: 0.9rem;
    white-space: nowrap;
  }

  .nk-no-perm-hint {
    font-size: 0.84rem;
  }

  /* Filter Toolbar */
  .nk-projects-toolbar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 0.75rem;
    padding: 0.7rem 0.9rem;
    border-radius: 1.15rem;
  }

  .nk-toolbar-search {
    position: relative;
    flex: 1 1 15rem;
    min-width: 0;
  }

  .nk-input-icon {
    position: absolute;
    left: 0.8rem;
    top: 50%;
    transform: translateY(-50%);
    color: var(--nk-text-muted);
    pointer-events: none;
    display: inline-flex;
    align-items: center;
  }

  .nk-toolbar-input {
    padding-left: 2.35rem;
    border-radius: 999px;
    background: transparent;
    border-color: var(--nk-hairline, rgba(148, 163, 184, 0.2));
  }

  .nk-toolbar-controls {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.55rem;
  }

  .nk-toolbar-select-wrap {
    position: relative;
    min-width: 9.5rem;
  }

  .nk-toolbar-select {
    padding-left: 2.2rem;
    border-radius: 999px;
    background: transparent;
    border-color: var(--nk-hairline, rgba(148, 163, 184, 0.2));
  }

  .nk-archive-pill {
    display: inline-flex;
    align-items: center;
    gap: 0.38rem;
    padding: 0.44rem 0.78rem;
    border-radius: 999px;
    font-size: 0.84rem;
    font-weight: 500;
    cursor: pointer;
    user-select: none;
    color: var(--nk-text-muted);
    transition: color 180ms ease, transform 180ms var(--ease-spring, cubic-bezier(0.22, 1, 0.36, 1));
  }

  .nk-archive-pill.is-active {
    color: var(--nk-text);
  }

  .nk-archive-checkbox {
    margin: 0;
    accent-color: var(--nk-accent, #38bdf8);
    cursor: pointer;
  }

  /* Segmented Control */
  .nk-view-segmented {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    position: relative;
    padding: 0.2rem;
    border-radius: 999px;
    min-width: 11.5rem;
  }

  .nk-modal-segmented {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    position: relative;
    padding: 0.22rem;
    border-radius: 999px;
    width: 100%;
  }

  .nk-view-segmented .nk-segmented-thumb,
  .nk-modal-segmented .nk-segmented-thumb {
    position: absolute;
    top: 0.2rem;
    bottom: 0.2rem;
    left: 0.2rem;
    width: calc(50% - 0.2rem);
    border-radius: 999px;
    transition: transform 280ms var(--ease-spring, cubic-bezier(0.22, 1, 0.36, 1));
    pointer-events: none;
  }

  .nk-seg-btn {
    position: relative;
    z-index: 1;
    appearance: none;
    border: none;
    background: transparent;
    color: var(--nk-text-muted);
    font: inherit;
    font-size: 0.82rem;
    font-weight: 600;
    padding: 0.42rem 0.72rem;
    border-radius: 999px;
    cursor: pointer;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 0.35rem;
    white-space: nowrap;
    transition: color 200ms ease;
  }

  .nk-seg-btn[aria-pressed="true"],
  .nk-seg-btn[aria-selected="true"] {
    color: var(--nk-text);
  }

  /* Quick Strips (Starred / Recent) */
  .nk-quick-strips {
    display: flex;
    flex-direction: column;
    gap: 0.85rem;
  }

  .nk-strip-section {
    display: flex;
    flex-direction: column;
    gap: 0.45rem;
  }

  .nk-section-label {
    margin: 0;
    font-size: 0.82rem;
    font-weight: 600;
    letter-spacing: 0.03em;
    text-transform: uppercase;
    color: var(--nk-text-muted);
    display: inline-flex;
    align-items: center;
    gap: 0.4rem;
  }

  .nk-pill-list {
    list-style: none;
    padding: 0;
    margin: 0;
    display: flex;
    flex-wrap: wrap;
    gap: 0.5rem;
  }

  .nk-quick-pill {
    display: inline-flex;
    align-items: center;
    gap: 0.45rem;
    padding: 0.42rem 0.82rem;
    border-radius: 999px;
    border: none;
    font: inherit;
    font-size: 0.85rem;
    font-weight: 500;
    color: var(--nk-text);
    cursor: pointer;
    max-width: 100%;
  }

  .nk-quick-pill-name {
    max-width: 14rem;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .nk-dot {
    width: 0.55rem;
    height: 0.55rem;
    border-radius: 999px;
    flex-shrink: 0;
    box-shadow: 0 0 8px currentColor;
  }

  /* Catalog / Grid */
  .nk-projects-catalog {
    display: flex;
    flex-direction: column;
    gap: 0.7rem;
  }

  .nk-catalog-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
  }

  .nk-project-grid {
    list-style: none;
    padding: 0;
    margin: 0;
    display: grid;
    gap: 1rem;
  }

  .nk-project-grid.is-cards {
    grid-template-columns: repeat(auto-fill, minmax(19.5rem, 1fr));
  }

  .nk-project-grid.is-list {
    grid-template-columns: 1fr;
    gap: 0.7rem;
  }

  /* Rule 3: Glass card with ZERO nested bordered boxes inside */
  .nk-project-card {
    position: relative;
    overflow: hidden;
    border-radius: 1.35rem;
    padding: 1.15rem 1.2rem 1rem;
    display: flex;
    flex-direction: column;
    justify-content: space-between;
    gap: 0.9rem;
    min-width: 0;
  }

  /* Use ::before so .nk-spotlight::after pointer sheen remains intact */
  .nk-project-card::before {
    content: "";
    position: absolute;
    inset: -30% -10% auto -10%;
    height: 55%;
    background: radial-gradient(ellipse at 18% 0%, color-mix(in srgb, var(--proj-color, #38bdf8) 26%, transparent), transparent 68%);
    pointer-events: none;
    opacity: 0.85;
    z-index: 0;
  }

  .nk-card-body,
  .nk-card-footer {
    position: relative;
    z-index: 1;
  }

  .nk-card-body {
    display: flex;
    flex-direction: column;
    gap: 0.7rem;
    min-width: 0;
  }

  .nk-card-top {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 0.65rem;
  }

  .nk-card-title-group {
    display: flex;
    align-items: flex-start;
    gap: 0.7rem;
    min-width: 0;
    flex: 1;
  }

  .nk-card-orb {
    width: 2.3rem;
    height: 2.3rem;
    border-radius: 0.78rem;
    flex-shrink: 0;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    color: var(--orb, #38bdf8);
    background: color-mix(in srgb, var(--orb, #38bdf8) 18%, transparent);
    box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.28);
  }

  .nk-card-headings {
    min-width: 0;
    flex: 1;
    display: flex;
    flex-direction: column;
    gap: 0.28rem;
  }

  .nk-card-title {
    margin: 0;
    font-size: 1.05rem;
    font-weight: 650;
    letter-spacing: -0.01em;
    line-height: 1.25;
    overflow-wrap: break-word;
  }

  .nk-card-meta {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.35rem;
    font-size: 0.74rem;
    color: var(--nk-text-muted);
  }

  .nk-meta-chip {
    display: inline-flex;
    align-items: center;
    padding: 0.14rem 0.5rem;
    border-radius: 999px;
    font-size: 0.72rem;
    font-weight: 500;
    color: var(--nk-text-muted);
  }

  .nk-chip-archived {
    color: #f59e0b;
  }

  .nk-meta-owner {
    display: inline-flex;
    align-items: center;
    gap: 0.25rem;
    opacity: 0.85;
  }

  .nk-card-desc {
    margin: 0;
    font-size: 0.86rem;
    line-height: 1.45;
    color: var(--nk-text-muted);
    display: -webkit-box;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
  }

  .nk-card-progress {
    display: flex;
    flex-direction: column;
    gap: 0.38rem;
  }

  .nk-progress-stats {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.5rem;
    font-size: 0.79rem;
    color: var(--nk-text-muted);
    font-variant-numeric: tabular-nums;
  }

  .nk-stat-open strong {
    color: var(--nk-text);
    font-weight: 650;
  }

  .nk-card-footer {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.5rem;
    flex-wrap: nowrap;
    padding-top: 0.7rem;
    border-top: 1px solid var(--nk-hairline, rgba(148, 163, 184, 0.14));
  }

  .nk-card-secondary-actions {
    display: flex;
    align-items: center;
    gap: 0.25rem;
    flex-wrap: nowrap;
    min-width: 0;
  }

  .nk-members-icon-btn {
    color: var(--nk-text-muted);
  }

  .nk-members-icon-btn:hover:not(:disabled) {
    color: var(--nk-accent, #38bdf8);
  }

  .nk-icon-btn {
    width: 2rem;
    height: 2rem;
    border-radius: 999px;
    border: none;
    background: transparent;
    color: var(--nk-text-muted);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    cursor: pointer;
    flex-shrink: 0;
    transition: background-color 160ms ease, color 160ms ease, transform 220ms var(--ease-bounce, cubic-bezier(0.34, 1.36, 0.64, 1));
  }

  .nk-icon-btn:hover:not(:disabled) {
    background: rgba(148, 163, 184, 0.16);
    color: var(--nk-text);
  }

  .nk-icon-btn:active:not(:disabled) {
    transform: scale(0.9);
  }

  .nk-icon-btn:disabled {
    opacity: 0.35;
    cursor: not-allowed;
  }

  .nk-star-btn.is-starred {
    color: #f59e0b;
    animation: nk-star-pop 340ms var(--ease-bounce, cubic-bezier(0.34, 1.36, 0.64, 1));
  }

  :global(.nk-star-amber) {
    color: #f59e0b;
  }

  @keyframes nk-star-pop {
    0% { transform: scale(1); }
    45% { transform: scale(1.28); }
    100% { transform: scale(1); }
  }

  .nk-card-btn-ghost {
    background: transparent;
    border: 1px solid transparent;
    color: var(--nk-text-muted);
    padding: 0.36rem 0.65rem;
    border-radius: 999px;
    font-size: 0.8rem;
    display: inline-flex;
    align-items: center;
    gap: 0.32rem;
  }

  .nk-card-btn-ghost:hover:not(:disabled) {
    background: rgba(148, 163, 184, 0.14);
    color: var(--nk-text);
  }

  .nk-card-open-btn {
    padding: 0.42rem 0.88rem;
    border-radius: 999px;
    font-size: 0.84rem;
    font-weight: 600;
    display: inline-flex;
    align-items: center;
    gap: 0.28rem;
    white-space: nowrap;
  }

  /* List Mode layout */
  .nk-project-grid.is-list .nk-project-card {
    flex-direction: row;
    align-items: center;
    padding: 0.9rem 1.2rem;
    gap: 1.2rem;
  }

  .nk-project-grid.is-list .nk-card-body {
    flex: 1;
    flex-direction: row;
    align-items: center;
    gap: 1.2rem;
  }

  .nk-project-grid.is-list .nk-card-top {
    flex: 1 1 16rem;
    align-items: center;
  }

  .nk-project-grid.is-list .nk-card-desc {
    display: none;
  }

  .nk-project-grid.is-list .nk-card-progress {
    flex: 0 0 11rem;
  }

  .nk-project-grid.is-list .nk-card-footer {
    border-top: none;
    padding-top: 0;
    flex-wrap: nowrap;
    flex-shrink: 0;
  }

  /* Empty State */
  .nk-empty-glass {
    border-radius: 1.6rem;
    padding: 3.2rem 1.5rem;
    display: flex;
    flex-direction: column;
    align-items: center;
    text-align: center;
    gap: 1rem;
  }

  .nk-empty-orb {
    width: 4.5rem;
    height: 4.5rem;
    border-radius: 999px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    color: var(--nk-accent, #38bdf8);
    background: radial-gradient(circle, rgba(56, 189, 248, 0.24), rgba(129, 140, 248, 0.08) 70%);
    box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.35), 0 0 36px -8px rgba(56, 189, 248, 0.45);
  }

  .nk-empty-title {
    margin: 0;
    font-size: 1.05rem;
    font-weight: 500;
    color: var(--nk-text-muted);
  }

  .nk-empty-actions {
    display: flex;
    flex-wrap: wrap;
    justify-content: center;
    gap: 0.65rem;
    margin-top: 0.25rem;
  }

  /* Modals */
  .nk-modal-scrim {
    position: fixed;
    inset: 0;
    z-index: 90;
    display: flex;
    align-items: flex-start;
    justify-content: center;
    padding: clamp(1rem, 5vh, 3.5rem) 1rem 2rem;
    overflow-y: auto;
  }

  .nk-modal-frame {
    width: 100%;
    max-width: 36rem;
  }

  .nk-modal-frame--wide {
    max-width: 52rem;
  }

  .nk-create-modal,
  .nk-members-modal {
    width: 100%;
    max-width: 36rem;
    border-radius: 1.5rem;
    padding: 1.4rem 1.5rem;
    display: flex;
    flex-direction: column;
    gap: 1.1rem;
    position: relative;
  }

  .nk-loading-modal {
    border-radius: 1.35rem;
    padding: 2rem;
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 0.7rem;
  }

  .nk-modal-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.75rem;
  }

  .nk-modal-title-row {
    display: flex;
    align-items: center;
    gap: 0.7rem;
    min-width: 0;
  }

  .nk-modal-icon {
    width: 2.35rem;
    height: 2.35rem;
    border-radius: 0.8rem;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex-shrink: 0;
    color: var(--nk-accent, #38bdf8);
    background: rgba(56, 189, 248, 0.14);
  }

  .nk-modal-icon--brand {
    background: linear-gradient(135deg, rgba(56, 189, 248, 0.25), rgba(45, 212, 191, 0.18));
  }

  .nk-modal-title {
    margin: 0;
    font-size: 1.18rem;
    font-weight: 700;
    letter-spacing: -0.015em;
  }

  .nk-modal-sub {
    margin: 0.1rem 0 0 0;
    font-size: 0.82rem;
  }

  .nk-modal-close {
    background: rgba(148, 163, 184, 0.12);
    color: var(--nk-text);
  }

  .nk-modal-tabpanel {
    display: flex;
    flex-direction: column;
  }

  .nk-modal-form {
    display: flex;
    flex-direction: column;
    gap: 0.85rem;
  }

  .nk-modal-form .nk-field {
    margin-bottom: 0;
  }

  .nk-form-two-col {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 0.75rem;
  }

  .nk-color-picker-row {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 0.65rem;
  }

  .nk-color-native {
    appearance: none;
    -webkit-appearance: none;
    width: 1.85rem;
    height: 1.85rem;
    padding: 0;
    border: 2px solid var(--nk-hairline, rgba(255, 255, 255, 0.28));
    border-radius: 999px;
    background: transparent;
    overflow: hidden;
    cursor: pointer;
    flex-shrink: 0;
    transition: transform 180ms var(--ease-bounce, cubic-bezier(0.34, 1.36, 0.64, 1)), box-shadow 180ms ease, border-color 180ms ease;
  }

  .nk-color-native:hover {
    transform: scale(1.1);
  }

  .nk-color-native.is-custom {
    border-color: var(--nk-text);
    box-shadow: 0 0 0 3px color-mix(in srgb, var(--nk-accent, #38bdf8) 32%, transparent);
    transform: scale(1.06);
  }

  .nk-color-native::-webkit-color-swatch-wrapper {
    padding: 0;
  }

  .nk-color-native::-webkit-color-swatch {
    border: none;
    border-radius: 999px;
  }

  .nk-color-native::-moz-color-swatch {
    border: none;
    border-radius: 999px;
  }

  .nk-swatches {
    display: flex;
    flex-wrap: wrap;
    gap: 0.42rem;
  }

  .nk-swatch {
    width: 1.75rem;
    height: 1.75rem;
    border-radius: 999px;
    border: 2px solid transparent;
    background: var(--sw);
    color: #07111d;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    cursor: pointer;
    transition: transform 180ms var(--ease-bounce, cubic-bezier(0.34, 1.36, 0.64, 1)), box-shadow 180ms ease;
  }

  .nk-swatch:hover {
    transform: scale(1.12);
  }

  .nk-swatch.is-selected {
    border-color: var(--nk-text);
    box-shadow: 0 0 0 3px color-mix(in srgb, var(--sw) 35%, transparent);
    transform: scale(1.08);
  }

  /* 2x3 Visual Template Grid */
  .nk-template-grid {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: 0.55rem;
  }

  .nk-tpl-card {
    appearance: none;
    border: 1px solid var(--nk-hairline, rgba(148, 163, 184, 0.18));
    background: rgba(148, 163, 184, 0.06);
    color: var(--nk-text);
    border-radius: 0.9rem;
    padding: 0.7rem 0.55rem;
    display: flex;
    flex-direction: column;
    align-items: center;
    text-align: center;
    gap: 0.4rem;
    cursor: pointer;
    font: inherit;
    transition: border-color 180ms ease, background-color 180ms ease, transform 180ms var(--ease-spring, cubic-bezier(0.22, 1, 0.36, 1));
  }

  .nk-tpl-card:hover {
    background: rgba(56, 189, 248, 0.09);
    transform: translateY(-1px);
  }

  .nk-tpl-card.is-selected {
    border-color: var(--nk-accent, #38bdf8);
    background: rgba(56, 189, 248, 0.15);
    box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.25), 0 6px 20px -10px rgba(56, 189, 248, 0.55);
  }

  .nk-tpl-icon {
    color: var(--nk-accent, #38bdf8);
    display: inline-flex;
  }

  .nk-tpl-label {
    font-size: 0.78rem;
    font-weight: 600;
    line-height: 1.25;
  }

  .nk-modal-footer {
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: 0.6rem;
    padding-top: 0.75rem;
    border-top: 1px solid var(--nk-hairline, rgba(148, 163, 184, 0.14));
  }

  .nk-modal-footer .liquid-glass-primary {
    display: inline-flex;
    align-items: center;
    gap: 0.4rem;
    border-radius: 999px;
    padding: 0.55rem 1.1rem;
    font-weight: 600;
  }

  /* Members Modal */
  .nk-members-list {
    list-style: none;
    padding: 0;
    margin: 0;
    display: flex;
    flex-direction: column;
  }

  .nk-member-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.65rem;
    padding: 0.65rem 0;
    border-bottom: 1px solid var(--nk-hairline, rgba(148, 163, 184, 0.14));
  }

  .nk-member-info {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 0.4rem;
    min-width: 0;
  }

  .nk-member-name {
    font-weight: 600;
    font-size: 0.9rem;
  }

  .nk-member-form {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 9.5rem auto;
    gap: 0.55rem;
    align-items: center;
  }

  .nk-member-role {
    min-width: 0;
  }

  .nk-sr-only {
    position: absolute;
    width: 1px;
    height: 1px;
    padding: 0;
    margin: -1px;
    overflow: hidden;
    clip: rect(0, 0, 0, 0);
    white-space: nowrap;
    border: 0;
  }

  /* Mobile 390x844 zero-overflow */
  @media (max-width: 768px) {
    .nk-projects-hero {
      padding: 1.1rem 1rem;
      border-radius: 1.2rem;
    }

    .nk-hero-icon-medallion {
      width: 2.5rem;
      height: 2.5rem;
    }

    .nk-projects-toolbar {
      padding: 0.65rem;
      border-radius: 1rem;
    }

    .nk-toolbar-controls {
      width: 100%;
    }

    .nk-toolbar-select-wrap {
      flex: 1 1 8rem;
    }

    .nk-view-segmented {
      flex: 1 1 100%;
    }

    .nk-project-grid.is-cards {
      grid-template-columns: 1fr;
    }

    .nk-project-grid.is-list .nk-project-card,
    .nk-project-grid.is-list .nk-card-body {
      flex-direction: column;
      align-items: stretch;
    }

    .nk-project-grid.is-list .nk-card-progress {
      flex: 0 0 auto;
    }

    .nk-project-grid.is-list .nk-card-footer {
      border-top: 1px solid var(--nk-hairline, rgba(148, 163, 184, 0.14));
      padding-top: 0.65rem;
    }

    .nk-form-two-col {
      grid-template-columns: 1fr;
    }

    .nk-template-grid {
      grid-template-columns: repeat(2, minmax(0, 1fr));
    }

    .nk-member-form {
      grid-template-columns: 1fr;
    }

    .nk-create-modal,
    .nk-members-modal {
      padding: 1.15rem 1rem;
      border-radius: 1.25rem;
    }
  }
</style>

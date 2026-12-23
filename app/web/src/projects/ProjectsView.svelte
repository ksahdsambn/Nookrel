<script lang="ts">
  import { onMount, tick, type Component } from "svelte";
  import { apiRequest, type ApiError, type SessionUser } from "../api/client";
  import type { Locale } from "../i18n/index";
  import ActionMenu, { type ActionMenuItem } from "../ui/ActionMenu.svelte";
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

  // Create Project Modal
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
    { hex: "#38bdf8", ink: "#051322" },
    { hex: "#2dd4bf", ink: "#051322" },
    { hex: "#818cf8", ink: "#051322" },
    { hex: "#6366f1", ink: "#ffffff" },
    { hex: "#db2777", ink: "#ffffff" },
    { hex: "#f59e0b", ink: "#051322" },
    { hex: "#10b981", ink: "#051322" },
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

  function buildCardMenuItems(proj: ProjectItem, idx: number): ActionMenuItem[] {
    const items: ActionMenuItem[] = [];
    if (proj.my_role === "project_admin") {
      items.push({
        id: "members",
        label: t("projects.members.title"),
        icon: "users",
        onSelect: () => void openMembers(proj.project_uid),
      });
    }
    if (!filterKeyword.trim() && !selectedGroup) {
      items.push({
        id: "move-up",
        label: t("projects.view.move_up"),
        icon: "arrow-up",
        disabled: busy || idx === 0,
        dividerBefore: items.length > 0,
        testid: `move-up-${proj.project_uid}`,
        onSelect: () => void moveProject(idx, -1),
      });
      items.push({
        id: "move-down",
        label: t("projects.view.move_down"),
        icon: "arrow-down",
        disabled: busy || idx === projects.length - 1,
        testid: `move-down-${proj.project_uid}`,
        onSelect: () => void moveProject(idx, 1),
      });
    }
    return items;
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
  <!-- Single-Row Sweeping Liquid Glass Projects Header Bar -->
  <header class="liquid-glass nk-spotlight nk-projects-bar nk-materialize" use:liquidGlass use:spotlight>
    <div class="nk-projects-title-group">
      <h1 class="nk-projects-h1">{t("app.page.projects_title")}</h1>
      <span class="nk-badge nk-badge--muted" data-testid="projects-count">
        {t("common.items.count", { count: projects.length })}
      </span>
    </div>

    <div class="nk-projects-controls">
      <div class="nk-proj-search-box">
        <label class="nk-sr-only" for="nk-proj-filter">{t("app.page.filter_label")}</label>
        <span class="nk-proj-search-icon" aria-hidden="true">
          <Icon name="search" size={14} />
        </span>
        <input
          id="nk-proj-filter"
          class="nk-input nk-proj-search-input"
          type="text"
          placeholder={t("app.page.filter_label")}
          data-testid="section-filter-input"
          bind:value={filterKeyword}
        />
      </div>

      {#if availableGroups.length > 0}
        <label class="nk-sr-only" for="nk-proj-group-filter">{t("projects.view.group_label")}</label>
        <select
          id="nk-proj-group-filter"
          class="nk-input nk-proj-group-select"
          data-testid="group-filter-select"
          bind:value={selectedGroup}
        >
          <option value="">{t("projects.view.group_all")}</option>
          {#each availableGroups as g (g)}
            <option value={g}>{g}</option>
          {/each}
        </select>
      {/if}

      <label class="nk-archive-toggle liquid-glass-chip" class:is-active={showArchived}>
        <input
          type="checkbox"
          class="nk-archive-checkbox"
          data-testid="toggle-show-archived"
          bind:checked={showArchived}
          onchange={() => void loadProjects()}
        />
        <span>{t("project.lifecycle.show_archived")}</span>
      </label>

      <div class="nk-view-toggle" role="group" aria-label={isEn ? "View mode" : "视图切换"}>
        <button
          type="button"
          class={`nk-icon-btn nk-icon-btn--sm ${viewMode === "cards" ? "is-active" : ""}`}
          aria-pressed={viewMode === "cards"}
          aria-label={t("projects.view.mode_cards")}
          title={t("projects.view.mode_cards")}
          data-testid="view-mode-cards"
          onclick={() => setMode("cards")}
        >
          <Icon name="grid" size={15} />
        </button>
        <button
          type="button"
          class={`nk-icon-btn nk-icon-btn--sm ${viewMode === "list" ? "is-active" : ""}`}
          aria-pressed={viewMode === "list"}
          aria-label={t("projects.view.mode_list")}
          title={t("projects.view.mode_list")}
          data-testid="view-mode-list"
          onclick={() => setMode("list")}
        >
          <Icon name="list" size={15} />
        </button>
      </div>

      {#if canCreate}
        <button
          type="button"
          class="nk-button liquid-glass-ai nk-proj-action-btn"
          bind:this={aiTriggerEl}
          aria-expanded={aiPlannerOpen}
          data-testid="open-ai-planner-btn"
          onclick={toggleAiPlanner}
        >
          <Icon name="sparkles" size={15} />
          <span>{t("ai.planning.open_btn")}</span>
        </button>
        <button
          type="button"
          class="nk-button nk-button-primary liquid-glass-primary nk-proj-action-btn"
          bind:this={createTriggerEl}
          aria-haspopup="dialog"
          aria-expanded={createModalOpen}
          data-testid="open-create-project-modal"
          onclick={() => void openCreateModal("blank")}
        >
          <Icon name="plus" size={15} strokeWidth={2.2} />
          <span>{t("projects.create.open_modal")}</span>
        </button>
      {:else}
        <span class="nk-muted" style="font-size: 0.82rem;">{t("projects.create.no_permission")}</span>
      {/if}
    </div>
  </header>

  {#if errorMsg && !createModalOpen}
    <div class="nk-alert-error nk-materialize" role="alert">{errorMsg}</div>
  {/if}
  {#if infoMsg}
    <div class="nk-alert-success nk-materialize" role="status" data-testid="projects-info">{infoMsg}</div>
  {/if}

  <!-- Subtle Starred & Recent Strip -->
  {#if starredProjects.length > 0 || recentProjects.length > 0}
    <div class="nk-quick-strips">
      {#if starredProjects.length > 0}
        <section class="nk-strip-section" data-testid="starred-projects-section">
          <h2 class="nk-section-label">
            <Icon name="star" size={13} filled class="nk-star-amber" />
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
                </button>
              </li>
            {/each}
          </ul>
        </section>
      {/if}

      {#if recentProjects.length > 0}
        <section class="nk-strip-section" data-testid="recent-projects-section">
          <h2 class="nk-section-label">
            <Icon name="clock" size={13} />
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

  <!-- Sweeping Liquid Glass Project Cards / List -->
  <section class="nk-projects-catalog" aria-label={t("projects.view.all_title")}>
    {#if listState === "empty"}
      <div class="liquid-glass nk-spotlight nk-empty-state nk-materialize" use:liquidGlass use:spotlight data-testid="view-state-empty" role="status">
        <Icon name="projects" size={32} strokeWidth={1.5} />
        <p class="nk-empty-state-title">{t("ui.state.empty")}</p>
        {#if canCreate}
          <div class="nk-row" style="justify-content: center; margin-top: 0.35rem;">
            <button
              type="button"
              class="nk-button nk-button-primary liquid-glass-primary"
              onclick={() => void openCreateModal("blank")}
            >
              <Icon name="plus" size={15} strokeWidth={2.2} />
              <span>{t("projects.create.open_modal")}</span>
            </button>
            <button
              type="button"
              class="nk-button liquid-glass-ai"
              onclick={toggleAiPlanner}
            >
              <Icon name="sparkles" size={15} />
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
          {@const cardMenuItems = buildCardMenuItems(proj, idx)}
          <li
            class="liquid-glass liquid-glass--hover nk-spotlight nk-stagger nk-project-card"
            style={`--stagger-i:${Math.min(idx, 12)};--proj-color:${proj.color};`}
            use:liquidGlass
            use:spotlight
            data-testid={`project-card-${proj.project_uid}`}
          >
            <div class="nk-card-main">
              <div class="nk-card-top">
                <button
                  type="button"
                  class="nk-card-open-trigger"
                  onclick={() => void handleOpen(proj.project_uid)}
                >
                  <span class="nk-card-orb" aria-hidden="true">
                    <Icon name="folder" size={16} />
                  </span>
                  <span class="nk-card-headings">
                    <span class="nk-card-title">{proj.name}</span>
                    {#if proj.group_name || proj.archived_at_ms !== null}
                      <span class="nk-card-meta">
                        {#if proj.group_name}
                          <span class="nk-badge nk-badge--muted">{proj.group_name}</span>
                        {/if}
                        {#if proj.archived_at_ms !== null}
                          <span class="nk-badge nk-badge--warn">{t("projects.list.archived_badge")}</span>
                        {/if}
                      </span>
                    {/if}
                  </span>
                </button>

                <div class="nk-card-corner-actions">
                  <button
                    type="button"
                    class={`nk-icon-btn nk-icon-btn--sm nk-star-btn ${proj.starred ? "is-starred" : ""}`}
                    aria-pressed={proj.starred}
                    aria-label={proj.starred ? t("projects.view.unstar") : t("projects.view.star")}
                    title={proj.starred ? t("projects.view.unstar") : t("projects.view.star")}
                    disabled={busy}
                    data-testid={`star-${proj.project_uid}`}
                    onclick={() => void toggleStar(proj)}
                  >
                    <Icon name="star" size={15} filled={proj.starred} />
                  </button>
                  {#if cardMenuItems.length > 0}
                    <ActionMenu
                      items={cardMenuItems}
                      label={t("projects.card.more_actions")}
                      compact
                    />
                  {/if}
                </div>
              </div>

              {#if proj.description}
                <p class="nk-card-desc">{proj.description}</p>
              {/if}
            </div>

            <div class="nk-card-progress" data-testid={`card-progress-${proj.project_uid}`}>
              <div class="nk-progress-stats">
                <span>
                  {t("progress.metric.open")}: <strong>{proj.open_task_count}</strong>
                </span>
                <span>
                  {proj.completion_percent === null
                    ? t("progress.metric.no_tasks")
                    : `${proj.completion_percent}%`}
                </span>
              </div>
              <div class="nk-progress-track" aria-hidden="true">
                <div
                  class="nk-progress-fill"
                  style={`transform: scaleX(${proj.completion_percent === null ? 0 : pct / 100});`}
                ></div>
              </div>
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
        <section class="liquid-glass liquid-glass--modal nk-loading-modal nk-materialize" use:liquidGlass data-testid="ai-project-planner-modal">
          <span class="nk-pulse-dot" aria-hidden="true"></span>
          <p class="nk-muted" style="margin: 0;">{t("system.status.loading")}</p>
        </section>
      {/if}
    </div>
  </div>
{/if}

<!-- Member Management Modal -->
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
        <div>
          <h2 id="nk-members-modal-title" class="nk-modal-title">{t("projects.members.title")}</h2>
          <p class="nk-muted nk-modal-sub">{managingProjectName}</p>
        </div>
        <button
          type="button"
          class="nk-icon-btn nk-icon-btn--sm"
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
              <span class="nk-badge nk-badge--muted">{m.role}</span>
            </div>
            <button
              type="button"
              class="nk-btn-ghost"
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
        <button type="submit" class="nk-button nk-button-primary liquid-glass-primary" disabled={busy}>
          {t("projects.members.add_submit")}
        </button>
      </form>
    </div>
  </div>
{/if}

<!-- Create Project Modal -->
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
        <h2 id="nk-create-modal-title" class="nk-modal-title">
          {createTab === "blank" ? t("projects.create.title") : t("projects.template.title")}
        </h2>
        <button
          type="button"
          class="nk-icon-btn nk-icon-btn--sm"
          aria-label={t("app.tools.close")}
          title={t("app.tools.close")}
          data-testid="close-create-project-modal"
          onclick={() => void closeCreateModal(true)}
        >
          <Icon name="close" size={16} />
        </button>
      </div>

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

            <div class="nk-field">
              <label for="nk-new-proj-color">{t("projects.create.color")}</label>
              <div class="nk-color-picker-row">
                <div class="nk-swatches" role="group" aria-label={t("projects.create.color")}>
                  {#each PRESET_COLORS as swatch (swatch.hex)}
                    <button
                      type="button"
                      class="nk-swatch"
                      class:is-selected={color.toLowerCase() === swatch.hex}
                      style={`--sw:${swatch.hex};--sw-ink:${swatch.ink};`}
                      aria-label={swatch.hex}
                      aria-pressed={color.toLowerCase() === swatch.hex}
                      onclick={() => (color = swatch.hex)}
                    >
                      {#if color.toLowerCase() === swatch.hex}
                        <Icon name="check" size={12} strokeWidth={2.5} />
                      {/if}
                    </button>
                  {/each}
                </div>
                <input
                  id="nk-new-proj-color"
                  class="nk-color-native"
                  type="color"
                  aria-label={t("projects.create.color")}
                  title={color}
                  bind:value={color}
                />
              </div>
            </div>

            <details class="nk-advanced-details">
              <summary class="nk-advanced-summary">{t("projects.create.advanced_options")}</summary>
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
            </details>

            <div class="nk-modal-footer">
              <button
                type="button"
                class="nk-button"
                onclick={() => void closeCreateModal(true)}
              >
                {t("app.tools.close")}
              </button>
              <button
                type="submit"
                class="nk-button nk-button-primary liquid-glass-primary"
                disabled={busy}
                data-testid="create-project-submit"
              >
                <Icon name="plus" size={14} strokeWidth={2.2} />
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
                    <Icon name={TEMPLATE_ICONS[tk]} size={17} />
                  </span>
                  <span class="nk-tpl-label">{t(`projects.template.kind.${tk}`)}</span>
                </button>
              {/each}
            </div>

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

            <div class="nk-modal-footer">
              <button
                type="button"
                class="nk-button"
                onclick={() => void closeCreateModal(true)}
              >
                {t("app.tools.close")}
              </button>
              <button
                type="submit"
                class="nk-button nk-button-primary liquid-glass-primary"
                disabled={busy}
                data-testid="create-from-template-submit"
              >
                <Icon name="layers" size={14} />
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
    gap: 1.05rem;
    min-width: 0;
  }

  /* Single-Row Sweeping Liquid Glass Projects Header Bar */
  .nk-projects-bar {
    border-radius: 1.35rem;
    padding: 0.72rem 1.05rem;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 0.75rem 1rem;
  }

  .nk-projects-title-group {
    display: inline-flex;
    align-items: center;
    gap: 0.55rem;
  }

  .nk-projects-h1 {
    margin: 0;
    font-size: 1.3rem;
    font-weight: 700;
    letter-spacing: -0.025em;
  }

  .nk-projects-controls {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.48rem;
  }

  .nk-proj-search-box {
    position: relative;
    width: 13.5rem;
    max-width: 100%;
  }

  .nk-proj-search-icon {
    position: absolute;
    left: 0.72rem;
    top: 50%;
    transform: translateY(-50%);
    color: var(--nk-text-muted);
    pointer-events: none;
    display: inline-flex;
  }

  .nk-proj-search-input {
    padding: 0.38rem 0.72rem 0.38rem 2.1rem;
    border-radius: 999px;
    font-size: 0.84rem;
    background: var(--nk-surface-subtle);
  }

  .nk-proj-group-select {
    width: auto;
    min-width: 7.5rem;
    padding: 0.38rem 0.72rem;
    border-radius: 999px;
    font-size: 0.84rem;
    background: var(--nk-surface-subtle);
  }

  .nk-archive-toggle {
    display: inline-flex;
    align-items: center;
    gap: 0.32rem;
    padding: 0.32rem 0.65rem;
    font-size: 0.82rem;
    color: var(--nk-text-muted);
    cursor: pointer;
    user-select: none;
  }

  .nk-archive-toggle.is-active {
    color: var(--nk-text);
  }

  .nk-archive-checkbox {
    margin: 0;
    accent-color: var(--nk-accent);
    cursor: pointer;
  }

  .nk-view-toggle {
    display: inline-flex;
    align-items: center;
    gap: 0.1rem;
    padding: 0.16rem;
    border-radius: 999px;
    background: var(--nk-surface-subtle);
  }

  .nk-proj-action-btn {
    padding: 0.44rem 0.92rem;
    font-size: 0.85rem;
  }

  /* Quick strips */
  .nk-quick-strips {
    display: flex;
    flex-wrap: wrap;
    gap: 0.65rem 1.5rem;
    padding: 0 0.15rem;
  }

  .nk-strip-section {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 0.45rem;
  }

  .nk-section-label {
    margin: 0;
    font-size: 0.78rem;
    font-weight: 600;
    color: var(--nk-text-muted);
    display: inline-flex;
    align-items: center;
    gap: 0.3rem;
  }

  .nk-pill-list {
    list-style: none;
    padding: 0;
    margin: 0;
    display: flex;
    flex-wrap: wrap;
    gap: 0.4rem;
  }

  .nk-quick-pill {
    padding: 0.34rem 0.76rem;
    font: inherit;
    font-size: 0.82rem;
    font-weight: 500;
    color: var(--nk-text);
    cursor: pointer;
  }

  .nk-quick-pill-name {
    max-width: 13rem;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .nk-dot {
    width: 0.5rem;
    height: 0.5rem;
    border-radius: 999px;
    flex-shrink: 0;
    box-shadow: 0 0 8px currentColor;
  }

  :global(.nk-star-amber) {
    color: #f59e0b;
  }

  /* Sweeping Liquid Glass Project Cards */
  .nk-project-grid {
    list-style: none;
    padding: 0;
    margin: 0;
    display: grid;
    gap: 1rem;
  }

  .nk-project-grid.is-cards {
    grid-template-columns: repeat(auto-fill, minmax(18.5rem, 1fr));
  }

  .nk-project-grid.is-list {
    grid-template-columns: 1fr;
    gap: 0.65rem;
  }

  .nk-project-card {
    position: relative;
    overflow: visible;
    border-radius: 1.35rem;
    padding: 1.15rem 1.2rem 1.05rem;
    display: flex;
    flex-direction: column;
    justify-content: space-between;
    gap: 0.9rem;
    min-width: 0;
  }

  .nk-project-card:hover,
  .nk-project-card:focus-within {
    z-index: 12;
  }

  .nk-project-card::before {
    content: "";
    position: absolute;
    inset: 0;
    border-radius: inherit;
    background: radial-gradient(ellipse 70% 55% at 15% 0%, color-mix(in srgb, var(--proj-color, #38bdf8) 22%, transparent), transparent 68%);
    pointer-events: none;
    z-index: 0;
  }

  .nk-card-main,
  .nk-card-progress {
    position: relative;
    z-index: 1;
  }

  .nk-card-main {
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
    min-width: 0;
  }

  .nk-card-top {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 0.5rem;
  }

  .nk-card-open-trigger {
    font: inherit;
    flex: 1 1 auto;
    min-width: 0;
    display: flex;
    align-items: flex-start;
    gap: 0.65rem;
    padding: 0;
    border: none;
    background: transparent;
    color: var(--nk-text);
    text-align: left;
    cursor: pointer;
  }

  .nk-card-open-trigger:hover .nk-card-title {
    color: var(--nk-accent);
  }

  .nk-card-orb {
    width: 2.2rem;
    height: 2.2rem;
    border-radius: 0.75rem;
    flex-shrink: 0;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    color: var(--proj-color, var(--nk-accent));
    background: color-mix(in srgb, var(--proj-color, #38bdf8) 18%, transparent);
    box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.28);
  }

  .nk-card-headings {
    display: flex;
    flex-direction: column;
    gap: 0.25rem;
    min-width: 0;
  }

  .nk-card-title {
    font-size: 1rem;
    font-weight: 650;
    line-height: 1.3;
    overflow-wrap: break-word;
    transition: color 140ms ease;
  }

  .nk-card-meta {
    display: flex;
    flex-wrap: wrap;
    gap: 0.3rem;
  }

  .nk-card-corner-actions {
    display: inline-flex;
    align-items: center;
    gap: 0.12rem;
    flex-shrink: 0;
  }

  .nk-star-btn.is-starred {
    color: #f59e0b;
  }

  .nk-card-desc {
    margin: 0;
    font-size: 0.85rem;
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
    gap: 0.35rem;
  }

  .nk-progress-stats {
    display: flex;
    align-items: center;
    justify-content: space-between;
    font-size: 0.78rem;
    color: var(--nk-text-muted);
  }

  .nk-progress-stats strong {
    color: var(--nk-text);
    font-weight: 650;
  }

  /* List mode */
  .nk-project-grid.is-list .nk-project-card {
    flex-direction: row;
    align-items: center;
    padding: 0.85rem 1.15rem;
    gap: 1.15rem;
  }

  .nk-project-grid.is-list .nk-card-main {
    flex: 1 1 auto;
  }

  .nk-project-grid.is-list .nk-card-desc {
    display: none;
  }

  .nk-project-grid.is-list .nk-card-progress {
    flex: 0 0 11rem;
  }

  /* Modals */
  .nk-modal-scrim {
    z-index: 90;
    align-items: flex-start;
    padding-top: clamp(1.5rem, 6vh, 4rem);
    overflow-y: auto;
  }

  .nk-modal-frame {
    width: 100%;
    max-width: 35rem;
  }

  .nk-modal-frame--wide {
    max-width: 52rem;
  }

  .nk-create-modal,
  .nk-members-modal {
    width: min(94vw, 34rem);
    padding: 1.35rem 1.45rem;
    display: flex;
    flex-direction: column;
    gap: 1rem;
  }

  .nk-loading-modal {
    padding: 2rem;
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 0.65rem;
  }

  .nk-modal-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.75rem;
  }

  .nk-modal-title {
    margin: 0;
    font-size: 1.1rem;
    font-weight: 700;
    letter-spacing: -0.015em;
  }

  .nk-modal-sub {
    margin: 0.1rem 0 0 0;
    font-size: 0.82rem;
  }

  .nk-modal-segmented {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    width: 100%;
  }

  .nk-modal-segmented .nk-segmented-thumb {
    width: calc(50% - 3px);
  }

  .nk-seg-btn {
    padding: 0.44rem 0.68rem;
    font: inherit;
    font-size: 0.84rem;
    font-weight: 600;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 0.35rem;
    cursor: pointer;
  }

  .nk-modal-form {
    display: flex;
    flex-direction: column;
    gap: 0.8rem;
  }

  .nk-modal-form .nk-field {
    margin-bottom: 0;
  }

  .nk-color-picker-row {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 0.55rem;
  }

  .nk-swatches {
    display: flex;
    flex-wrap: wrap;
    gap: 0.4rem;
  }

  .nk-swatch {
    width: 1.7rem;
    height: 1.7rem;
    border-radius: 999px;
    border: 2px solid transparent;
    background: var(--sw);
    color: var(--sw-ink, #051322);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    cursor: pointer;
    transition: transform 150ms var(--ease-bounce, ease);
  }

  .nk-swatch:hover {
    transform: scale(1.1);
  }

  .nk-swatch.is-selected {
    border-color: var(--nk-text);
    box-shadow: 0 0 0 3px color-mix(in srgb, var(--sw) 35%, transparent);
  }

  .nk-color-native {
    width: 1.7rem;
    height: 1.7rem;
    padding: 0;
    border: 1px solid var(--nk-border);
    border-radius: 999px;
    background: transparent;
    overflow: hidden;
    cursor: pointer;
  }

  .nk-advanced-details {
    border-top: 1px solid var(--nk-hairline);
    padding-top: 0.65rem;
  }

  .nk-advanced-summary {
    font-size: 0.82rem;
    font-weight: 600;
    color: var(--nk-text-muted);
    cursor: pointer;
    user-select: none;
    margin-bottom: 0.55rem;
  }

  .nk-form-two-col {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 0.7rem;
  }

  .nk-template-grid {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: 0.5rem;
  }

  .nk-tpl-card {
    appearance: none;
    border: 1px solid var(--nk-hairline);
    background: var(--nk-surface-subtle);
    color: var(--nk-text);
    border-radius: 0.9rem;
    padding: 0.68rem 0.5rem;
    display: flex;
    flex-direction: column;
    align-items: center;
    text-align: center;
    gap: 0.38rem;
    cursor: pointer;
    font: inherit;
    transition: border-color 150ms ease, background 150ms ease, transform 150ms ease;
  }

  .nk-tpl-card:hover {
    background: var(--nk-surface-hover);
    transform: translateY(-1px);
  }

  .nk-tpl-card.is-selected {
    border-color: var(--nk-accent);
    background: var(--nk-accent-soft);
  }

  .nk-tpl-icon {
    color: var(--nk-accent);
    display: inline-flex;
  }

  .nk-tpl-label {
    font-size: 0.78rem;
    font-weight: 600;
  }

  .nk-modal-footer {
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: 0.55rem;
    padding-top: 0.75rem;
    border-top: 1px solid var(--nk-hairline);
  }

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
    gap: 0.55rem;
    padding: 0.6rem 0;
    border-bottom: 1px solid var(--nk-hairline);
  }

  .nk-member-info {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 0.4rem;
  }

  .nk-member-name {
    font-weight: 600;
    font-size: 0.88rem;
  }

  .nk-member-form {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 8.5rem auto;
    gap: 0.5rem;
    align-items: center;
  }

  @media (max-width: 768px) {
    .nk-projects-bar {
      padding: 0.7rem 0.8rem;
      border-radius: 1.15rem;
    }

    .nk-proj-search-box {
      width: 100%;
    }

    .nk-project-grid.is-cards {
      grid-template-columns: 1fr;
    }

    .nk-project-grid.is-list .nk-project-card {
      flex-direction: column;
      align-items: stretch;
    }

    .nk-project-grid.is-list .nk-card-progress {
      flex: 0 0 auto;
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
  }
</style>

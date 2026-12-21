<script lang="ts">
  import { onMount, type Component } from "svelte";
  import { apiRequest, type ApiError, type SessionUser } from "../api/client";
  import type { Locale } from "../i18n/index";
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

  let projects = $state<ProjectItem[]>([]);
  let loading = $state(true);
  let loadError = $state(false);
  let busy = $state(false);
  let errorMsg = $state<string | null>(null);
  let infoMsg = $state<string | null>(null);

  let selectedGroup = $state("");
  let showArchived = $state(false);
  let viewMode = $state<"cards" | "list">("cards");
  let aiPlannerOpen = $state(false);
  let AiPlannerComp = $state<Component<any> | null>(null);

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

  // Create form
  let name = $state("");
  let description = $state("");
  let color = $state("#1d4ed8");
  let timezone = $state("Asia/Shanghai");
  let groupName = $state("");
  let selectedTemplateKey = $state("asset_management");
  let templateProjectName = $state("");
  let homeTemplates = $state<Array<{ template_uid: string; name: string }>>([]);
  let selectedHomeTemplateUid = $state("");

  const BUILTIN_TEMPLATE_KEYS = [
    "asset_management",
    "software_dev",
    "web_ops",
    "finance_records",
    "knowledge_base",
    "personal_todo",
  ] as const;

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
      const activeLocale: Locale =
        locale ?? (typeof document !== "undefined" && document.documentElement.lang === "en" ? "en" : "zh-CN");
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

<section class="nk-card" data-testid="projects-view">
  <div class="nk-row" style="justify-content: space-between; margin-bottom: 0.75rem;">
    <div>
      <h1 style="margin: 0;">{t("app.page.projects_title")}</h1>
      <p class="nk-muted" style="margin: 0.2rem 0 0 0;" data-testid="projects-count">
        {t("common.items.count", { count: projects.length })}
      </p>
    </div>
    <div class="nk-row" role="group" aria-label={t("app.page.projects_title")}>
      {#if canCreate}
        <button
          type="button"
          class="nk-button nk-button-primary"
          aria-expanded={aiPlannerOpen}
          data-testid="open-ai-planner-btn"
          onclick={toggleAiPlanner}
        >
          {t("ai.planning.open_btn")}
        </button>
      {/if}
      <button
        type="button"
        class="nk-button"
        aria-pressed={viewMode === "cards"}
        data-testid="view-mode-cards"
        onclick={() => setMode("cards")}
      >
        {t("projects.view.mode_cards")}
      </button>
      <button
        type="button"
        class="nk-button"
        aria-pressed={viewMode === "list"}
        data-testid="view-mode-list"
        onclick={() => setMode("list")}
      >
        {t("projects.view.mode_list")}
      </button>
    </div>
  </div>

  {#if aiPlannerOpen && canCreate}
    {#if AiPlannerComp}
      <AiPlannerComp
        {t}
        locale={locale ?? "zh-CN"}
        userUid={user.user_uid}
        onClose={() => (aiPlannerOpen = false)}
        onCreated={(puid: string) => {
          aiPlannerOpen = false;
          void loadProjects();
          onOpenProject(puid);
        }}
      />
    {:else}
      <section class="nk-card" data-testid="ai-project-planner-modal">
        <p class="nk-muted">{t("system.status.loading")}</p>
      </section>
    {/if}
  {/if}

  <div class="nk-row" style="margin-bottom: 1rem;">
    <div class="nk-field" style="flex: 1; min-width: 14rem; margin-bottom: 0;">
      <label for="nk-proj-filter">{t("app.page.filter_label")}</label>
      <input
        id="nk-proj-filter"
        class="nk-input"
        type="text"
        data-testid="section-filter-input"
        bind:value={filterKeyword}
      />
    </div>
    <div class="nk-field" style="min-width: 12rem; margin-bottom: 0;">
      <label for="nk-proj-group-filter">{t("projects.view.group_label")}</label>
      <select id="nk-proj-group-filter" class="nk-input" data-testid="group-filter-select" bind:value={selectedGroup}>
        <option value="">{t("projects.view.group_all")}</option>
        {#each availableGroups as g (g)}
          <option value={g}>{g}</option>
        {/each}
      </select>
    </div>
    <label class="nk-row" style="align-self: flex-end; padding-bottom: 0.45rem;">
      <input
        type="checkbox"
        data-testid="toggle-show-archived"
        bind:checked={showArchived}
        onchange={() => void loadProjects()}
      />
      <span>{t("project.lifecycle.show_archived")}</span>
    </label>
  </div>

  {#if errorMsg}
    <div class="nk-alert-error" role="alert">{errorMsg}</div>
  {/if}
  {#if infoMsg}
    <div class="nk-alert-success" role="status" data-testid="projects-info">{infoMsg}</div>
  {/if}

  {#if starredProjects.length > 0}
    <div style="margin-bottom: 1rem;" data-testid="starred-projects-section">
      <h2>{t("projects.view.starred_title")}</h2>
      <ul class="nk-list">
        {#each starredProjects as sp (sp.project_uid)}
          <li class="nk-list-item">
            <strong>{sp.name}</strong>
            <button type="button" class="nk-button" onclick={() => void handleOpen(sp.project_uid)}>
              {t("projects.list.open_btn")}
            </button>
          </li>
        {/each}
      </ul>
    </div>
  {/if}

  {#if recentProjects.length > 0}
    <div style="margin-bottom: 1rem;" data-testid="recent-projects-section">
      <h2>{t("projects.view.recent_title")}</h2>
      <div class="nk-row">
        {#each recentProjects as rp (rp.project_uid)}
          <button type="button" class="nk-button" onclick={() => void handleOpen(rp.project_uid)}>
            {rp.name}
          </button>
        {/each}
      </div>
    </div>
  {/if}

  <h2>{t("projects.view.all_title")}</h2>
  {#if listState !== "ready"}
    <ViewStateBanner {t} state={listState} onRetry={() => void loadProjects()} />
  {:else}
    <ul
      class="nk-list"
      style={viewMode === "cards" ? "display:grid;grid-template-columns:repeat(auto-fill,minmax(18rem,1fr));gap:0.75rem;" : ""}
      data-testid="project-list"
      data-view-mode={viewMode}
    >
      {#each filteredProjects as proj, idx (proj.project_uid)}
        <li class="nk-list-item" data-testid={`project-card-${proj.project_uid}`}>
          <div>
            <span
              style={`display:inline-block;width:0.75rem;height:0.75rem;border-radius:999px;background:${proj.color};margin-right:0.4rem;`}
              aria-hidden="true"
            ></span>
            <strong>{proj.name}</strong>
            <span class="nk-muted">
              · {t("projects.list.private_badge")}
              {#if proj.group_name} · {proj.group_name}{/if}
              {#if proj.owner_username} · {proj.owner_username}{/if}
            </span>
            <div class="nk-muted" style="margin-top: 0.2rem;" data-testid={`card-progress-${proj.project_uid}`}>
              {t("progress.metric.open")}: {proj.open_task_count} ·
              {proj.completion_percent === null
                ? t("progress.metric.no_tasks")
                : `${t("progress.metric.completion")}: ${proj.completion_percent}%`}
            </div>
            {#if proj.description}
              <p class="nk-muted" style="margin: 0.25rem 0 0 0;">{proj.description}</p>
            {/if}
          </div>
          <div class="nk-row">
            <button
              type="button"
              class="nk-button"
              aria-pressed={proj.starred}
              disabled={busy}
              data-testid={`star-${proj.project_uid}`}
              onclick={() => void toggleStar(proj)}
            >
              {proj.starred ? t("projects.view.unstar") : t("projects.view.star")}
            </button>
            {#if !filterKeyword.trim() && !selectedGroup}
              <button
                type="button"
                class="nk-button"
                disabled={busy || idx === 0}
                data-testid={`move-up-${proj.project_uid}`}
                onclick={() => void moveProject(idx, -1)}
              >
                {t("projects.view.move_up")}
              </button>
              <button
                type="button"
                class="nk-button"
                disabled={busy || idx === projects.length - 1}
                data-testid={`move-down-${proj.project_uid}`}
                onclick={() => void moveProject(idx, 1)}
              >
                {t("projects.view.move_down")}
              </button>
            {/if}
            <button
              type="button"
              class="nk-button nk-button-primary"
              onclick={() => void handleOpen(proj.project_uid)}
            >
              {t("projects.list.open_btn")}
            </button>
            {#if proj.my_role === "project_admin"}
              <button
                type="button"
                class="nk-button"
                onclick={() => void openMembers(proj.project_uid)}
              >
                {t("projects.members.title")}
              </button>
            {/if}
          </div>
        </li>
      {/each}
    </ul>
  {/if}
</section>

{#if managingProjectUid}
  <section class="nk-card" data-testid="project-members-panel">
    <h2>{t("projects.members.title")} ({managingProjectUid})</h2>
    <ul class="nk-list" style="margin-bottom: 1rem;">
      {#each projectMembers as m (m.subject_uid)}
        <li class="nk-list-item">
          <span>{m.display_name} ({m.subject_kind} / {m.role})</span>
          <button
            type="button"
            class="nk-button"
            disabled={busy}
            onclick={() => void removeMember(m.subject_uid)}
          >
            {t("projects.members.remove")}
          </button>
        </li>
      {/each}
    </ul>
    <form onsubmit={(e) => void saveMember(e)} class="nk-row">
      <input
        class="nk-input"
        style="max-width: 16rem;"
        aria-label={t("projects.members.add_human")}
        placeholder={t("projects.members.add_human")}
        bind:value={memberUidInput}
        required
      />
      <select class="nk-input" style="max-width: 12rem;" aria-label={t("projects.members.role")} bind:value={memberRoleInput}>
        <option value="project_admin">{t("projects.members.role_admin")}</option>
        <option value="editor">{t("projects.members.role_editor")}</option>
        <option value="viewer">{t("projects.members.role_viewer")}</option>
      </select>
      <button type="submit" class="nk-button nk-button-primary" disabled={busy}>
        {t("projects.members.add_submit")}
      </button>
    </form>
  </section>
{/if}

<section class="nk-card" data-testid="create-project-section">
  <h2>{t("projects.create.title")}</h2>
  {#if !canCreate}
    <p class="nk-muted">{t("projects.create.no_permission")}</p>
  {:else}
    <form onsubmit={(e) => void createProject(e)} style="max-width: 28rem;">
      <div class="nk-field">
        <label for="nk-new-proj-name">{t("projects.create.name")}</label>
        <input id="nk-new-proj-name" class="nk-input" type="text" data-testid="new-project-name" bind:value={name} required />
      </div>
      <div class="nk-field">
        <label for="nk-new-proj-desc">{t("projects.create.description")}</label>
        <input id="nk-new-proj-desc" class="nk-input" type="text" bind:value={description} />
      </div>
      <div class="nk-field">
        <label for="nk-new-proj-group">{t("projects.create.group")}</label>
        <input id="nk-new-proj-group" class="nk-input" type="text" data-testid="new-project-group" bind:value={groupName} />
      </div>
      <div class="nk-field">
        <label for="nk-new-proj-color">{t("projects.create.color")}</label>
        <input id="nk-new-proj-color" class="nk-input" type="color" bind:value={color} />
      </div>
      <div class="nk-field">
        <label for="nk-new-proj-tz">{t("projects.create.timezone")}</label>
        <input id="nk-new-proj-tz" class="nk-input" type="text" bind:value={timezone} />
      </div>
      <button type="submit" class="nk-button nk-button-primary" disabled={busy} data-testid="create-project-submit">
        {t("projects.create.submit")}
      </button>
    </form>

    <hr style="margin: 1rem 0;" />
    <section data-testid="project-templates-section">
      <h3>{t("projects.template.title")}</h3>
      <form onsubmit={(e) => void createFromTemplate(e)} style="max-width: 30rem; display: flex; flex-direction: column; gap: 0.5rem;">
        <div class="nk-field">
          <label for="nk-tpl-key">{t("projects.template.select")}</label>
          <select id="nk-tpl-key" class="nk-input" data-testid="template-key-select" bind:value={selectedTemplateKey}>
            {#each BUILTIN_TEMPLATE_KEYS as tk (tk)}
              <option value={tk}>{t(`projects.template.kind.${tk}`)}</option>
            {/each}
          </select>
        </div>
        {#if homeTemplates.length > 0}
          <div class="nk-field">
            <label for="nk-home-tpl">{t("projects.template.home_template")}</label>
            <select id="nk-home-tpl" class="nk-input" data-testid="home-template-select" bind:value={selectedHomeTemplateUid}>
              <option value="">{t("projects.template.home_default")}</option>
              {#each homeTemplates as ht (ht.template_uid)}
                <option value={ht.template_uid}>{ht.name}</option>
              {/each}
            </select>
          </div>
        {/if}
        <div class="nk-field">
          <label for="nk-tpl-proj-name">{t("projects.create.name")}</label>
          <input id="nk-tpl-proj-name" class="nk-input" type="text" data-testid="template-project-name" bind:value={templateProjectName} required />
        </div>
        <button type="submit" class="nk-button nk-button-primary" disabled={busy} data-testid="create-from-template-submit">
          {t("projects.template.create_btn")}
        </button>
      </form>
    </section>
  {/if}
</section>

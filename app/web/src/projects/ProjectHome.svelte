<script lang="ts">
  import { onMount, type Component } from "svelte";
  import { apiRequest, type ApiError } from "../api/client";
  import type { Locale } from "../i18n/index";
  import ViewStateBanner from "../ui/ViewStateBanner.svelte";
  import HomeModuleBody, { type HomeModuleData } from "./HomeModuleBody.svelte";

  type Translator = (id: string, params?: Record<string, string | number | Date>) => string;

  export type HomeModule = HomeModuleData;

  interface ProjectDetail {
    project_uid: string;
    name: string;
    description: string;
    color: string;
    status: string;
    timezone: string;
    my_role: string;
  }

  let {
    t,
    locale = "zh-CN",
    userUid = "",
    projectUid,
    routePath,
    onNavigate,
    onOpenProjectSearch,
  }: {
    t: Translator;
    locale?: Locale;
    userUid?: string;
    projectUid: string;
    routePath: string;
    onNavigate: (path: string) => void;
    onOpenProjectSearch?: (projectUid: string) => void;
  } = $props();

  let project = $state<ProjectDetail | null>(null);
  let modules = $state<HomeModule[]>([]);
  let collapsedIds = $state<string[]>([]);
  let loading = $state(true);
  let notFound = $state(false);
  let busy = $state(false);
  let previewMode = $state(false);
  let errorMsg = $state<string | null>(null);
  let infoMsg = $state<string | null>(null);
  let TasksWorkspaceComp = $state<Component<any> | null>(null);
  let ProgressViewComp = $state<Component<any> | null>(null);
  let ActivityViewComp = $state<Component<any> | null>(null);
  let FileCenterComp = $state<Component<any> | null>(null);
  let DocsWorkspaceComp = $state<Component<any> | null>(null);
  let TablesWorkspaceComp = $state<Component<any> | null>(null);
  let ProjectAiConfigComp = $state<Component<any> | null>(null);
  let aiConfigOpen = $state(false);

  // Add module controls
  let newModKind = $state<HomeModule["kind"]>("tables");
  let newModLabel = $state("");
  let homeTplName = $state("");
  let copyOpen = $state(false);
  let copyNewName = $state("");
  let copyIncludeHome = $state(true);
  let copyIncludeStructure = $state(true);
  let copyIncludeTasks = $state(true);
  let copyIncludeDocs = $state(false);
  let copyIncludeRecords = $state(false);
  let copyIncludeFiles = $state(false);
  let copyIncludeMembers = $state(false);
  let copyIncludeAiContext = $state(false);
  let copyIncludeAutomations = $state(false);

  async function saveAsHomeTemplate(): Promise<void> {
    if (!project) return;
    const tname = homeTplName.trim();
    if (!tname) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest("/api/v1/home-templates", {
        method: "POST",
        csrf: true,
        body: {
          source_project_uid: project.project_uid,
          name: tname,
          description: project.description,
        },
      });
      homeTplName = "";
      infoMsg = t("project.template.saved_home");
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  function toggleCopyPanel(): void {
    copyOpen = !copyOpen;
    if (copyOpen && !copyNewName && project) {
      copyNewName = `${project.name} - Copy`;
    }
  }

  function toggleAiConfigPanel(): void {
    aiConfigOpen = !aiConfigOpen;
    if (aiConfigOpen && !ProjectAiConfigComp) {
      void import("../ai/ProjectAiConfigPanel.svelte")
        .then((m) => {
          ProjectAiConfigComp = m.default;
        })
        .catch(() => {});
    }
  }

  function closeAiConfigPanel(): void {
    aiConfigOpen = false;
  }

  async function submitCopyProject(e: Event): Promise<void> {
    e.preventDefault();
    if (!project) return;
    const n = copyNewName.trim();
    if (!n) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      const res = await apiRequest<{ project_uid: string }>(
        `/api/v1/projects/${encodeURIComponent(project.project_uid)}/copy`,
        {
          method: "POST",
          csrf: true,
          body: {
            new_name: n,
            include_ai_context: copyIncludeAiContext,
            include_automations: copyIncludeAutomations,
            selection: {
              include_home: copyIncludeHome,
              include_fields_and_views: copyIncludeStructure,
              include_task_templates: copyIncludeTasks,
              include_docs: copyIncludeDocs,
              include_records: copyIncludeRecords,
              include_files: copyIncludeFiles,
              include_members: copyIncludeMembers,
              include_ai_context: copyIncludeAiContext,
              include_automations: copyIncludeAutomations,
            },
          },
        },
      );
      copyOpen = false;
      copyNewName = "";
      onNavigate(`/projects/${encodeURIComponent(res.project_uid)}`);
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      busy = false;
    }
  }
  let dragIndex = $state<number | null>(null);
  let deleteImpact = $state<{
    member_count: number;
    active_or_paused_jobs: number;
    retention_days: number;
  } | null>(null);

  const subNav = [
    { id: "home", suffix: "", labelKey: "project.nav.home" },
    { id: "tasks", suffix: "/tasks", labelKey: "project.nav.tasks" },
    { id: "docs", suffix: "/docs", labelKey: "project.nav.docs" },
    { id: "tables", suffix: "/tables", labelKey: "project.nav.tables" },
    { id: "files", suffix: "/files", labelKey: "project.nav.files" },
    { id: "progress", suffix: "/progress", labelKey: "project.nav.progress" },
    { id: "activity", suffix: "/activity", labelKey: "project.nav.activity" },
  ] as const;

  const activeSubTab = $derived.by(() => {
    const rest = routePath.slice(`/projects/${projectUid}`.length);
    if (rest.startsWith("/tasks")) return "tasks";
    if (rest.startsWith("/docs")) return "docs";
    if (rest.startsWith("/tables")) return "tables";
    if (rest.startsWith("/files")) return "files";
    if (rest.startsWith("/progress")) return "progress";
    if (rest.startsWith("/activity")) return "activity";
    return "home";
  });

  const tableRecordRoute = $derived.by(() => {
    const rest = routePath.slice(`/projects/${projectUid}`.length);
    const m = /^\/tables\/([^/]+)\/records\/([^/]+)\/?$/.exec(rest);
    if (!m || !m[1] || !m[2]) return null;
    return {
      tableUid: decodeURIComponent(m[1]),
      recordUid: decodeURIComponent(m[2]),
    };
  });

  const taskRouteUid = $derived.by(() => {
    const rest = routePath.slice(`/projects/${projectUid}`.length);
    const m = /^\/tasks\/([^/]+)\/?$/.exec(rest);
    return m && m[1] ? decodeURIComponent(m[1]) : null;
  });

  let recordReturnPath = $state<string | null>(null);
  let recordReturnKind = $state<"task" | "other" | null>(null);

  function handleOpenRecordFromTask(deepLink: string, fromTaskUid: string): void {
    recordReturnPath = `/projects/${encodeURIComponent(projectUid)}/tasks/${encodeURIComponent(fromTaskUid)}`;
    recordReturnKind = "task";
    onNavigate(deepLink);
  }

  function handleReturnFromRecord(): void {
    const dest = recordReturnPath;
    recordReturnPath = null;
    recordReturnKind = null;
    if (dest) {
      onNavigate(dest);
    } else {
      window.history.back();
    }
  }

  function handleOpenTaskFromTable(taskUid: string): void {
    recordReturnPath = null;
    recordReturnKind = null;
    onNavigate(`/projects/${encodeURIComponent(projectUid)}/tasks/${encodeURIComponent(taskUid)}`);
  }

  $effect(() => {
    if (activeSubTab === "tasks" && !TasksWorkspaceComp) {
      void import("../tasks/TasksWorkspace.svelte")
        .then((m) => {
          TasksWorkspaceComp = m.default;
        })
        .catch(() => {});
    } else if (activeSubTab === "progress" && !ProgressViewComp) {
      void import("../progress/ProgressView.svelte")
        .then((m) => {
          ProgressViewComp = m.default;
        })
        .catch(() => {});
    } else if (activeSubTab === "activity" && !ActivityViewComp) {
      void import("../activity/ActivityView.svelte")
        .then((m) => {
          ActivityViewComp = m.default;
        })
        .catch(() => {});
    } else if (activeSubTab === "files" && !FileCenterComp) {
      void import("../files/FileCenterView.svelte")
        .then((m) => {
          FileCenterComp = m.default;
        })
        .catch(() => {});
    } else if (activeSubTab === "docs" && !DocsWorkspaceComp) {
      void import("../docs/DocsWorkspace.svelte")
        .then((m) => {
          DocsWorkspaceComp = m.default;
        })
        .catch(() => {});
    } else if (activeSubTab === "tables" && !TablesWorkspaceComp) {
      void import("../tables/TablesWorkspace.svelte")
        .then((m) => {
          TablesWorkspaceComp = m.default;
        })
        .catch(() => {});
    }
  });

  const canEditLayout = $derived(
    project?.my_role === "project_admin" && project?.status === "active" && !previewMode,
  );

  function formatErr(err: unknown): string {
    if (err && typeof err === "object" && "message_id" in err) {
      return t((err as ApiError).message_id);
    }
    return t("system.error.internal");
  }

  function kindTitle(kind: HomeModule["kind"]): string {
    return t(`project.home.mod_${kind}`);
  }

  async function loadAll(): Promise<void> {
    loading = true;
    notFound = false;
    errorMsg = null;
    try {
      const [pRes, hRes] = await Promise.all([
        apiRequest<{ project: ProjectDetail }>(`/api/v1/projects/${encodeURIComponent(projectUid)}`),
        apiRequest<{ modules: HomeModule[]; collapsed_ids: string[] }>(
          `/api/v1/projects/${encodeURIComponent(projectUid)}/home`,
        ),
      ]);
      project = pRes.project;
      modules = hRes.modules;
      collapsedIds = hRes.collapsed_ids;
    } catch (e) {
      const status = e && typeof e === "object" && "status" in e ? (e as ApiError).status : 0;
      if (status === 404 || status === 403) {
        project = null;
        notFound = true;
      } else {
        errorMsg = formatErr(e);
      }
    } finally {
      loading = false;
    }
  }

  function addModule(): void {
    const id = `mod-${newModKind}-${Date.now()}-${Math.random().toString(16).slice(2, 6)}`;
    modules = [
      ...modules,
      {
        module_id: id,
        kind: newModKind,
        config_label: newModLabel.trim() || "custom",
        width: "half",
      },
    ];
    newModLabel = "";
  }

  function removeModule(moduleId: string): void {
    modules = modules.filter((m) => m.module_id !== moduleId);
  }

  function toggleWidth(moduleId: string): void {
    modules = modules.map((m) =>
      m.module_id === moduleId ? { ...m, width: m.width === "full" ? "half" : "full" } : m,
    );
  }

  function handleDragOver(ev: DragEvent): void {
    if (canEditLayout) ev.preventDefault();
  }

  function handleDrop(idx: number): void {
    if (canEditLayout && dragIndex !== null) {
      reorderModule(dragIndex, idx);
      dragIndex = null;
    }
  }

  function reorderModule(from: number, to: number): void {
    if (to < 0 || to >= modules.length || from === to) return;
    const next = [...modules];
    const [item] = next.splice(from, 1);
    if (!item) return;
    next.splice(to, 0, item);
    modules = next;
  }

  async function saveLayout(): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest(`/api/v1/projects/${encodeURIComponent(projectUid)}/home`, {
        method: "POST",
        csrf: true,
        body: { modules },
      });
      infoMsg = t("project.home.saved");
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function resetLayout(): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      const res = await apiRequest<{ modules: HomeModule[] }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/home/reset`,
        { method: "POST", csrf: true },
      );
      modules = res.modules;
      infoMsg = t("project.home.saved");
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function toggleCollapse(moduleId: string): Promise<void> {
    const isCollapsed = collapsedIds.includes(moduleId);
    const nextCollapsed = !isCollapsed;
    collapsedIds = nextCollapsed
      ? [...collapsedIds, moduleId]
      : collapsedIds.filter((id) => id !== moduleId);
    try {
      await apiRequest(`/api/v1/projects/${encodeURIComponent(projectUid)}/home/collapse`, {
        method: "POST",
        csrf: true,
        body: { module_id: moduleId, collapsed: nextCollapsed },
      });
    } catch {
      // keep optimistic state
    }
  }

  async function archiveProject(): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest(`/api/v1/projects/${encodeURIComponent(projectUid)}/archive`, {
        method: "POST",
        csrf: true,
      });
      await loadAll();
      infoMsg = t("project.lifecycle.archived_notice");
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function restoreProject(): Promise<void> {
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest(`/api/v1/projects/${encodeURIComponent(projectUid)}/restore`, {
        method: "POST",
        csrf: true,
      });
      await loadAll();
      infoMsg = t("project.lifecycle.restored_notice");
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function loadDeleteImpact(): Promise<void> {
    busy = true;
    errorMsg = null;
    try {
      const res = await apiRequest<{
        impact: { member_count: number; active_or_paused_jobs: number; retention_days: number };
      }>(`/api/v1/projects/${encodeURIComponent(projectUid)}/delete-impact`);
      deleteImpact = res.impact;
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function softDeleteProject(): Promise<void> {
    busy = true;
    errorMsg = null;
    try {
      await apiRequest(`/api/v1/projects/${encodeURIComponent(projectUid)}/delete`, {
        method: "POST",
        csrf: true,
      });
      onNavigate("/projects");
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

{#if loading}
  <ViewStateBanner {t} state="loading" />
{:else if notFound || !project}
  {#if tableRecordRoute}
    <section class="nk-card" data-testid="record-deep-link-denied">
      <h1 style="margin-top: 0;">{t("app.page.projects_title")}</h1>
      <ViewStateBanner {t} state="not_found" />
    </section>
  {:else}
    <section class="nk-card">
      <h1 style="margin-top: 0;">{t("app.page.projects_title")}</h1>
      <ViewStateBanner {t} state="not_found" />
    </section>
  {/if}
{:else}
  <section class="nk-card" data-testid="project-workspace">
    <div class="nk-row" style="justify-content: space-between; margin-bottom: 0.75rem;">
      <div>
        <h1 style="margin: 0;" data-testid="project-title">{project.name}</h1>
        {#if project.description}
          <p class="nk-muted" style="margin: 0.2rem 0 0 0;">{project.description}</p>
        {/if}
      </div>
      <div class="nk-row" style="gap: 0.4rem;">
        {#if onOpenProjectSearch}
          <button
            type="button"
            class="nk-button"
            data-testid="project-search-btn"
            onclick={() => onOpenProjectSearch?.(project!.project_uid)}
          >
            {t("search.action.project_search")}
          </button>
        {/if}
        <button
          type="button"
          class="nk-button"
          aria-expanded={aiConfigOpen}
          data-testid="open-ai-config-btn"
          onclick={toggleAiConfigPanel}
        >
          {t("ai.project_config.open_btn")}
        </button>
        <button
          type="button"
          class="nk-button"
          data-testid="open-copy-project-btn"
          onclick={toggleCopyPanel}
        >
          {t("project.copy.open_btn")}
        </button>
        {#if project.status === "archived"}
          <span class="nk-muted" data-testid="archived-badge">{t("projects.list.archived_badge")}</span>
        {/if}
      </div>
    </div>

    {#if project.status === "archived"}
      <ViewStateBanner {t} state="readonly" detail={t("project.lifecycle.archived_notice")} />
    {/if}

    {#if project.my_role === "project_admin"}
      <div class="nk-row" style="margin-bottom: 0.75rem;" data-testid="project-lifecycle-bar">
        {#if project.status === "active"}
          <button type="button" class="nk-button" disabled={busy} data-testid="archive-project-btn" onclick={() => void archiveProject()}>
            {t("project.lifecycle.archive_btn")}
          </button>
        {:else if project.status === "archived"}
          <button type="button" class="nk-button nk-button-primary" disabled={busy} data-testid="restore-project-btn" onclick={() => void restoreProject()}>
            {t("project.lifecycle.restore_btn")}
          </button>
        {/if}
        <button type="button" class="nk-button" disabled={busy} data-testid="preview-delete-btn" onclick={() => void loadDeleteImpact()}>
          {t("project.lifecycle.preview_delete")}
        </button>
        {#if deleteImpact}
          <span class="nk-muted" data-testid="delete-impact-summary">
            {t("project.lifecycle.impact_summary", {
              members: deleteImpact.member_count,
              jobs: deleteImpact.active_or_paused_jobs,
              days: deleteImpact.retention_days,
            })}
          </span>
          <button type="button" class="nk-button nk-button-danger" disabled={busy} data-testid="soft-delete-btn" onclick={() => void softDeleteProject()}>
            {t("project.lifecycle.soft_delete")}
          </button>
        {/if}
      </div>
    {/if}

    <nav aria-label={t("project.nav.label")} data-testid="project-subnav">
      <ul class="nk-nav">
        {#each subNav as item (item.id)}
          <li>
            <a
              href={`/projects/${project.project_uid}${item.suffix}`}
              class="nk-nav-link"
              aria-current={activeSubTab === item.id ? "page" : undefined}
              onclick={(e) => {
                e.preventDefault();
                onNavigate(`/projects/${project!.project_uid}${item.suffix}`);
              }}
            >
              {t(item.labelKey)}
            </a>
          </li>
        {/each}
      </ul>
    </nav>
  </section>

  {#if errorMsg}
    <div class="nk-alert-error" role="alert">{errorMsg}</div>
  {/if}
  {#if infoMsg}
    <div class="nk-alert-success" role="status" data-testid="home-layout-info">{infoMsg}</div>
  {/if}

  {#if aiConfigOpen}
    {#if ProjectAiConfigComp}
      <ProjectAiConfigComp
        {t}
        {locale}
        projectUid={project.project_uid}
        currentUserUid={userUid}
        canEdit={project.my_role === "project_admin" && project.status === "active"}
        onClose={closeAiConfigPanel}
      />
    {:else}
      <section class="nk-card" data-testid="project-ai-config-panel">
        <ViewStateBanner {t} state="loading" />
      </section>
    {/if}
  {/if}

  {#if copyOpen}
    <section class="nk-card" data-testid="copy-project-panel">
      <h2>{t("project.copy.title")}</h2>
      <p class="nk-muted" data-testid="copy-excluded-notice">{t("project.copy.excluded_notice")}</p>
      <form onsubmit={submitCopyProject} style="display: flex; flex-direction: column; gap: 0.45rem; max-width: 30rem;">
        <input class="nk-input" type="text" data-testid="copy-new-name" aria-label={t("project.copy.new_name")} bind:value={copyNewName} required />
        <label><input type="checkbox" bind:checked={copyIncludeHome} /> {t("project.copy.opt_home")}</label>
        <label><input type="checkbox" bind:checked={copyIncludeStructure} /> {t("project.copy.opt_structure")}</label>
        <label><input type="checkbox" bind:checked={copyIncludeTasks} /> {t("project.copy.opt_tasks")}</label>
        <label><input type="checkbox" bind:checked={copyIncludeDocs} /> {t("project.copy.opt_docs")}</label>
        <label><input type="checkbox" bind:checked={copyIncludeRecords} /> {t("project.copy.opt_records")}</label>
        <label><input type="checkbox" bind:checked={copyIncludeFiles} /> {t("project.copy.opt_files")}</label>
        <label><input type="checkbox" bind:checked={copyIncludeMembers} /> {t("project.copy.opt_members")}</label>
        <label><input type="checkbox" data-testid="copy-include-ai-context" bind:checked={copyIncludeAiContext} /> {t("project.copy.opt_ai_context")}</label>
        <label><input type="checkbox" data-testid="copy-include-automations" bind:checked={copyIncludeAutomations} /> {t("project.copy.opt_automations")}</label>
        <div class="nk-row" style="gap: 0.4rem;">
          <button type="submit" class="nk-button nk-button-primary" disabled={busy} data-testid="copy-project-submit">
            {t("project.copy.submit")}
          </button>
          <button type="button" class="nk-button" onclick={() => (copyOpen = false)}>
            {t("app.tools.close")}
          </button>
        </div>
      </form>
    </section>
  {/if}

  {#if activeSubTab === "home"}
    {#if project.my_role === "project_admin" && project.status === "active"}
      <section class="nk-card" data-testid="home-editor-bar">
        <div class="nk-row">
          <select class="nk-input" style="max-width: 12rem;" aria-label={t("project.home.add_module")} bind:value={newModKind} data-testid="add-mod-kind">
            <option value="overview">{t("project.home.mod_overview")}</option>
            <option value="tasks">{t("project.home.mod_tasks")}</option>
            <option value="docs">{t("project.home.mod_docs")}</option>
            <option value="tables">{t("project.home.mod_tables")}</option>
            <option value="files">{t("project.home.mod_files")}</option>
            <option value="progress_activity">{t("project.home.mod_progress_activity")}</option>
            <option value="ai_summary">{t("project.home.mod_ai_summary")}</option>
          </select>
          <input
            class="nk-input"
            style="max-width: 14rem;"
            type="text"
            aria-label={t("project.home.config_label")}
            placeholder={t("project.home.config_label")}
            data-testid="add-mod-label"
            bind:value={newModLabel}
          />
          <button type="button" class="nk-button" data-testid="add-mod-btn" onclick={addModule}>
            {t("project.home.add_module")}
          </button>
          <button
            type="button"
            class="nk-button"
            aria-pressed={previewMode}
            data-testid="toggle-preview-btn"
            onclick={() => (previewMode = !previewMode)}
          >
            {previewMode ? t("project.home.preview_off") : t("project.home.preview_on")}
          </button>
          <button type="button" class="nk-button nk-button-primary" disabled={busy} data-testid="save-layout-btn" onclick={() => void saveLayout()}>
            {t("project.home.save_layout")}
          </button>
          <button type="button" class="nk-button" disabled={busy} data-testid="reset-layout-btn" onclick={() => void resetLayout()}>
            {t("project.home.reset_layout")}
          </button>
          <input
            class="nk-input"
            style="max-width: 12rem;"
            type="text"
            aria-label={t("project.template.home_name")}
            placeholder={t("project.template.home_name")}
            data-testid="home-template-name"
            bind:value={homeTplName}
          />
          <button type="button" class="nk-button" disabled={busy || !homeTplName.trim()} data-testid="save-home-template-btn" onclick={() => void saveAsHomeTemplate()}>
            {t("project.template.save_home_btn")}
          </button>
        </div>
      </section>
    {/if}

    <div class="nk-home-grid" data-testid="home-module-grid">
      {#each modules as mod, idx (mod.module_id)}
        {@const collapsed = collapsedIds.includes(mod.module_id)}
        <article
          class={`nk-card ${mod.width === "full" ? "span-full" : ""}`}
          style="margin-bottom: 0;"
          draggable={canEditLayout}
          ondragstart={() => (dragIndex = idx)}
          ondragover={handleDragOver}
          ondrop={() => handleDrop(idx)}
          data-testid={`home-mod-${mod.module_id}`}
          data-width={mod.width}
        >
          <div class="nk-row" style="justify-content: space-between; margin-bottom: 0.5rem;">
            <div>
              <strong>{kindTitle(mod.kind)}</strong>
              <span class="nk-muted"> · {mod.config_label}</span>
            </div>
            <div class="nk-row">
              <button
                type="button"
                class="nk-button"
                aria-expanded={!collapsed}
                data-testid={`collapse-${mod.module_id}`}
                onclick={() => void toggleCollapse(mod.module_id)}
              >
                {collapsed ? t("project.home.expand") : t("project.home.collapse")}
              </button>
              {#if canEditLayout}
                <button
                  type="button"
                  class="nk-button"
                  data-testid={`width-${mod.module_id}`}
                  onclick={() => toggleWidth(mod.module_id)}
                >
                  {mod.width === "full" ? t("project.home.width_half") : t("project.home.width_full")}
                </button>
                <button
                  type="button"
                  class="nk-button"
                  disabled={idx === 0}
                  onclick={() => reorderModule(idx, idx - 1)}
                >
                  {t("projects.view.move_up")}
                </button>
                <button
                  type="button"
                  class="nk-button"
                  disabled={idx === modules.length - 1}
                  onclick={() => reorderModule(idx, idx + 1)}
                >
                  {t("projects.view.move_down")}
                </button>
                <button
                  type="button"
                  class="nk-button nk-button-danger"
                  data-testid={`remove-${mod.module_id}`}
                  onclick={() => removeModule(mod.module_id)}
                >
                  {t("project.home.remove_module")}
                </button>
              {/if}
            </div>
          </div>
          {#if !collapsed}
            <HomeModuleBody
              {t}
              projectUid={project.project_uid}
              projectDescription={project.description}
              canWrite={project.my_role !== "viewer" && project.status === "active"}
              {canEditLayout}
              {mod}
              onUpdateModule={(updated) => {
                modules = modules.map((m) => (m.module_id === updated.module_id ? updated : m));
              }}
              {onNavigate}
            />
          {/if}
        </article>
      {/each}
    </div>
  {:else if activeSubTab === "tasks"}
    <section data-testid="project-tab-tasks">
      {#if TasksWorkspaceComp}
        <TasksWorkspaceComp
          {t}
          {locale}
          projectUid={project.project_uid}
          initialTaskUid={taskRouteUid}
          onOpenRecord={handleOpenRecordFromTask}
        />
      {:else}
        <ViewStateBanner {t} state="loading" />
      {/if}
    </section>
  {:else if activeSubTab === "progress"}
    <section data-testid="project-tab-progress">
      {#if ProgressViewComp}
        <ProgressViewComp
          {t}
          projectUid={project.project_uid}
          canEditMeta={project.my_role === "project_admin" && project.status === "active"}
          {onNavigate}
        />
      {:else}
        <ViewStateBanner {t} state="loading" />
      {/if}
    </section>
  {:else if activeSubTab === "files"}
    <section data-testid="project-tab-files">
      {#if FileCenterComp}
        <FileCenterComp
          {t}
          projectUid={project.project_uid}
          canWrite={project.my_role !== "viewer" && project.status === "active"}
        />
      {:else}
        <ViewStateBanner {t} state="loading" />
      {/if}
    </section>
  {:else if activeSubTab === "docs"}
    <section data-testid="project-tab-docs">
      {#if DocsWorkspaceComp}
        <DocsWorkspaceComp
          {t}
          {locale}
          {userUid}
          projectUid={project.project_uid}
          canWrite={project.my_role !== "viewer" && project.status === "active"}
          isProjectAdmin={project.my_role === "project_admin" && project.status === "active"}
          {onNavigate}
        />
      {:else}
        <ViewStateBanner {t} state="loading" />
      {/if}
    </section>
  {:else if activeSubTab === "tables"}
    <section data-testid="project-tab-tables">
      {#if TablesWorkspaceComp}
        <TablesWorkspaceComp
          {t}
          {locale}
          {userUid}
          projectUid={project.project_uid}
          canWrite={project.my_role !== "viewer" && project.status === "active"}
          isProjectAdmin={project.my_role === "project_admin" && project.status === "active"}
          initialTableUid={tableRecordRoute?.tableUid ?? null}
          initialRecordUid={tableRecordRoute?.recordUid ?? null}
          returnPath={recordReturnPath}
          returnKind={recordReturnKind}
          {onNavigate}
          onReturnToOrigin={handleReturnFromRecord}
          onOpenTask={handleOpenTaskFromTable}
        />
      {:else}
        <ViewStateBanner {t} state="loading" />
      {/if}
    </section>
  {:else if activeSubTab === "activity"}
    <section data-testid="project-tab-activity">
      {#if ActivityViewComp}
        <ActivityViewComp {t} projectUid={project.project_uid} {onNavigate} />
      {:else}
        <ViewStateBanner {t} state="loading" />
      {/if}
    </section>
  {:else}
    <section class="nk-card" data-testid={`project-tab-${activeSubTab}`}>
      <ViewStateBanner {t} state="empty" detail={t("project.home.module_unconnected")} />
    </section>
  {/if}
{/if}

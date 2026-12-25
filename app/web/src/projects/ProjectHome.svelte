<script lang="ts">
  import { onMount, type Component } from "svelte";
  import { apiRequest } from "../api/client";
  import type { ApiError, ProjectDetailDto, Translator } from "../contracts/types";
  import type { Locale } from "../i18n/index";
  import ActionMenu, { type ActionMenuItem } from "../ui/ActionMenu.svelte";
  import Icon, { type IconName } from "../ui/Icon.svelte";
  import { liquidGlass, spotlight } from "../ui/liquidGlass";
  import { parseProjectSubRoute } from "../ui/route.svelte";
  import SlideDrawer from "../ui/SlideDrawer.svelte";
  import ViewStateBanner from "../ui/ViewStateBanner.svelte";
  import HomeModuleBody, { type HomeModuleData } from "./HomeModuleBody.svelte";

  export type HomeModule = HomeModuleData;

  interface TasksWorkspaceProps {
    t: Translator;
    locale?: Locale;
    projectUid: string;
    initialTaskUid?: string | null;
    onNavigate?: (path: string) => void;
    onOpenRecord?: (deepLink: string, fromTaskUid: string) => void;
  }

  interface DocsWorkspaceProps {
    t: Translator;
    locale: Locale;
    projectUid: string;
    userUid: string;
    canWrite: boolean;
    isProjectAdmin: boolean;
    initialDocUid?: string | null;
    onNavigate?: (path: string) => void;
  }

  interface TablesWorkspaceProps {
    t: Translator;
    locale?: Locale;
    userUid?: string;
    projectUid: string;
    canWrite?: boolean;
    isProjectAdmin?: boolean;
    initialTableUid?: string | null;
    initialRecordUid?: string | null;
    initialWorkbookUid?: string | null;
    returnPath?: string | null;
    returnKind?: "task" | "other" | null;
    onNavigate?: (path: string) => void;
    onReturnToOrigin?: () => void;
    onOpenTask?: (taskUid: string) => void;
  }

  type ProgressViewComponent = typeof import("../progress/ProgressView.svelte").default;
  type ActivityViewComponent = typeof import("../activity/ActivityView.svelte").default;
  type FileCenterComponent = typeof import("../files/FileCenterView.svelte").default;
  type ProjectAiConfigComponent = typeof import("../ai/ProjectAiConfigPanel.svelte").default;

  let {
    t,
    locale = "zh-CN",
    userUid = "",
    projectUid,
    routePath,
    routeSearch = "",
    onNavigate,
    onOpenProjectSearch,
  }: {
    t: Translator;
    locale?: Locale;
    userUid?: string;
    projectUid: string;
    routePath: string;
    routeSearch?: string;
    onNavigate: (path: string) => void;
    onOpenProjectSearch?: (projectUid: string) => void;
  } = $props();

  let project = $state<ProjectDetailDto | null>(null);
  let modules = $state<HomeModule[]>([]);
  let collapsedIds = $state<string[]>([]);
  let loading = $state(true);
  let notFound = $state(false);
  let busy = $state(false);
  let editingLayout = $state(false);
  let previewMode = $state(false);
  let errorMsg = $state<string | null>(null);
  let infoMsg = $state<string | null>(null);

  let TasksWorkspaceComp = $state<Component<TasksWorkspaceProps> | null>(null);
  let ProgressViewComp = $state<ProgressViewComponent | null>(null);
  let ActivityViewComp = $state<ActivityViewComponent | null>(null);
  let FileCenterComp = $state<FileCenterComponent | null>(null);
  let DocsWorkspaceComp = $state<Component<DocsWorkspaceProps> | null>(null);
  let TablesWorkspaceComp = $state<Component<TablesWorkspaceProps> | null>(null);
  let ProjectAiConfigComp = $state<ProjectAiConfigComponent | null>(null);
  let aiConfigOpen = $state(false);

  // Add module & template controls (shown only when editingLayout)
  let newModKind = $state<HomeModule["kind"]>("tables");
  let newModLabel = $state("");
  let homeTplName = $state("");

  // Copy project modal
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

  // Delete project modal
  let deleteModalOpen = $state(false);
  let deleteImpact = $state<{
    member_count: number;
    active_or_paused_jobs: number;
    retention_days: number;
  } | null>(null);

  let dragIndex = $state<number | null>(null);

  const subNav: ReadonlyArray<{
    id: "home" | "tasks" | "docs" | "tables" | "files" | "progress" | "activity";
    suffix: string;
    labelKey: string;
    icon: IconName;
  }> = [
    { id: "home", suffix: "", labelKey: "project.nav.home", icon: "grid" },
    { id: "tasks", suffix: "/tasks", labelKey: "project.nav.tasks", icon: "check-square" },
    { id: "docs", suffix: "/docs", labelKey: "project.nav.docs", icon: "doc" },
    { id: "tables", suffix: "/tables", labelKey: "project.nav.tables", icon: "table" },
    { id: "files", suffix: "/files", labelKey: "project.nav.files", icon: "file" },
    { id: "progress", suffix: "/progress", labelKey: "project.nav.progress", icon: "progress" },
    { id: "activity", suffix: "/activity", labelKey: "project.nav.activity", icon: "activity" },
  ];

  function moduleKindIcon(kind: HomeModule["kind"]): IconName {
    switch (kind) {
      case "overview":
        return "info";
      case "tasks":
        return "check-square";
      case "docs":
        return "doc";
      case "tables":
        return "table";
      case "files":
        return "file";
      case "progress_activity":
        return "progress";
      case "ai_summary":
        return "sparkles";
    }
  }

  const parsedSubRoute = $derived.by(() => {
    const effectiveSearch =
      routeSearch || (typeof window !== "undefined" ? window.location.search : "");
    return parseProjectSubRoute(projectUid, routePath, effectiveSearch);
  });

  const activeSubTab = $derived(parsedSubRoute.subTab);
  const isRecordDeepLink = $derived(
    Boolean(parsedSubRoute.tableUid && parsedSubRoute.recordUid),
  );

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
          TasksWorkspaceComp = m.default as unknown as Component<TasksWorkspaceProps>;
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
          DocsWorkspaceComp = m.default as unknown as Component<DocsWorkspaceProps>;
        })
        .catch(() => {});
    } else if (activeSubTab === "tables" && !TablesWorkspaceComp) {
      void import("../tables/TablesWorkspace.svelte")
        .then((m) => {
          TablesWorkspaceComp = m.default as unknown as Component<TablesWorkspaceProps>;
        })
        .catch(() => {});
    }
  });

  const isAdminActive = $derived(
    project?.my_role === "project_admin" && project?.status === "active",
  );

  const canEditLayout = $derived(isAdminActive && editingLayout && !previewMode);

  const projectMoreItems = $derived.by((): ActionMenuItem[] => {
    if (!project) return [];
    const items: ActionMenuItem[] = [
      {
        id: "ai-config",
        label: t("ai.project_config.open_btn"),
        icon: "sparkles",
        testid: "open-ai-config-btn",
        onSelect: () => toggleAiConfigPanel(),
      },
      {
        id: "copy-project",
        label: t("project.copy.open_btn"),
        icon: "copy",
        testid: "open-copy-project-btn",
        onSelect: () => openCopyModal(),
      },
    ];

    if (isAdminActive && activeSubTab === "home") {
      items.push({
        id: "customize-home",
        label: editingLayout ? t("project.home.done_editing") : t("project.home.customize"),
        icon: "sliders",
        active: editingLayout,
        dividerBefore: true,
        testid: "toggle-home-edit-menu-btn",
        onSelect: () => {
          editingLayout = !editingLayout;
          if (!editingLayout) previewMode = false;
        },
      });
    }

    if (project.my_role === "project_admin") {
      if (project.status === "active") {
        items.push({
          id: "archive",
          label: t("project.lifecycle.archive_btn"),
          icon: "archive",
          disabled: busy,
          dividerBefore: true,
          testid: "archive-project-btn",
          onSelect: () => void archiveProject(),
        });
      } else if (project.status === "archived") {
        items.push({
          id: "restore",
          label: t("project.lifecycle.restore_btn"),
          icon: "refresh",
          disabled: busy,
          dividerBefore: true,
          testid: "restore-project-btn",
          onSelect: () => void restoreProject(),
        });
      }
      items.push({
        id: "delete",
        label: t("project.lifecycle.preview_delete"),
        icon: "trash",
        danger: true,
        disabled: busy,
        testid: "preview-delete-btn",
        onSelect: () => void openDeleteModal(),
      });
    }
    return items;
  });

  function formatErr(err: unknown): string {
    if (err && typeof err === "object" && "message_id" in err) {
      return t((err as ApiError).message_id);
    }
    return t("system.error.internal");
  }

  function kindTitle(kind: HomeModule["kind"]): string {
    return t(`project.home.mod_${kind}`);
  }

  function shouldShowCustomLabel(label: string): boolean {
    const trimmed = label.trim().toLowerCase();
    return trimmed.length > 0 && trimmed !== "default" && trimmed !== "custom";
  }

  async function loadAll(): Promise<void> {
    loading = true;
    notFound = false;
    errorMsg = null;
    try {
      const [pRes, hRes] = await Promise.all([
        apiRequest<{ project: ProjectDetailDto }>(
          `/api/v1/projects/${encodeURIComponent(projectUid)}`,
        ),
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

  function openCopyModal(): void {
    copyOpen = true;
    if (!copyNewName && project) {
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
      editingLayout = false;
      previewMode = false;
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
      editingLayout = false;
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

  async function openDeleteModal(): Promise<void> {
    deleteModalOpen = true;
    deleteImpact = null;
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
      deleteModalOpen = false;
      onNavigate("/projects");
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  function handleWindowKeydown(ev: KeyboardEvent): void {
    if (ev.key !== "Escape") return;
    if (deleteModalOpen) {
      ev.preventDefault();
      deleteModalOpen = false;
    } else if (copyOpen) {
      ev.preventDefault();
      copyOpen = false;
    }
  }

  onMount(() => {
    void loadAll();
  });
</script>

<svelte:window onkeydown={handleWindowKeydown} />

{#if loading}
  <ViewStateBanner {t} state="loading" />
{:else if notFound || !project}
  <section
    class="liquid-glass nk-proj-notfound nk-materialize"
    use:liquidGlass
    data-testid={isRecordDeepLink ? "record-deep-link-denied" : undefined}
  >
    <h1 style="margin-top: 0; font-size: 1.2rem;">{t("app.page.projects_title")}</h1>
    <ViewStateBanner {t} state="not_found" />
  </section>
{:else}
  <div class="nk-proj-shell" data-testid="project-workspace">
    <!-- Slim Single-Row Sweeping Liquid Glass Project Header -->
    <header
      class="liquid-glass nk-spotlight nk-proj-header nk-materialize"
      style={`--proj-accent: ${project.color || "#38bdf8"};`}
      use:liquidGlass
      use:spotlight
    >
      <div class="nk-proj-header-left">
        <button
          type="button"
          class="nk-icon-btn nk-icon-btn--sm"
          aria-label={t("app.nav.projects")}
          title={t("app.nav.projects")}
          onclick={() => onNavigate("/projects")}
        >
          <Icon name="arrow-left" size={15} />
        </button>
        <span
          class="nk-proj-dot"
          style={`background: ${project.color || "#38bdf8"};`}
          aria-hidden="true"
        ></span>
        <h1 class="nk-proj-title" data-testid="project-title" title={project.description || project.name}>
          {project.name}
        </h1>
        {#if project.status === "archived"}
          <span class="nk-badge nk-badge--warn" data-testid="archived-badge">
            {t("projects.list.archived_badge")}
          </span>
        {/if}
      </div>

      <nav class="nk-proj-subnav" aria-label={t("project.nav.label")} data-testid="project-subnav">
        <ul class="nk-proj-subnav-list">
          {#each subNav as item (item.id)}
            <li>
              <a
                href={`/projects/${project.project_uid}${item.suffix}`}
                class={`nk-proj-tab ${activeSubTab === item.id ? "is-active" : ""}`}
                aria-current={activeSubTab === item.id ? "page" : undefined}
                onclick={(e) => {
                  e.preventDefault();
                  onNavigate(`/projects/${project!.project_uid}${item.suffix}`);
                }}
              >
                <Icon name={item.icon} size={14} />
                <span>{t(item.labelKey)}</span>
              </a>
            </li>
          {/each}
        </ul>
      </nav>

      <div class="nk-proj-header-actions">
        {#if onOpenProjectSearch}
          <button
            type="button"
            class="nk-icon-btn nk-icon-btn--sm"
            aria-label={t("search.action.project_search")}
            title={t("search.action.project_search")}
            data-testid="project-search-btn"
            onclick={() => onOpenProjectSearch?.(project!.project_uid)}
          >
            <Icon name="search" size={15} />
          </button>
        {/if}

        <ActionMenu
          items={projectMoreItems}
          {t}
          label={t("project.more.label")}
          testid="project-more-btn"
          compact
        />
      </div>
    </header>

    {#if project.status === "archived"}
      <ViewStateBanner {t} state="readonly" detail={t("project.lifecycle.archived_notice")} />
    {/if}

    {#if errorMsg}
      <div class="nk-alert-error" role="alert">{errorMsg}</div>
    {/if}
    {#if infoMsg}
      <div class="nk-alert-success" role="status" data-testid="home-layout-info">{infoMsg}</div>
    {/if}

    <!-- Slide-over Liquid Glass AI Project Config Drawer -->
    <SlideDrawer
      bind:open={aiConfigOpen}
      {t}
      title={t("ai.project_config.open_btn")}
      subtitle={project.name}
      width="34rem"
      closeLabel={t("app.tools.close")}
      testid="project-ai-config-drawer"
      onClose={closeAiConfigPanel}
    >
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
        <ViewStateBanner {t} state="loading" />
      {/if}
    </SlideDrawer>

    <!-- Copy Project Modal -->
    {#if copyOpen}
      <div
        class="liquid-glass-scrim nk-proj-modal-scrim"
        role="presentation"
        onclick={(ev) => {
          if (ev.target === ev.currentTarget) copyOpen = false;
        }}
      >
        <div
          class="liquid-glass liquid-glass--modal nk-proj-modal nk-materialize"
          use:liquidGlass
          role="dialog"
          aria-modal="true"
          aria-labelledby="nk-copy-modal-title"
          data-testid="copy-project-panel"
        >
          <div class="nk-proj-modal-head">
            <h2 id="nk-copy-modal-title">{t("project.copy.title")}</h2>
            <button
              type="button"
              class="nk-icon-btn nk-icon-btn--sm"
              aria-label={t("app.tools.close")}
              onclick={() => (copyOpen = false)}
            >
              <Icon name="close" size={15} />
            </button>
          </div>
          <p class="nk-muted" style="margin: 0 0 0.75rem 0;" data-testid="copy-excluded-notice">
            {t("project.copy.excluded_notice")}
          </p>
          <form class="nk-proj-copy-form" onsubmit={submitCopyProject}>
            <input
              class="nk-input"
              type="text"
              data-testid="copy-new-name"
              aria-label={t("project.copy.new_name")}
              bind:value={copyNewName}
              required
            />
            <div class="nk-proj-copy-grid">
              <label class="nk-proj-check"><input type="checkbox" bind:checked={copyIncludeHome} /> <span>{t("project.copy.opt_home")}</span></label>
              <label class="nk-proj-check"><input type="checkbox" bind:checked={copyIncludeStructure} /> <span>{t("project.copy.opt_structure")}</span></label>
              <label class="nk-proj-check"><input type="checkbox" bind:checked={copyIncludeTasks} /> <span>{t("project.copy.opt_tasks")}</span></label>
              <label class="nk-proj-check"><input type="checkbox" bind:checked={copyIncludeDocs} /> <span>{t("project.copy.opt_docs")}</span></label>
              <label class="nk-proj-check"><input type="checkbox" bind:checked={copyIncludeRecords} /> <span>{t("project.copy.opt_records")}</span></label>
              <label class="nk-proj-check"><input type="checkbox" bind:checked={copyIncludeFiles} /> <span>{t("project.copy.opt_files")}</span></label>
              <label class="nk-proj-check"><input type="checkbox" bind:checked={copyIncludeMembers} /> <span>{t("project.copy.opt_members")}</span></label>
              <label class="nk-proj-check"><input type="checkbox" data-testid="copy-include-ai-context" bind:checked={copyIncludeAiContext} /> <span>{t("project.copy.opt_ai_context")}</span></label>
              <label class="nk-proj-check"><input type="checkbox" data-testid="copy-include-automations" bind:checked={copyIncludeAutomations} /> <span>{t("project.copy.opt_automations")}</span></label>
            </div>
            <div class="nk-proj-modal-footer">
              <button type="button" class="nk-button" onclick={() => (copyOpen = false)}>
                {t("app.tools.close")}
              </button>
              <button type="submit" class="nk-button nk-button-primary liquid-glass-primary" disabled={busy} data-testid="copy-project-submit">
                {t("project.copy.submit")}
              </button>
            </div>
          </form>
        </div>
      </div>
    {/if}

    <!-- Delete Project Confirmation Modal -->
    {#if deleteModalOpen}
      <div
        class="liquid-glass-scrim nk-proj-modal-scrim"
        role="presentation"
        onclick={(ev) => {
          if (ev.target === ev.currentTarget) deleteModalOpen = false;
        }}
      >
        <div
          class="liquid-glass liquid-glass--modal nk-proj-modal nk-materialize"
          use:liquidGlass
          role="dialog"
          aria-modal="true"
          aria-labelledby="nk-del-modal-title"
          data-testid="project-delete-modal"
        >
          <div class="nk-proj-modal-head">
            <h2 id="nk-del-modal-title">{t("project.lifecycle.delete_confirm_title")}</h2>
            <button
              type="button"
              class="nk-icon-btn nk-icon-btn--sm"
              aria-label={t("app.tools.close")}
              onclick={() => (deleteModalOpen = false)}
            >
              <Icon name="close" size={15} />
            </button>
          </div>
          {#if deleteImpact}
            <p class="nk-muted" style="margin: 0 0 1rem 0;" data-testid="delete-impact-summary">
              {t("project.lifecycle.impact_summary", {
                members: deleteImpact.member_count,
                jobs: deleteImpact.active_or_paused_jobs,
                days: deleteImpact.retention_days,
              })}
            </p>
          {:else}
            <p class="nk-muted" style="margin: 0 0 1rem 0;">{t("ui.state.loading")}</p>
          {/if}
          <div class="nk-proj-modal-footer">
            <button type="button" class="nk-button" onclick={() => (deleteModalOpen = false)}>
              {t("app.tools.close")}
            </button>
            <button
              type="button"
              class="nk-button nk-button-danger"
              disabled={busy || !deleteImpact}
              data-testid="soft-delete-btn"
              onclick={() => void softDeleteProject()}
            >
              <Icon name="trash" size={14} />
              <span>{t("project.lifecycle.soft_delete")}</span>
            </button>
          </div>
        </div>
      </div>
    {/if}

    <!-- Sub-tab content -->
    {#if activeSubTab === "home"}
      {#if isAdminActive}
        <div class="nk-home-bar">
          {#if project.description}
            <p class="nk-muted nk-home-desc">{project.description}</p>
          {:else}
            <span></span>
          {/if}
          <button
            type="button"
            class={`nk-btn-ghost nk-home-edit-toggle ${editingLayout ? "is-active" : ""}`}
            data-testid="toggle-home-edit-btn"
            onclick={() => {
              editingLayout = !editingLayout;
              if (!editingLayout) previewMode = false;
            }}
          >
            <Icon name="sliders" size={14} />
            <span>{editingLayout ? t("project.home.done_editing") : t("project.home.customize")}</span>
          </button>
        </div>

        {#if editingLayout}
          <section class="liquid-glass nk-proj-editor-bar nk-materialize" use:liquidGlass data-testid="home-editor-bar">
            <div class="nk-proj-editor-group">
              <select class="nk-input nk-proj-editor-select" aria-label={t("project.home.add_module")} bind:value={newModKind} data-testid="add-mod-kind">
                <option value="overview">{t("project.home.mod_overview")}</option>
                <option value="tasks">{t("project.home.mod_tasks")}</option>
                <option value="docs">{t("project.home.mod_docs")}</option>
                <option value="tables">{t("project.home.mod_tables")}</option>
                <option value="files">{t("project.home.mod_files")}</option>
                <option value="progress_activity">{t("project.home.mod_progress_activity")}</option>
                <option value="ai_summary">{t("project.home.mod_ai_summary")}</option>
              </select>
              <input
                class="nk-input nk-proj-editor-input"
                type="text"
                aria-label={t("project.home.config_label")}
                placeholder={t("project.home.config_label")}
                data-testid="add-mod-label"
                bind:value={newModLabel}
              />
              <button type="button" class="nk-button nk-proj-mini-btn" data-testid="add-mod-btn" onclick={addModule}>
                <Icon name="plus" size={14} />
                <span>{t("project.home.add_module")}</span>
              </button>
            </div>

            <div class="nk-proj-editor-group">
              <button
                type="button"
                class="nk-button nk-proj-mini-btn"
                aria-pressed={previewMode}
                data-testid="toggle-preview-btn"
                onclick={() => (previewMode = !previewMode)}
              >
                {previewMode ? t("project.home.preview_off") : t("project.home.preview_on")}
              </button>
              <button type="button" class="nk-button nk-button-primary liquid-glass-primary nk-proj-mini-btn" disabled={busy} data-testid="save-layout-btn" onclick={() => void saveLayout()}>
                <Icon name="check" size={14} />
                <span>{t("project.home.save_layout")}</span>
              </button>
              <button type="button" class="nk-button nk-proj-mini-btn" disabled={busy} data-testid="reset-layout-btn" onclick={() => void resetLayout()}>
                <Icon name="refresh" size={14} />
                <span>{t("project.home.reset_layout")}</span>
              </button>
            </div>

            <div class="nk-proj-editor-group">
              <input
                class="nk-input nk-proj-editor-input"
                type="text"
                aria-label={t("project.template.home_name")}
                placeholder={t("project.template.home_name")}
                data-testid="home-template-name"
                bind:value={homeTplName}
              />
              <button type="button" class="nk-button nk-proj-mini-btn" disabled={busy || !homeTplName.trim()} data-testid="save-home-template-btn" onclick={() => void saveAsHomeTemplate()}>
                <Icon name="layers" size={14} />
                <span>{t("project.template.save_home_btn")}</span>
              </button>
            </div>
          </section>
        {/if}
      {:else if project.description}
        <p class="nk-muted nk-home-desc">{project.description}</p>
      {/if}

      <div class="nk-home-grid" data-testid="home-module-grid">
        {#each modules as mod, idx (mod.module_id)}
          {@const collapsed = collapsedIds.includes(mod.module_id)}
          <article
            class={`liquid-glass liquid-glass--hover nk-spotlight nk-stagger nk-home-mod ${mod.width === "full" ? "span-full" : ""} ${dragIndex === idx ? "is-dragging" : ""}`}
            style={`--stagger-i: ${Math.min(idx, 8)};`}
            use:liquidGlass
            use:spotlight
            draggable={canEditLayout}
            ondragstart={() => (dragIndex = idx)}
            ondragend={() => (dragIndex = null)}
            ondragover={handleDragOver}
            ondrop={() => handleDrop(idx)}
            data-testid={`home-mod-${mod.module_id}`}
            data-width={mod.width}
          >
            <div class="nk-home-mod-head">
              <div class="nk-home-mod-title">
                <span class={`nk-home-mod-icon ${mod.kind === "ai_summary" ? "is-ai" : ""}`} aria-hidden="true">
                  <Icon name={moduleKindIcon(mod.kind)} size={15} />
                </span>
                <strong>{kindTitle(mod.kind)}</strong>
                {#if shouldShowCustomLabel(mod.config_label)}
                  <span class="nk-muted nk-home-mod-label">· {mod.config_label}</span>
                {/if}
              </div>
              <div class="nk-home-mod-controls">
                {#if canEditLayout}
                  <button
                    type="button"
                    class="nk-btn-ghost nk-proj-mini-btn"
                    data-testid={`width-${mod.module_id}`}
                    onclick={() => toggleWidth(mod.module_id)}
                  >
                    {mod.width === "full" ? t("project.home.width_half") : t("project.home.width_full")}
                  </button>
                  <button
                    type="button"
                    class="nk-icon-btn nk-icon-btn--sm"
                    disabled={idx === 0}
                    aria-label={t("projects.view.move_up")}
                    title={t("projects.view.move_up")}
                    onclick={() => reorderModule(idx, idx - 1)}
                  >
                    <Icon name="arrow-up" size={13} />
                  </button>
                  <button
                    type="button"
                    class="nk-icon-btn nk-icon-btn--sm"
                    disabled={idx === modules.length - 1}
                    aria-label={t("projects.view.move_down")}
                    title={t("projects.view.move_down")}
                    onclick={() => reorderModule(idx, idx + 1)}
                  >
                    <Icon name="arrow-down" size={13} />
                  </button>
                  <button
                    type="button"
                    class="nk-icon-btn nk-icon-btn--sm nk-mod-remove-btn"
                    aria-label={t("project.home.remove_module")}
                    title={t("project.home.remove_module")}
                    data-testid={`remove-${mod.module_id}`}
                    onclick={() => removeModule(mod.module_id)}
                  >
                    <Icon name="trash" size={13} />
                  </button>
                {/if}
                <button
                  type="button"
                  class="nk-icon-btn nk-icon-btn--sm"
                  aria-expanded={!collapsed}
                  aria-label={collapsed ? t("project.home.expand") : t("project.home.collapse")}
                  title={collapsed ? t("project.home.expand") : t("project.home.collapse")}
                  data-testid={`collapse-${mod.module_id}`}
                  onclick={() => void toggleCollapse(mod.module_id)}
                >
                  <Icon name={collapsed ? "chevron-down" : "chevron-up"} size={14} />
                </button>
              </div>
            </div>
            {#if !collapsed}
              <div class="nk-home-mod-body">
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
              </div>
            {/if}
          </article>
        {/each}
      </div>
    {:else if activeSubTab === "tasks"}
      <section class="nk-proj-embed nk-fade-slide-in" data-testid="project-tab-tasks">
        {#if TasksWorkspaceComp}
          <TasksWorkspaceComp
            {t}
            {locale}
            projectUid={project.project_uid}
            initialTaskUid={parsedSubRoute.taskUid}
            {onNavigate}
            onOpenRecord={handleOpenRecordFromTask}
          />
        {:else}
          <ViewStateBanner {t} state="loading" />
        {/if}
      </section>
    {:else if activeSubTab === "progress"}
      <section class="nk-proj-embed nk-fade-slide-in" data-testid="project-tab-progress">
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
      <section class="nk-proj-embed nk-fade-slide-in" data-testid="project-tab-files">
        {#if FileCenterComp}
          <FileCenterComp
            {t}
            projectUid={project.project_uid}
            initialFileUid={parsedSubRoute.fileUid}
            canWrite={project.my_role !== "viewer" && project.status === "active"}
          />
        {:else}
          <ViewStateBanner {t} state="loading" />
        {/if}
      </section>
    {:else if activeSubTab === "docs"}
      <section class="nk-proj-embed nk-fade-slide-in" data-testid="project-tab-docs">
        {#if DocsWorkspaceComp}
          <DocsWorkspaceComp
            {t}
            {locale}
            {userUid}
            projectUid={project.project_uid}
            canWrite={project.my_role !== "viewer" && project.status === "active"}
            isProjectAdmin={project.my_role === "project_admin" && project.status === "active"}
            initialDocUid={parsedSubRoute.docUid}
            {onNavigate}
          />
        {:else}
          <ViewStateBanner {t} state="loading" />
        {/if}
      </section>
    {:else if activeSubTab === "tables"}
      <section class="nk-proj-embed nk-fade-slide-in" data-testid="project-tab-tables">
        {#if TablesWorkspaceComp}
          <TablesWorkspaceComp
            {t}
            {locale}
            {userUid}
            projectUid={project.project_uid}
            canWrite={project.my_role !== "viewer" && project.status === "active"}
            isProjectAdmin={project.my_role === "project_admin" && project.status === "active"}
            initialTableUid={parsedSubRoute.tableUid}
            initialRecordUid={parsedSubRoute.recordUid}
            initialWorkbookUid={parsedSubRoute.workbookUid}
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
      <section class="nk-proj-embed nk-fade-slide-in" data-testid="project-tab-activity">
        {#if ActivityViewComp}
          <ActivityViewComp {t} projectUid={project.project_uid} {onNavigate} />
        {:else}
          <ViewStateBanner {t} state="loading" />
        {/if}
      </section>
    {:else}
      <section class="liquid-glass nk-proj-notfound" use:liquidGlass data-testid={`project-tab-${activeSubTab}`}>
        <ViewStateBanner {t} state="empty" detail={t("project.home.module_unconnected")} />
      </section>
    {/if}
  </div>
{/if}

<style>
  .nk-proj-shell {
    display: flex;
    flex-direction: column;
    gap: 1rem;
    min-width: 0;
  }

  .nk-proj-notfound {
    border-radius: 1.35rem;
    padding: 1.5rem;
  }

  /* Slim Single-Row Liquid Glass Project Header */
  .nk-proj-header {
    position: relative;
    z-index: 25;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.75rem;
    min-height: 52px;
    padding: 0.35rem 0.85rem;
    border-radius: 1.35rem;
    flex-wrap: wrap;
    overflow: visible;
  }

  .nk-proj-header::before {
    content: "";
    position: absolute;
    inset: 0;
    border-radius: inherit;
    background: radial-gradient(20rem 7rem at 6% 50%, color-mix(in srgb, var(--proj-accent, #38bdf8) 18%, transparent), transparent 72%);
    pointer-events: none;
    z-index: 0;
  }

  .nk-proj-header > * {
    position: relative;
    z-index: 1;
  }

  .nk-proj-header-left {
    display: inline-flex;
    align-items: center;
    gap: 0.45rem;
    min-width: 0;
    max-width: 18rem;
  }

  .nk-proj-dot {
    width: 0.6rem;
    height: 0.6rem;
    border-radius: 999px;
    flex-shrink: 0;
    box-shadow: 0 0 10px color-mix(in srgb, var(--proj-accent, #38bdf8) 55%, transparent);
  }

  .nk-proj-title {
    margin: 0;
    font-size: 1rem;
    font-weight: 700;
    letter-spacing: -0.02em;
    line-height: 1.25;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .nk-proj-subnav {
    flex: 1 1 auto;
    min-width: 0;
    overflow-x: auto;
    scrollbar-width: none;
  }

  .nk-proj-subnav::-webkit-scrollbar {
    display: none;
  }

  .nk-proj-subnav-list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    align-items: center;
    gap: 0.2rem;
    width: max-content;
  }

  .nk-proj-tab {
    display: inline-flex;
    align-items: center;
    gap: 0.36rem;
    padding: 0.38rem 0.78rem;
    border-radius: 999px;
    font-size: 0.86rem;
    font-weight: 500;
    text-decoration: none;
    color: var(--nk-text-muted);
    white-space: nowrap;
    transition: color 150ms ease, background-color 150ms ease, box-shadow 160ms ease;
  }

  .nk-proj-tab:hover {
    color: var(--nk-text);
    background: var(--nk-surface-hover);
  }

  .nk-proj-tab.is-active {
    color: var(--nk-text);
    font-weight: 650;
    background: linear-gradient(135deg, rgba(56, 189, 248, 0.2), rgba(45, 212, 191, 0.14));
    box-shadow: inset 0 0 0 1px rgba(56, 189, 248, 0.42);
  }

  .nk-proj-header-actions {
    display: inline-flex;
    align-items: center;
    gap: 0.25rem;
    flex-shrink: 0;
  }

  /* Home tab subtle bar */
  .nk-home-bar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.75rem;
    padding: 0 0.2rem;
  }

  .nk-home-desc {
    margin: 0;
    font-size: 0.88rem;
    overflow-wrap: anywhere;
  }

  .nk-home-edit-toggle {
    font-size: 0.82rem;
    padding: 0.32rem 0.68rem;
    flex-shrink: 0;
  }

  /* Editor bar (only visible in edit mode) */
  .nk-proj-editor-bar {
    border-radius: 1.2rem;
    padding: 0.75rem 0.95rem;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.6rem 0.95rem;
    min-width: 0;
  }

  .nk-proj-editor-group {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.42rem;
    min-width: 0;
  }

  .nk-proj-editor-select {
    width: auto;
    min-width: 8.5rem;
    max-width: 100%;
  }

  .nk-proj-editor-input {
    width: 10.5rem;
    max-width: 100%;
  }

  .nk-proj-mini-btn {
    padding: 0.34rem 0.7rem;
    font-size: 0.82rem;
  }

  /* Sweeping Large Liquid Glass Module Panels ("大片") */
  .nk-home-mod {
    border-radius: 1.35rem;
    padding: 1.15rem 1.25rem;
    display: flex;
    flex-direction: column;
    gap: 0.75rem;
    min-width: 0;
    transition: opacity 160ms ease, transform 200ms var(--ease-spring, cubic-bezier(0.22, 1, 0.36, 1));
  }

  .nk-home-mod.is-dragging {
    opacity: 0.55;
    transform: scale(0.985);
  }

  .nk-home-mod-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.5rem;
  }

  .nk-home-mod-title {
    display: inline-flex;
    align-items: center;
    gap: 0.5rem;
    min-width: 0;
    font-size: 0.96rem;
  }

  .nk-home-mod-icon {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 1.75rem;
    height: 1.75rem;
    border-radius: 0.55rem;
    flex-shrink: 0;
    color: var(--nk-accent);
    background: var(--nk-accent-soft);
  }

  .nk-home-mod-icon.is-ai {
    color: var(--nk-indigo);
    background: color-mix(in srgb, var(--nk-indigo) 16%, transparent);
  }

  .nk-home-mod-label {
    font-size: 0.82rem;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .nk-home-mod-controls {
    display: inline-flex;
    align-items: center;
    gap: 0.22rem;
    flex-shrink: 0;
  }

  .nk-mod-remove-btn:hover {
    color: var(--nk-danger);
    background: var(--nk-danger-bg);
  }

  .nk-home-mod-body {
    padding-top: 0.65rem;
    border-top: 1px solid var(--nk-hairline);
    min-width: 0;
  }

  .nk-proj-embed {
    min-width: 0;
    max-width: 100%;
  }

  /* Modals */
  .nk-proj-modal-scrim {
    z-index: 90;
  }

  .nk-proj-modal {
    width: min(94vw, 33rem);
    padding: 1.3rem 1.4rem;
  }

  .nk-proj-modal-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.75rem;
    margin-bottom: 0.8rem;
  }

  .nk-proj-modal-head h2 {
    margin: 0;
    font-size: 1.06rem;
    font-weight: 650;
  }

  .nk-proj-copy-form {
    display: flex;
    flex-direction: column;
    gap: 0.75rem;
  }

  .nk-proj-copy-grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(9.5rem, 1fr));
    gap: 0.45rem 0.65rem;
  }

  .nk-proj-check {
    display: inline-flex;
    align-items: center;
    gap: 0.4rem;
    font-size: 0.86rem;
    cursor: pointer;
  }

  .nk-proj-modal-footer {
    display: flex;
    justify-content: flex-end;
    gap: 0.5rem;
    padding-top: 0.7rem;
    border-top: 1px solid var(--nk-hairline);
  }

  @media (max-width: 768px) {
    .nk-proj-header {
      padding: 0.45rem 0.65rem;
      border-radius: 1.15rem;
    }

    .nk-proj-header-left {
      max-width: calc(100% - 5.5rem);
    }

    .nk-proj-subnav {
      order: 3;
      width: 100%;
      padding-top: 0.4rem;
      border-top: 1px solid var(--nk-hairline);
    }

    .nk-proj-tab {
      padding: 0.34rem 0.62rem;
      font-size: 0.82rem;
    }
  }
</style>

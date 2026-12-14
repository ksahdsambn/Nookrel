<script lang="ts">
  import { onMount } from "svelte";
  import { apiRequest, type ApiError, type SessionUser } from "../api/client";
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
    user,
    filterKeyword = $bindable(""),
    isOffline,
    onOpenProject,
  }: {
    t: Translator;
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

  // Create form
  let name = $state("");
  let description = $state("");
  let color = $state("#1d4ed8");
  let timezone = $state("Asia/Shanghai");
  let groupName = $state("");

  // Selected project for member/agent role management
  let managingProjectUid = $state<string | null>(null);
  let projectMembers = $state<ProjectMember[]>([]);
  let memberUidInput = $state("");
  let memberRoleInput = $state<"project_admin" | "editor" | "viewer">("editor");

  const canCreate = $derived(user.team_role === "root_admin" || user.can_create_project);

  const filteredProjects = $derived.by(() => {
    const q = filterKeyword.trim().toLowerCase();
    if (!q) return projects;
    return projects.filter(
      (p) =>
        p.name.toLowerCase().includes(q) ||
        p.description.toLowerCase().includes(q) ||
        p.group_name.toLowerCase().includes(q),
    );
  });

  const listState = $derived(
    resolveListState({
      loading,
      offline: isOffline,
      error: loadError,
      totalCount: projects.length,
      filteredCount: filteredProjects.length,
      hasFilter: filterKeyword.trim().length > 0,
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
      const res = await apiRequest<{ projects: ProjectItem[] }>("/api/v1/projects");
      projects = res.projects;
    } catch {
      loadError = true;
    } finally {
      loading = false;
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
    void loadProjects();
  });
</script>

<section class="nk-card" data-testid="projects-view">
  <h1>{t("app.page.projects_title")}</h1>

  <div class="nk-field" style="max-width: 24rem;">
    <label for="nk-proj-filter">{t("app.page.filter_label")}</label>
    <input
      id="nk-proj-filter"
      class="nk-input"
      type="text"
      data-testid="section-filter-input"
      bind:value={filterKeyword}
    />
  </div>

  {#if errorMsg}
    <div class="nk-alert-error" role="alert">{errorMsg}</div>
  {/if}
  {#if infoMsg}
    <div class="nk-alert-success" role="status" data-testid="projects-info">{infoMsg}</div>
  {/if}

  {#if listState !== "ready"}
    <ViewStateBanner {t} state={listState} onRetry={() => void loadProjects()} />
  {:else}
    <ul class="nk-list" data-testid="project-list">
      {#each filteredProjects as proj (proj.project_uid)}
        <li class="nk-list-item" data-testid={`project-card-${proj.project_uid}`}>
          <div>
            <span
              style={`display:inline-block;width:0.75rem;height:0.75rem;border-radius:999px;background:${proj.color};margin-right:0.4rem;`}
              aria-hidden="true"
            ></span>
            <strong>{proj.name}</strong>
            <span class="nk-muted"> · {t("projects.list.private_badge")} · {proj.project_uid}</span>
            {#if proj.description}
              <p class="nk-muted" style="margin: 0.25rem 0 0 0;">{proj.description}</p>
            {/if}
          </div>
          <div class="nk-row">
            <button
              type="button"
              class="nk-button nk-button-primary"
              onclick={() => onOpenProject(proj.project_uid)}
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
        <input id="nk-new-proj-group" class="nk-input" type="text" bind:value={groupName} />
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
  {/if}
</section>

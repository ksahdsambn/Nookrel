<script lang="ts">
  import { onMount } from "svelte";
  import { apiRequest } from "../api/client";

  type Translator = (id: string, params?: Record<string, string | number | Date>) => string;

  interface ProjectItem {
    project_uid: string;
    name: string;
    my_role: string;
    status: string;
  }

  let {
    t,
    defaultProjectUid = null,
    onCreatedNavigate,
    onClose,
  }: {
    t: Translator;
    defaultProjectUid?: string | null;
    onCreatedNavigate: (path: string) => void;
    onClose: () => void;
  } = $props();

  let projects = $state<ProjectItem[]>([]);
  let selectedProjectUid = $state("");
  let resourceKind = $state<"task" | "doc" | "table" | "workbook">("task");
  let titleInput = $state("");
  let loading = $state(false);
  let errorMsg = $state<string | null>(null);

  $effect(() => {
    if (defaultProjectUid && !selectedProjectUid) {
      selectedProjectUid = defaultProjectUid;
    }
  });

  const selectedProject = $derived(
    projects.find((p) => p.project_uid === selectedProjectUid) ?? null,
  );

  const deniedReason = $derived.by(() => {
    if (!selectedProject) return null;
    if (selectedProject.status === "archived") {
      return t("app.quick_create.error.archived");
    }
    if (selectedProject.my_role === "viewer") {
      return t("app.quick_create.error.readonly_viewer");
    }
    return null;
  });

  async function loadProjects(): Promise<void> {
    try {
      const res = await apiRequest<{ projects?: ProjectItem[] }>("/api/v1/projects");
      projects = res.projects ?? [];
      if (defaultProjectUid && projects.some((p) => p.project_uid === defaultProjectUid)) {
        selectedProjectUid = defaultProjectUid;
      }
    } catch {
      projects = [];
    }
  }

  async function handleSubmit(e: Event): Promise<void> {
    e.preventDefault();
    errorMsg = null;
    if (!selectedProjectUid) {
      errorMsg = t("app.quick_create.error.select_project");
      return;
    }
    if (deniedReason) {
      errorMsg = deniedReason;
      return;
    }
    const title = titleInput.trim();
    if (!title) {
      errorMsg = t("app.quick_create.error.title_required");
      return;
    }
    loading = true;
    try {
      const puid = encodeURIComponent(selectedProjectUid);
      if (resourceKind === "task") {
        const res = await apiRequest<{ task_uid?: string }>(`/api/v1/projects/${puid}/tasks`, {
          method: "POST",
          csrf: true,
          body: { title, description: "" },
        });
        onClose();
        onCreatedNavigate(
          res.task_uid ? `/projects/${puid}/tasks/${encodeURIComponent(res.task_uid)}` : `/projects/${puid}/tasks`,
        );
      } else if (resourceKind === "doc") {
        const res = await apiRequest<{ document?: { doc_uid: string } }>(`/api/v1/projects/${puid}/docs`, {
          method: "POST",
          csrf: true,
          body: { title, blocks: [] },
        });
        onClose();
        const duid = res.document?.doc_uid;
        onCreatedNavigate(duid ? `/projects/${puid}/docs/${encodeURIComponent(duid)}` : `/projects/${puid}/docs`);
      } else if (resourceKind === "table") {
        const res = await apiRequest<{ table?: { table_uid: string } }>(`/api/v1/projects/${puid}/tables`, {
          method: "POST",
          csrf: true,
          body: {
            name: title,
            fields: [{ name: t("app.quick_create.default_primary_field"), field_type: "text", is_primary: true }],
          },
        });
        onClose();
        const tuid = res.table?.table_uid;
        onCreatedNavigate(tuid ? `/projects/${puid}/tables/${encodeURIComponent(tuid)}` : `/projects/${puid}/tables`);
      } else {
        const res = await apiRequest<{ workbook?: { workbook_uid: string } }>(`/api/v1/projects/${puid}/workbooks`, {
          method: "POST",
          csrf: true,
          body: { name: title },
        });
        onClose();
        const wbuid = res.workbook?.workbook_uid;
        onCreatedNavigate(
          wbuid ? `/projects/${puid}/tables?workbook=${encodeURIComponent(wbuid)}` : `/projects/${puid}/tables`,
        );
      }
    } catch (err) {
      errorMsg = err instanceof Error ? err.message : String(err);
    } finally {
      loading = false;
    }
  }

  onMount(() => {
    void loadProjects();
  });
</script>

<section class="nk-popover" aria-label={t("app.tools.quick_create")} data-testid="panel-quick-create" style="max-width: 480px; width: min(92vw, 480px);">
  <div class="nk-row" style="justify-content: space-between; margin-bottom: 0.5rem;">
    <strong>{t("app.tools.quick_create")}</strong>
    <button type="button" class="nk-button" data-testid="quick-create-close" onclick={onClose}>
      {t("app.tools.close")}
    </button>
  </div>

  <form onsubmit={handleSubmit} style="display: flex; flex-direction: column; gap: 0.55rem;">
    <label style="display: flex; flex-direction: column; gap: 0.2rem; font-size: 0.85rem;">
      <span>{t("app.quick_create.target_project")}</span>
      <select class="nk-input" data-testid="qc-project-select" bind:value={selectedProjectUid}>
        <option value="">{t("app.quick_create.select_project_placeholder")}</option>
        {#each projects as p (p.project_uid)}
          <option value={p.project_uid}>{p.name}</option>
        {/each}
      </select>
    </label>

    <label style="display: flex; flex-direction: column; gap: 0.2rem; font-size: 0.85rem;">
      <span>{t("app.quick_create.resource_type")}</span>
      <select class="nk-input" data-testid="qc-kind-select" bind:value={resourceKind}>
        <option value="task">{t("search.type.task")}</option>
        <option value="doc">{t("search.type.doc")}</option>
        <option value="table">{t("search.type.table")}</option>
        <option value="workbook">{t("search.type.workbook")}</option>
      </select>
    </label>

    <label style="display: flex; flex-direction: column; gap: 0.2rem; font-size: 0.85rem;">
      <span>{t("app.quick_create.title_label")}</span>
      <input
        class="nk-input"
        type="text"
        data-testid="qc-title-input"
        placeholder={t("app.quick_create.title_placeholder")}
        bind:value={titleInput}
      />
    </label>

    {#if deniedReason}
      <p class="nk-alert-error" role="alert" data-testid="qc-denied-reason">{deniedReason}</p>
    {/if}
    {#if errorMsg && errorMsg !== deniedReason}
      <p class="nk-alert-error" role="alert" data-testid="qc-error">{errorMsg}</p>
    {/if}

    <div class="nk-row" style="justify-content: flex-end;">
      <button
        type="submit"
        class="nk-button nk-button-primary"
        data-testid="qc-submit-btn"
        disabled={loading || !!deniedReason}
      >
        {t("app.quick_create.submit")}
      </button>
    </div>
  </form>
</section>

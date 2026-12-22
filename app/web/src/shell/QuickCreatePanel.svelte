<script lang="ts">
  import { onMount } from "svelte";
  import { apiRequest } from "../api/client";
  import Icon, { type IconName } from "../ui/Icon.svelte";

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

  const kindOptions: Array<{ value: "task" | "doc" | "table" | "workbook"; icon: IconName; labelKey: string }> = [
    { value: "task", icon: "check-square", labelKey: "search.type.task" },
    { value: "doc", icon: "doc", labelKey: "search.type.doc" },
    { value: "table", icon: "table", labelKey: "search.type.table" },
    { value: "workbook", icon: "workbook", labelKey: "search.type.workbook" },
  ];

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

<section class="nk-popover nk-qc-panel liquid-glass-menu nk-materialize" aria-label={t("app.tools.quick_create")} data-testid="panel-quick-create">
  <div class="nk-qc-head">
    <div class="nk-qc-title-wrap">
      <span class="nk-qc-icon-badge" aria-hidden="true">
        <Icon name="plus" size={16} strokeWidth={2.2} />
      </span>
      <strong class="nk-qc-title">{t("app.tools.quick_create")}</strong>
    </div>
    <button
      type="button"
      class="nk-panel-close-btn"
      data-testid="quick-create-close"
      aria-label={t("app.tools.close")}
      title={t("app.tools.close")}
      onclick={onClose}
    >
      <Icon name="close" size={16} />
    </button>
  </div>

  <div class="nk-qc-kinds" role="group" aria-label={t("app.quick_create.resource_type")}>
    {#each kindOptions as opt (opt.value)}
      <button
        type="button"
        class={`nk-qc-kind-pill ${resourceKind === opt.value ? "is-active" : ""}`}
        aria-pressed={resourceKind === opt.value}
        onclick={() => (resourceKind = opt.value)}
      >
        <Icon name={opt.icon} size={15} />
        <span>{t(opt.labelKey)}</span>
      </button>
    {/each}
  </div>

  <form class="nk-qc-form" onsubmit={handleSubmit}>
    <label class="nk-qc-field">
      <span>{t("app.quick_create.target_project")}</span>
      <select class="nk-input" data-testid="qc-project-select" bind:value={selectedProjectUid}>
        <option value="">{t("app.quick_create.select_project_placeholder")}</option>
        {#each projects as p (p.project_uid)}
          <option value={p.project_uid}>{p.name}</option>
        {/each}
      </select>
    </label>

    <label class="nk-qc-field">
      <span>{t("app.quick_create.resource_type")}</span>
      <select class="nk-input" data-testid="qc-kind-select" bind:value={resourceKind}>
        <option value="task">{t("search.type.task")}</option>
        <option value="doc">{t("search.type.doc")}</option>
        <option value="table">{t("search.type.table")}</option>
        <option value="workbook">{t("search.type.workbook")}</option>
      </select>
    </label>

    <label class="nk-qc-field">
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
      <p class="nk-alert-error nk-qc-alert" role="alert" data-testid="qc-denied-reason">
        <Icon name="alert" size={16} />
        <span>{deniedReason}</span>
      </p>
    {/if}
    {#if errorMsg && errorMsg !== deniedReason}
      <p class="nk-alert-error nk-qc-alert" role="alert" data-testid="qc-error">
        <Icon name="alert" size={16} />
        <span>{errorMsg}</span>
      </p>
    {/if}

    <div class="nk-qc-actions">
      <button
        type="submit"
        class="nk-button nk-button-primary liquid-glass-primary nk-qc-submit"
        data-testid="qc-submit-btn"
        disabled={loading || !!deniedReason}
      >
        <Icon name="plus" size={15} strokeWidth={2.2} />
        <span>{t("app.quick_create.submit")}</span>
      </button>
    </div>
  </form>
</section>

<style>
  .nk-qc-panel {
    width: 100%;
    max-width: 29rem;
    padding: 1rem 1.1rem;
    border-radius: 1.25rem;
    margin-bottom: 0;
  }

  .nk-qc-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.75rem;
    padding-bottom: 0.75rem;
    margin-bottom: 0.75rem;
    border-bottom: 1px solid var(--nk-divider);
  }

  .nk-qc-title-wrap {
    display: inline-flex;
    align-items: center;
    gap: 0.5rem;
  }

  .nk-qc-icon-badge {
    width: 1.75rem;
    height: 1.75rem;
    border-radius: 9999px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    background: var(--nk-surface-subtle);
    color: var(--nk-accent);
  }

  .nk-qc-title {
    font-size: 0.96rem;
    letter-spacing: -0.01em;
  }

  .nk-panel-close-btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 1.9rem;
    height: 1.9rem;
    border: none;
    border-radius: 9999px;
    background: transparent;
    color: var(--nk-text-muted);
    cursor: pointer;
    transition: background 150ms ease, color 150ms ease, transform 100ms ease-out;
  }

  .nk-panel-close-btn:hover {
    background: var(--nk-surface-hover);
    color: var(--nk-text);
  }

  .nk-panel-close-btn:active {
    transform: scale(0.94);
  }

  .nk-qc-kinds {
    display: grid;
    grid-template-columns: repeat(4, minmax(0, 1fr));
    gap: 0.35rem;
    margin-bottom: 0.85rem;
  }

  .nk-qc-kind-pill {
    font: inherit;
    font-size: 0.78rem;
    font-weight: 600;
    padding: 0.5rem 0.35rem;
    border: none;
    border-radius: 0.75rem;
    background: var(--nk-surface-subtle);
    color: var(--nk-text-muted);
    display: inline-flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 0.28rem;
    cursor: pointer;
    transition: background 160ms ease, color 160ms ease, transform 100ms ease-out;
  }

  .nk-qc-kind-pill:hover {
    color: var(--nk-text);
    background: var(--nk-surface-hover);
  }

  .nk-qc-kind-pill:active {
    transform: scale(0.96);
  }

  .nk-qc-kind-pill.is-active {
    background: var(--nk-accent);
    color: var(--nk-accent-text);
  }

  .nk-qc-form {
    display: flex;
    flex-direction: column;
    gap: 0.65rem;
  }

  .nk-qc-field {
    display: flex;
    flex-direction: column;
    gap: 0.28rem;
    font-size: 0.84rem;
    font-weight: 500;
    color: var(--nk-text-muted);
  }

  .nk-qc-alert {
    display: flex;
    align-items: flex-start;
    gap: 0.45rem;
    margin: 0;
    font-size: 0.84rem;
  }

  .nk-qc-actions {
    display: flex;
    justify-content: flex-end;
    padding-top: 0.25rem;
  }

  .nk-qc-submit {
    display: inline-flex;
    align-items: center;
    gap: 0.4rem;
  }
</style>

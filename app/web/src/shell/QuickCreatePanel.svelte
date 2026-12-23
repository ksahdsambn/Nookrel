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
      } else if (!selectedProjectUid && projects.length === 1 && projects[0]) {
        selectedProjectUid = projects[0].project_uid;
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

<section class="liquid-glass-menu nk-popover-card nk-qc-panel nk-materialize" aria-label={t("app.tools.quick_create")} data-testid="panel-quick-create">
  <div class="nk-qc-head">
    <strong class="nk-qc-title">{t("app.tools.quick_create")}</strong>
    <button
      type="button"
      class="nk-icon-btn nk-icon-btn--sm"
      data-testid="quick-create-close"
      aria-label={t("app.tools.close")}
      title={t("app.tools.close")}
      onclick={onClose}
    >
      <Icon name="close" size={15} />
    </button>
  </div>

  <div class="nk-qc-kinds" role="group" aria-label={t("app.quick_create.resource_type")}>
    {#each kindOptions as opt (opt.value)}
      <button
        type="button"
        class={`nk-qc-kind-pill ${resourceKind === opt.value ? "is-active" : ""}`}
        aria-pressed={resourceKind === opt.value}
        data-testid={`qc-kind-${opt.value}`}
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
        <Icon name="alert" size={15} />
        <span>{deniedReason}</span>
      </p>
    {/if}
    {#if errorMsg && errorMsg !== deniedReason}
      <p class="nk-alert-error nk-qc-alert" role="alert" data-testid="qc-error">
        <Icon name="alert" size={15} />
        <span>{errorMsg}</span>
      </p>
    {/if}

    <div class="nk-qc-actions">
      <button
        type="submit"
        class="nk-button nk-button-primary nk-qc-submit"
        data-testid="qc-submit-btn"
        disabled={loading || !!deniedReason}
      >
        <Icon name="plus" size={14} strokeWidth={2.2} />
        <span>{t("app.quick_create.submit")}</span>
      </button>
    </div>
  </form>
</section>

<style>
  .nk-qc-panel {
    width: 100%;
    max-width: 24rem;
    padding: 0.9rem 1rem;
  }

  .nk-qc-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.5rem;
    margin-bottom: 0.7rem;
  }

  .nk-qc-title {
    font-size: 0.92rem;
    font-weight: 650;
  }

  .nk-qc-kinds {
    display: grid;
    grid-template-columns: repeat(4, minmax(0, 1fr));
    gap: 0.3rem;
    margin-bottom: 0.8rem;
  }

  .nk-qc-kind-pill {
    font: inherit;
    font-size: 0.78rem;
    font-weight: 600;
    padding: 0.48rem 0.25rem;
    border: none;
    border-radius: 0.75rem;
    background: var(--nk-surface-subtle);
    color: var(--nk-text-muted);
    display: inline-flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 0.25rem;
    cursor: pointer;
    transition: background 140ms ease, color 140ms ease, transform 100ms ease;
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
    font-size: 0.82rem;
    font-weight: 550;
    color: var(--nk-text-muted);
  }

  .nk-qc-alert {
    display: flex;
    align-items: flex-start;
    gap: 0.45rem;
    margin: 0;
    font-size: 0.82rem;
  }

  .nk-qc-actions {
    display: flex;
    justify-content: flex-end;
    padding-top: 0.15rem;
  }

  .nk-qc-submit {
    display: inline-flex;
    align-items: center;
    gap: 0.35rem;
  }
</style>

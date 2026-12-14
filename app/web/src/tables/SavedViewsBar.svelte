<!--
  T071: Reusable Personal & Shared Saved Views Bar.
  Designed so Grid, Kanban (T072), Calendar (T073), and Gallery/Form (T074)
  share the exact same view lifecycle UI (create, select, save config, rename,
  duplicate, per-user favorite, default, delete).
  Zero hardcoded UI strings: every label resolves through `ft(...)`.
-->
<script lang="ts">
  import type {
    TableViewScope,
    TableViewSummary,
    TableViewType,
    Translator,
  } from "./types";

  let {
    ft,
    views = [],
    activeViewUid = null,
    isProjectAdmin = false,
    busy = false,
    allowedViewTypes = ["grid", "kanban", "calendar", "gallery", "form"],
    defaultCreateType = "grid",
    showViewTypeSelect = true,
    onSelectView,
    onCreateView,
    onSaveViewConfig,
    onRenameView,
    onDuplicateView,
    onToggleFavoriteView,
    onSetDefaultView,
    onDeleteView,
  }: {
    ft: Translator;
    views?: TableViewSummary[];
    activeViewUid?: string | null;
    isProjectAdmin?: boolean;
    busy?: boolean;
    allowedViewTypes?: TableViewType[];
    defaultCreateType?: TableViewType;
    showViewTypeSelect?: boolean;
    onSelectView: (viewUid: string | null) => void | Promise<void>;
    onCreateView: (input: {
      name: string;
      viewType: TableViewType;
      scope: TableViewScope;
    }) => Promise<void>;
    onSaveViewConfig: (view: TableViewSummary) => Promise<void>;
    onRenameView: (view: TableViewSummary, nextName: string) => Promise<void>;
    onDuplicateView: (view: TableViewSummary) => Promise<void>;
    onToggleFavoriteView: (view: TableViewSummary) => Promise<void>;
    onSetDefaultView: (view: TableViewSummary) => Promise<void>;
    onDeleteView: (view: TableViewSummary) => Promise<void>;
  } = $props();

  let showCreateForm = $state(false);
  let newViewName = $state("");
  let newViewType = $state<TableViewType>("grid");
  let newViewScope = $state<TableViewScope>("personal");

  let renaming = $state(false);
  let renameDraft = $state("");

  const sortedViews = $derived.by(() => {
    return [...views].sort((a, b) => {
      if (a.is_favorite !== b.is_favorite) return a.is_favorite ? -1 : 1;
      if (a.is_default !== b.is_default) return a.is_default ? -1 : 1;
      if (a.position !== b.position) return a.position - b.position;
      return a.created_at_ms - b.created_at_ms;
    });
  });

  const activeView = $derived(views.find((v) => v.view_uid === activeViewUid) ?? null);

  $effect(() => {
    void activeViewUid;
    renaming = false;
    renameDraft = "";
  });

  $effect(() => {
    if (!isProjectAdmin && newViewScope === "shared") {
      newViewScope = "personal";
    }
  });

  function toggleCreateForm(): void {
    if (!showCreateForm) {
      newViewName = "";
      newViewType = defaultCreateType;
      newViewScope = "personal";
    }
    showCreateForm = !showCreateForm;
  }

  function cancelCreateForm(): void {
    showCreateForm = false;
    newViewName = "";
  }

  async function handleCreateSubmit(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    const trimmed = newViewName.trim();
    if (!trimmed || busy) return;
    const scope: TableViewScope = isProjectAdmin ? newViewScope : "personal";
    const viewType: TableViewType = showViewTypeSelect ? newViewType : defaultCreateType;
    await onCreateView({ name: trimmed, viewType, scope });
    newViewName = "";
    showCreateForm = false;
  }

  function handleSelectAll(): void {
    void onSelectView(null);
  }

  function handleSelectViewTab(viewUid: string): void {
    void onSelectView(viewUid);
  }

  function handleSaveConfig(): void {
    if (!activeView || !activeView.can_edit || busy) return;
    void onSaveViewConfig(activeView);
  }

  function handleStartRename(): void {
    if (!activeView || !activeView.can_edit || busy) return;
    if (renaming) {
      renaming = false;
      return;
    }
    renameDraft = activeView.name;
    renaming = true;
  }

  function cancelRename(): void {
    renaming = false;
    renameDraft = "";
  }

  async function handleRenameSubmit(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    if (!activeView || !activeView.can_edit || busy) return;
    const trimmed = renameDraft.trim();
    if (!trimmed) return;
    await onRenameView(activeView, trimmed);
    renaming = false;
    renameDraft = "";
  }

  function handleDuplicate(): void {
    if (!activeView || busy) return;
    void onDuplicateView(activeView);
  }

  function handleToggleFavorite(): void {
    if (!activeView || busy) return;
    void onToggleFavoriteView(activeView);
  }

  function handleSetDefault(): void {
    if (!activeView || busy) return;
    void onSetDefaultView(activeView);
  }

  function handleDelete(): void {
    if (!activeView || !activeView.can_edit || busy) return;
    void onDeleteView(activeView);
  }
</script>

<section
  class="nk-saved-views-bar"
  aria-label={ft("tables.views.section_label")}
  data-testid="saved-views-bar"
>
  <div class="nk-saved-views-header">
    <div
      class="nk-saved-views-tabs"
      role="tablist"
      aria-label={ft("tables.views.section_label")}
    >
      <button
        type="button"
        role="tab"
        aria-selected={activeViewUid === null}
        class="nk-view-tab"
        class:active={activeViewUid === null}
        disabled={busy}
        data-testid="view-tab-all"
        onclick={handleSelectAll}
      >
        <span>{ft("tables.views.all_records_tab")}</span>
      </button>

      {#each sortedViews as v (v.view_uid)}
        <button
          type="button"
          role="tab"
          aria-selected={activeViewUid === v.view_uid}
          class="nk-view-tab"
          class:active={activeViewUid === v.view_uid}
          disabled={busy}
          data-testid={`view-tab-${v.view_uid}`}
          data-is-default={v.is_default ? "true" : "false"}
          data-is-favorite={v.is_favorite ? "true" : "false"}
          data-scope={v.scope}
          data-view-type={v.view_type}
          onclick={() => handleSelectViewTab(v.view_uid)}
        >
          <span class="nk-view-tab-name">{v.name}</span>
          <span class="nk-view-tag">{ft(`tables.views.type.${v.view_type}`)}</span>
          <span class="nk-view-tag">{ft(`tables.views.scope.${v.scope}`)}</span>
          {#if v.is_favorite}
            <span class="nk-view-fav-star" aria-hidden="true">★</span>
            <span class="nk-sr-only">{ft("tables.views.favorited_badge")}</span>
          {/if}
          {#if v.is_default}
            <span class="nk-view-default-tag">{ft("tables.views.default_badge")}</span>
          {/if}
        </button>
      {/each}
    </div>

    <button
      type="button"
      class="nk-button"
      disabled={busy}
      aria-expanded={showCreateForm}
      data-testid="view-create-open-btn"
      onclick={toggleCreateForm}
    >
      {ft("tables.views.new_btn")}
    </button>
  </div>

  {#if showCreateForm}
    <form
      class="nk-saved-views-form"
      aria-label={ft("tables.views.create_form_label")}
      onsubmit={handleCreateSubmit}
      data-testid="view-create-form"
    >
      <input
        class="nk-input nk-view-name-input"
        type="text"
        aria-label={ft("tables.views.name_placeholder")}
        placeholder={ft("tables.views.name_placeholder")}
        data-testid="view-create-name-input"
        bind:value={newViewName}
      />

      {#if showViewTypeSelect}
        <select
          class="nk-input nk-view-select"
          aria-label={ft("tables.views.type_label")}
          data-testid="view-create-type-select"
          bind:value={newViewType}
        >
          {#each allowedViewTypes as vt (vt)}
            <option value={vt}>{ft(`tables.views.type.${vt}`)}</option>
          {/each}
        </select>
      {/if}

      <select
        class="nk-input nk-view-select"
        aria-label={ft("tables.views.scope_label")}
        data-testid="view-create-scope-select"
        bind:value={newViewScope}
      >
        <option value="personal">{ft("tables.views.scope.personal")}</option>
        {#if isProjectAdmin}
          <option value="shared">{ft("tables.views.scope.shared")}</option>
        {/if}
      </select>

      <button
        type="submit"
        class="nk-button nk-button-primary"
        disabled={busy || !newViewName.trim()}
        data-testid="view-create-submit-btn"
      >
        {ft("tables.views.create_submit")}
      </button>

      <button
        type="button"
        class="nk-button"
        disabled={busy}
        data-testid="view-create-cancel-btn"
        onclick={cancelCreateForm}
      >
        {ft("tables.field_cancel_btn")}
      </button>
    </form>
  {/if}

  {#if activeView}
    <div
      class="nk-saved-views-actions"
      role="toolbar"
      aria-label={ft("tables.views.actions_label")}
      data-testid="view-actions-toolbar"
    >
      <button
        type="button"
        class="nk-button nk-button-primary"
        disabled={busy || !activeView.can_edit}
        data-testid="view-save-config-btn"
        onclick={handleSaveConfig}
      >
        {ft("tables.views.save_btn")}
      </button>

      <button
        type="button"
        class="nk-button"
        disabled={busy || !activeView.can_edit}
        aria-expanded={renaming}
        data-testid="view-rename-btn"
        onclick={handleStartRename}
      >
        {ft("tables.views.rename_btn")}
      </button>

      <button
        type="button"
        class="nk-button"
        disabled={busy}
        data-testid="view-duplicate-btn"
        onclick={handleDuplicate}
      >
        {ft("tables.views.duplicate_btn")}
      </button>

      <button
        type="button"
        class="nk-button"
        disabled={busy}
        aria-pressed={activeView.is_favorite}
        data-testid="view-favorite-btn"
        onclick={handleToggleFavorite}
      >
        {activeView.is_favorite ? ft("tables.views.unfavorite_btn") : ft("tables.views.favorite_btn")}
      </button>

      <button
        type="button"
        class="nk-button"
        disabled={busy}
        aria-pressed={activeView.is_default}
        data-testid="view-default-btn"
        onclick={handleSetDefault}
      >
        {ft("tables.views.set_default_btn")}
      </button>

      <button
        type="button"
        class="nk-button nk-button-danger"
        disabled={busy || !activeView.can_edit}
        data-testid="view-delete-btn"
        onclick={handleDelete}
      >
        {ft("tables.views.delete_btn")}
      </button>

      {#if !activeView.can_edit}
        <span class="nk-muted nk-view-readonly-hint" data-testid="view-readonly-hint">
          {ft("tables.views.readonly_hint")}
        </span>
      {/if}
    </div>

    {#if renaming && activeView.can_edit}
      <form
        class="nk-saved-views-form"
        aria-label={ft("tables.views.rename_form_label")}
        onsubmit={handleRenameSubmit}
        data-testid="view-rename-form"
      >
        <input
          class="nk-input nk-view-name-input"
          type="text"
          aria-label={ft("tables.views.rename_input_label")}
          data-testid="view-rename-input"
          bind:value={renameDraft}
        />
        <button
          type="submit"
          class="nk-button nk-button-primary"
          disabled={busy || !renameDraft.trim()}
          data-testid="view-rename-confirm-btn"
        >
          {ft("tables.field_save_btn")}
        </button>
        <button
          type="button"
          class="nk-button"
          disabled={busy}
          data-testid="view-rename-cancel-btn"
          onclick={cancelRename}
        >
          {ft("tables.field_cancel_btn")}
        </button>
      </form>
    {/if}
  {/if}
</section>

<style>
  .nk-saved-views-bar {
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
    padding: 0.6rem 0.75rem;
    background: var(--nk-surface, #ffffff);
    border: 1px solid var(--nk-border, #d9dce3);
    border-radius: 6px;
    margin-bottom: 0.65rem;
  }
  .nk-saved-views-header {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 0.5rem;
  }
  .nk-saved-views-tabs,
  .nk-saved-views-actions,
  .nk-saved-views-form {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.4rem;
  }
  .nk-view-tab {
    display: inline-flex;
    align-items: center;
    gap: 0.35rem;
    padding: 0.3rem 0.65rem;
    border: 1px solid var(--nk-border, #d9dce3);
    border-radius: 6px;
    background: var(--nk-surface-subtle, #f6f8fa);
    color: inherit;
    cursor: pointer;
    font-size: 0.9rem;
  }
  .nk-view-tab.active {
    border-color: var(--nk-accent, #1d4ed8);
    background: var(--nk-surface, #ffffff);
    font-weight: 600;
  }
  .nk-view-tag {
    font-size: 0.78rem;
    color: var(--nk-text-muted, #4b5563);
    padding: 0.05rem 0.3rem;
    border: 1px solid var(--nk-border, #d9dce3);
    border-radius: 4px;
  }
  .nk-view-default-tag {
    font-size: 0.78rem;
    color: var(--nk-accent, #1d4ed8);
    padding: 0.05rem 0.3rem;
    border: 1px solid var(--nk-accent, #1d4ed8);
    border-radius: 4px;
    font-weight: 600;
  }
  .nk-view-fav-star {
    color: #92400e;
    font-size: 0.95rem;
    line-height: 1;
  }
  .nk-view-name-input {
    width: auto;
    min-width: 12rem;
    max-width: 18rem;
  }
  .nk-view-select {
    width: auto;
    max-width: 11rem;
  }
  .nk-view-readonly-hint {
    font-size: 0.85rem;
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
</style>

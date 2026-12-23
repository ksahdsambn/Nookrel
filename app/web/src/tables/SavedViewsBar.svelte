<!--
  T071: Compact Tower-style Saved Views Bar (inline tabs + popover create + active "..." ActionMenu).
  Designed to sit seamlessly inside the slim View & Query subtoolbar without vertical chrome bloat.
  Zero hardcoded UI strings: every label resolves through `ft(...)`.
-->
<script lang="ts">
  import ActionMenu, { type ActionMenuItem } from "../ui/ActionMenu.svelte";
  import Icon from "../ui/Icon.svelte";
  import Popover from "../ui/Popover.svelte";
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

  let createPopoverOpen = $state(false);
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

  function openCreatePopover(toggle: () => void): void {
    if (!createPopoverOpen) {
      newViewName = "";
      newViewType = defaultCreateType;
      newViewScope = "personal";
    }
    toggle();
  }

  async function handleCreateSubmit(ev: SubmitEvent, close: () => void): Promise<void> {
    ev.preventDefault();
    const trimmed = newViewName.trim();
    if (!trimmed || busy) return;
    const scope: TableViewScope = isProjectAdmin ? newViewScope : "personal";
    const viewType: TableViewType = showViewTypeSelect ? newViewType : defaultCreateType;
    await onCreateView({ name: trimmed, viewType, scope });
    newViewName = "";
    close();
  }

  function handleSelectAll(): void {
    void onSelectView(null);
  }

  function handleSelectViewTab(viewUid: string): void {
    void onSelectView(viewUid);
  }

  function handleStartRename(): void {
    if (!activeView || !activeView.can_edit || busy) return;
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

  const activeViewMenuItems = $derived.by((): ActionMenuItem[] => {
    if (!activeView) return [];
    const view = activeView;
    return [
      {
        id: "save",
        label: ft("tables.views.save_btn"),
        icon: "check",
        disabled: busy || !view.can_edit,
        testid: "view-save-config-btn",
        onSelect: () => void onSaveViewConfig(view),
      },
      {
        id: "rename",
        label: ft("tables.views.rename_btn"),
        icon: "edit",
        disabled: busy || !view.can_edit,
        testid: "view-rename-btn",
        onSelect: () => handleStartRename(),
      },
      {
        id: "duplicate",
        label: ft("tables.views.duplicate_btn"),
        icon: "copy",
        disabled: busy,
        testid: "view-duplicate-btn",
        onSelect: () => void onDuplicateView(view),
      },
      {
        id: "favorite",
        label: view.is_favorite ? ft("tables.views.unfavorite_btn") : ft("tables.views.favorite_btn"),
        icon: view.is_favorite ? "star-filled" : "star",
        active: view.is_favorite,
        disabled: busy,
        dividerBefore: true,
        testid: "view-favorite-btn",
        onSelect: () => void onToggleFavoriteView(view),
      },
      {
        id: "default",
        label: ft("tables.views.set_default_btn"),
        icon: "pin",
        active: view.is_default,
        disabled: busy,
        testid: "view-default-btn",
        onSelect: () => void onSetDefaultView(view),
      },
      {
        id: "delete",
        label: ft("tables.views.delete_btn"),
        icon: "trash",
        danger: true,
        disabled: busy || !view.can_edit,
        dividerBefore: true,
        testid: "view-delete-btn",
        onSelect: () => void onDeleteView(view),
      },
    ];
  });
</script>

<div
  class="nk-sv-inline"
  aria-label={ft("tables.views.section_label")}
  data-testid="saved-views-bar"
>
  {#if sortedViews.length > 0}
    <div
      class="nk-sv-tabs"
      role="tablist"
      aria-label={ft("tables.views.section_label")}
    >
      <button
        type="button"
        role="tab"
        aria-selected={activeViewUid === null}
        class="nk-sv-tab liquid-glass-chip"
        class:is-active={activeViewUid === null}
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
          class="nk-sv-tab liquid-glass-chip"
          class:is-active={activeViewUid === v.view_uid}
          disabled={busy}
          data-testid={`view-tab-${v.view_uid}`}
          data-is-default={v.is_default ? "true" : "false"}
          data-is-favorite={v.is_favorite ? "true" : "false"}
          data-scope={v.scope}
          data-view-type={v.view_type}
          title={`${v.name} · ${ft(`tables.views.type.${v.view_type}`)} · ${ft(`tables.views.scope.${v.scope}`)}`}
          onclick={() => handleSelectViewTab(v.view_uid)}
        >
          {#if v.is_favorite}
            <span class="nk-sv-star" aria-hidden="true">★</span>
            <span class="nk-sr-only">{ft("tables.views.favorited_badge")}</span>
          {/if}
          <span class="nk-sv-tab-name">{v.name}</span>
          {#if v.is_default}
            <span class="nk-sv-dot" aria-label={ft("tables.views.default_badge")} title={ft("tables.views.default_badge")}></span>
          {/if}
        </button>
      {/each}
    </div>
  {/if}

  {#if activeView}
    <ActionMenu
      items={activeViewMenuItems}
      label={ft("tables.view_actions_menu")}
      triggerIcon="more-horizontal"
      align="left"
      compact={true}
      testid="view-actions-menu-btn"
      menuTestid="view-actions-toolbar"
    />
    {#if !activeView.can_edit}
      <span class="nk-badge nk-badge--muted nk-sv-readonly" data-testid="view-readonly-hint">
        {ft("tables.views.readonly_hint")}
      </span>
    {/if}
  {/if}

  {#if renaming && activeView && activeView.can_edit}
    <form
      class="nk-sv-rename-inline"
      aria-label={ft("tables.views.rename_form_label")}
      onsubmit={handleRenameSubmit}
      data-testid="view-rename-form"
    >
      <input
        class="nk-input nk-sv-rename-input"
        type="text"
        aria-label={ft("tables.views.rename_input_label")}
        data-testid="view-rename-input"
        bind:value={renameDraft}
      />
      <button
        type="submit"
        class="nk-button nk-button-primary nk-sv-sm-btn"
        disabled={busy || !renameDraft.trim()}
        data-testid="view-rename-confirm-btn"
      >
        {ft("tables.field_save_btn")}
      </button>
      <button
        type="button"
        class="nk-btn-ghost nk-sv-sm-btn"
        disabled={busy}
        data-testid="view-rename-cancel-btn"
        onclick={cancelRename}
      >
        {ft("tables.field_cancel_btn")}
      </button>
    </form>
  {/if}

  <Popover
    bind:open={createPopoverOpen}
    align="left"
    width="18.5rem"
    label={ft("tables.views.create_form_label")}
    testid="view-create-popover"
  >
    {#snippet trigger({ toggle, open })}
      <button
        type="button"
        class="nk-btn-ghost nk-sv-new-btn"
        class:is-active={open}
        disabled={busy}
        aria-expanded={open}
        aria-label={ft("tables.views.new_btn")}
        title={ft("tables.views.new_btn")}
        data-testid="view-create-open-btn"
        onclick={() => openCreatePopover(toggle)}
      >
        <Icon name="plus" size={14} />
        <span>{ft("tables.views.new_btn")}</span>
      </button>
    {/snippet}
    {#snippet children({ close })}
      <form
        class="nk-sv-create-form"
        aria-label={ft("tables.views.create_form_label")}
        onsubmit={(ev) => void handleCreateSubmit(ev, close)}
        data-testid="view-create-form"
      >
        <div class="nk-sv-pop-title">{ft("tables.views.create_form_label")}</div>
        <input
          class="nk-input"
          type="text"
          aria-label={ft("tables.views.name_placeholder")}
          placeholder={ft("tables.views.name_placeholder")}
          data-testid="view-create-name-input"
          bind:value={newViewName}
        />

        {#if showViewTypeSelect}
          <label class="nk-sv-field">
            <span>{ft("tables.views.type_label")}</span>
            <select
              class="nk-input"
              aria-label={ft("tables.views.type_label")}
              data-testid="view-create-type-select"
              bind:value={newViewType}
            >
              {#each allowedViewTypes as vt (vt)}
                <option value={vt}>{ft(`tables.views.type.${vt}`)}</option>
              {/each}
            </select>
          </label>
        {/if}

        <label class="nk-sv-field">
          <span>{ft("tables.views.scope_label")}</span>
          <select
            class="nk-input"
            aria-label={ft("tables.views.scope_label")}
            data-testid="view-create-scope-select"
            bind:value={newViewScope}
          >
            <option value="personal">{ft("tables.views.scope.personal")}</option>
            {#if isProjectAdmin}
              <option value="shared">{ft("tables.views.scope.shared")}</option>
            {/if}
          </select>
        </label>

        <div class="nk-sv-form-foot">
          <button
            type="button"
            class="nk-btn-ghost"
            disabled={busy}
            data-testid="view-create-cancel-btn"
            onclick={close}
          >
            {ft("tables.field_cancel_btn")}
          </button>
          <button
            type="submit"
            class="nk-button nk-button-primary"
            disabled={busy || !newViewName.trim()}
            data-testid="view-create-submit-btn"
          >
            {ft("tables.views.create_submit")}
          </button>
        </div>
      </form>
    {/snippet}
  </Popover>
</div>

<style>
  .nk-sv-inline {
    display: inline-flex;
    align-items: center;
    gap: 0.25rem;
    min-width: 0;
    flex-wrap: wrap;
  }

  .nk-sv-tabs {
    display: inline-flex;
    align-items: center;
    gap: 0.15rem;
    min-width: 0;
    flex-wrap: wrap;
  }

  .nk-sv-tab {
    font: inherit;
    display: inline-flex;
    align-items: center;
    gap: 0.3rem;
    padding: 0.28rem 0.6rem;
    border: 1px solid transparent;
    border-radius: 6px;
    background: transparent;
    color: var(--nk-text-muted);
    font-size: 0.83rem;
    font-weight: 500;
    cursor: pointer;
    transition: background 120ms ease, color 120ms ease, border-color 120ms ease;
    max-width: 11rem;
  }

  .nk-sv-tab:hover:not(:disabled) {
    background: var(--nk-surface-hover);
    color: var(--nk-text);
  }

  .nk-sv-tab.is-active {
    background: var(--nk-accent-soft);
    color: var(--nk-accent);
    font-weight: 600;
  }

  .nk-sv-tab-name {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .nk-sv-star {
    color: var(--nk-warning, #d97706);
    font-size: 0.82rem;
    line-height: 1;
  }

  .nk-sv-dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--nk-accent);
    flex-shrink: 0;
  }

  .nk-sv-new-btn {
    padding: 0.25rem 0.5rem;
    font-size: 0.82rem;
    gap: 0.25rem;
  }

  .nk-sv-create-form {
    display: flex;
    flex-direction: column;
    gap: 0.65rem;
  }

  .nk-sv-pop-title {
    font-size: 0.88rem;
    font-weight: 650;
    color: var(--nk-text);
  }

  .nk-sv-field {
    display: flex;
    flex-direction: column;
    gap: 0.25rem;
    font-size: 0.8rem;
    color: var(--nk-text-muted);
  }

  .nk-sv-form-foot {
    display: flex;
    justify-content: flex-end;
    gap: 0.4rem;
    margin-top: 0.15rem;
  }

  .nk-sv-rename-inline {
    display: inline-flex;
    align-items: center;
    gap: 0.25rem;
  }

  .nk-sv-rename-input {
    width: 9.5rem;
    padding: 0.22rem 0.45rem;
    font-size: 0.82rem;
  }

  .nk-sv-sm-btn {
    padding: 0.22rem 0.5rem;
    font-size: 0.8rem;
  }

  .nk-sv-readonly {
    margin: 0;
    padding: 0.25rem 0.4rem;
    font-size: 0.78rem;
    color: var(--nk-text-muted);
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

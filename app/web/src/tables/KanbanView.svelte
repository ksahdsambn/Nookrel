<!--
  T072: Structured Table Kanban View — grouped by `status` or `single_select`,
  HTML5 drag-and-drop & accessible quick-move write-back with optimistic version check.
  Drag and quick-move are disabled when `can_drag` is false (e.g. Viewer role).
  Zero hardcoded UI strings: every label resolves through `ft(...)`.
-->
<script lang="ts">
  import { apiRequest, type ApiError } from "../api/client";
  import { spotlight } from "../ui/liquidGlass";
  import type {
    FieldDef,
    FilterGroup,
    KanbanBoardPayload,
    KanbanCard,
    KanbanColumn,
    RecordItem,
    Translator,
  } from "./types";

  let {
    ft,
    projectUid,
    tableUid,
    fields,
    viewUid = null,
    activeFilter = null,
    groupByFieldUid = null,
    refreshVersion = 0,
    onGroupByChange,
    onRecordMoved,
    onOpenRecordDetail,
  }: {
    ft: Translator;
    projectUid: string;
    tableUid: string;
    fields: FieldDef[];
    viewUid?: string | null;
    activeFilter?: FilterGroup | null;
    groupByFieldUid?: string | null;
    refreshVersion?: number;
    onGroupByChange?: (fieldUid: string) => void;
    onRecordMoved?: (record: RecordItem) => void;
    onOpenRecordDetail: (recordUid: string) => void;
  } = $props();

  const groupableFields = $derived(
    fields.filter((f) => f.field_type === "status" || f.field_type === "single_select"),
  );

  let selectedFieldUid = $state("");
  let board = $state<KanbanBoardPayload | null>(null);
  let loading = $state(false);
  let movingRecordUid = $state<string | null>(null);
  let errorMsg = $state<string | null>(null);
  let draggingCard = $state<KanbanCard | null>(null);
  let dragOverColKey = $state<string | null>(null);

  let requestSeq = 0;
  let lastLoadedResolvedKey = "";

  const displayGroupByFieldUid = $derived(
    selectedFieldUid || board?.group_by_field_uid || groupableFields[0]?.field_uid || "",
  );

  function hasFilterConditions(group: FilterGroup | null | undefined): boolean {
    if (!group || !Array.isArray(group.nodes)) return false;
    for (const node of group.nodes) {
      if (node.kind === "condition") return true;
      if (hasFilterConditions(node)) return true;
    }
    return false;
  }

  function formatErr(err: unknown): string {
    if (err && typeof err === "object" && "message_id" in err) {
      return ft((err as ApiError).message_id);
    }
    return ft("system.error.internal");
  }

  function unwrapKanbanBoard(
    raw: KanbanBoardPayload | { kanban?: KanbanBoardPayload },
  ): KanbanBoardPayload {
    if (raw && typeof raw === "object" && "kanban" in raw && raw.kanban) {
      return raw.kanban;
    }
    return raw as KanbanBoardPayload;
  }

  function columnLabel(col: KanbanColumn): string {
    if (col.key === "__uncategorized__" || col.key === "__empty__" || !col.label.trim()) {
      return ft("tables.kanban.uncategorized");
    }
    return col.label;
  }

  function buildBoardKey(
    pUid: string,
    tUid: string,
    vUid: string | null,
    gUid: string,
    filterJson: string,
    rev: number,
  ): string {
    return `${pUid}|${tUid}|${vUid ?? ""}|${gUid}|${filterJson}|${rev}`;
  }

  $effect(() => {
    const propUid = groupByFieldUid ?? "";
    if (propUid !== selectedFieldUid) {
      selectedFieldUid = propUid;
    }
  });

  async function loadBoard(force = false): Promise<void> {
    if (groupableFields.length === 0) {
      board = null;
      errorMsg = null;
      loading = false;
      lastLoadedResolvedKey = "";
      return;
    }
    const effectiveFilter = hasFilterConditions(activeFilter) ? activeFilter : null;
    const filterJson = effectiveFilter ? JSON.stringify(effectiveFilter) : "";
    const reqGroupBy =
      selectedFieldUid && groupableFields.some((f) => f.field_uid === selectedFieldUid)
        ? selectedFieldUid
        : "";
    const candidateKey = buildBoardKey(
      projectUid,
      tableUid,
      viewUid,
      reqGroupBy,
      filterJson,
      refreshVersion,
    );
    if (!force && reqGroupBy && candidateKey === lastLoadedResolvedKey) {
      return;
    }

    const seq = ++requestSeq;
    loading = true;
    errorMsg = null;
    try {
      const raw = await apiRequest<KanbanBoardPayload | { kanban?: KanbanBoardPayload }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}/views/kanban/query`,
        {
          method: "POST",
          csrf: true,
          body: {
            view_uid: viewUid,
            group_by_field_uid: reqGroupBy || null,
            filter: effectiveFilter,
          },
        },
      );
      if (seq !== requestSeq) return;
      const payload = unwrapKanbanBoard(raw);
      board = payload;
      lastLoadedResolvedKey = buildBoardKey(
        projectUid,
        tableUid,
        viewUid,
        payload.group_by_field_uid,
        filterJson,
        refreshVersion,
      );
      if (payload.group_by_field_uid && payload.group_by_field_uid !== selectedFieldUid) {
        selectedFieldUid = payload.group_by_field_uid;
        onGroupByChange?.(payload.group_by_field_uid);
      }
    } catch (err) {
      if (seq !== requestSeq) return;
      board = null;
      errorMsg = formatErr(err);
    } finally {
      if (seq === requestSeq) {
        loading = false;
      }
    }
  }

  $effect(() => {
    void projectUid;
    void tableUid;
    void viewUid;
    void selectedFieldUid;
    void JSON.stringify(activeFilter);
    void groupableFields.map((f) => f.field_uid).join(",");
    void refreshVersion;
    void loadBoard(false);
  });

  function handleGroupBySelectChange(ev: Event): void {
    const next = (ev.currentTarget as HTMLSelectElement).value;
    selectedFieldUid = next;
    lastLoadedResolvedKey = "";
    onGroupByChange?.(next);
  }

  function findCardByRecordUid(recordUid: string): KanbanCard | null {
    if (!board) return null;
    for (const col of board.columns) {
      for (const c of col.cards) {
        if (c.record_uid === recordUid) return c;
      }
    }
    return null;
  }

  async function moveCard(card: KanbanCard, targetColumnKey: string): Promise<void> {
    if (!board || !board.can_drag) return;
    if (card.column_key === targetColumnKey) return;
    errorMsg = null;
    movingRecordUid = card.record_uid;
    try {
      const targetOption =
        targetColumnKey === "__uncategorized__" || targetColumnKey === "__empty__"
          ? null
          : targetColumnKey;
      const res = await apiRequest<{ record: RecordItem }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}/views/kanban/move`,
        {
          method: "POST",
          csrf: true,
          body: {
            record_uid: card.record_uid,
            group_by_field_uid: board.group_by_field_uid,
            target_option: targetOption,
            expected_version: card.version,
          },
        },
      );
      if (res && res.record) {
        onRecordMoved?.(res.record);
      }
      await loadBoard(true);
    } catch (err) {
      errorMsg = formatErr(err);
      await loadBoard(true);
    } finally {
      movingRecordUid = null;
    }
  }

  function handleCardDragStart(ev: DragEvent, card: KanbanCard): void {
    if (!board?.can_drag) {
      ev.preventDefault();
      return;
    }
    draggingCard = card;
    if (ev.dataTransfer) {
      ev.dataTransfer.effectAllowed = "move";
      ev.dataTransfer.setData("text/plain", card.record_uid);
    }
  }

  function handleCardDragEnd(): void {
    draggingCard = null;
    dragOverColKey = null;
  }

  function handleColDragOver(ev: DragEvent, colKey: string): void {
    if (!board?.can_drag) return;
    ev.preventDefault();
    if (ev.dataTransfer) {
      ev.dataTransfer.dropEffect = "move";
    }
    if (dragOverColKey !== colKey) {
      dragOverColKey = colKey;
    }
  }

  function handleColDragLeave(ev: DragEvent, colKey: string): void {
    const current = ev.currentTarget as HTMLElement | null;
    const related = ev.relatedTarget as Node | null;
    if (current && related && current.contains(related)) {
      return;
    }
    if (dragOverColKey === colKey) {
      dragOverColKey = null;
    }
  }

  function handleColDrop(ev: DragEvent, colKey: string): void {
    ev.preventDefault();
    dragOverColKey = null;
    if (!board?.can_drag) return;
    const transferredUid = ev.dataTransfer?.getData("text/plain") ?? "";
    const card = draggingCard ?? (transferredUid ? findCardByRecordUid(transferredUid) : null);
    draggingCard = null;
    if (card) {
      void moveCard(card, colKey);
    }
  }

  function handleCardQuickMove(ev: Event, card: KanbanCard): void {
    const targetKey = (ev.currentTarget as HTMLSelectElement).value;
    void moveCard(card, targetKey);
  }

  function handleOpenCardTitle(recordUid: string): void {
    onOpenRecordDetail(recordUid);
  }
</script>

<section
  class="nk-kanban-wrap"
  aria-label={ft("tables.view.kanban")}
  data-testid="table-kanban-view"
>
  <header class="nk-kanban-toolbar">
    <label for="kanban-groupby-select" class="nk-kanban-label">
      {ft("tables.kanban.group_by_label")}
    </label>
    <select
      id="kanban-groupby-select"
      class="nk-input nk-kanban-select"
      value={displayGroupByFieldUid}
      disabled={groupableFields.length === 0 || movingRecordUid !== null}
      data-testid="kanban-groupby-select"
      onchange={handleGroupBySelectChange}
    >
      {#each groupableFields as f (f.field_uid)}
        <option value={f.field_uid}>{f.name}</option>
      {/each}
    </select>
    {#if board && !board.can_drag}
      <span class="nk-muted nk-kanban-readonly" data-testid="kanban-readonly-notice">
        {ft("tables.kanban.drag_disabled_readonly")}
      </span>
    {/if}
  </header>

  {#if errorMsg}
    <div class="nk-alert-error" role="alert" data-testid="kanban-error">{errorMsg}</div>
  {/if}

  {#if loading && !board}
    <p class="nk-muted">{ft("tables.detail.loading")}</p>
  {:else if !board}
    <p class="nk-muted" data-testid="kanban-no-group-field">{ft("tables.kanban.no_group_field")}</p>
  {:else}
    <div class="nk-kanban-columns">
      {#each board.columns as col (col.key)}
        {@const label = columnLabel(col)}
        <div
          class="nk-kanban-col nk-spotlight"
          class:is-drag-over={dragOverColKey === col.key}
          use:spotlight
          role="region"
          aria-label={label}
          data-testid={`kanban-col-${col.key}`}
          ondragover={(e) => handleColDragOver(e, col.key)}
          ondragleave={(e) => handleColDragLeave(e, col.key)}
          ondrop={(e) => handleColDrop(e, col.key)}
        >
          <div class="nk-kanban-col-head">
            <div class="nk-kanban-col-title">
              {#if col.color}
                <span
                  class="nk-kanban-col-dot"
                  aria-hidden="true"
                  style={`background: ${col.color};`}
                ></span>
              {/if}
              <strong>{label}</strong>
            </div>
            <span class="nk-muted nk-kanban-col-count" data-testid={`kanban-col-count-${col.key}`}>
              {col.count}
            </span>
          </div>

          <div class="nk-kanban-cards">
            {#if col.cards.length === 0}
              <p class="nk-muted nk-kanban-empty-col">{ft("tables.kanban.empty_column")}</p>
            {:else}
              {#each col.cards as card (card.record_uid)}
                <article
                  class="nk-kanban-card"
                  class:is-draggable={board.can_drag}
                  draggable={board.can_drag}
                  data-can-drag={board.can_drag ? "true" : "false"}
                  data-record-version={String(card.version)}
                  data-testid={`kanban-card-${card.record_uid}`}
                  ondragstart={(e) => handleCardDragStart(e, card)}
                  ondragend={handleCardDragEnd}
                >
                  <button
                    type="button"
                    class="nk-card-title-btn"
                    data-testid={`kanban-card-title-${card.record_uid}`}
                    onclick={() => handleOpenCardTitle(card.record_uid)}
                  >
                    {card.title}
                  </button>
                  {#if board.can_drag}
                    <select
                      class="nk-input nk-kanban-move-select"
                      aria-label={`${ft("tables.kanban.move_to_label")}: ${card.title}`}
                      value={card.column_key}
                      disabled={movingRecordUid !== null}
                      data-testid={`kanban-card-move-${card.record_uid}`}
                      onchange={(e) => handleCardQuickMove(e, card)}
                    >
                      {#each board.columns as opt (opt.key)}
                        <option value={opt.key}>{columnLabel(opt)}</option>
                      {/each}
                    </select>
                  {/if}
                </article>
              {/each}
            {/if}
          </div>
        </div>
      {/each}
    </div>
  {/if}
</section>

<style>
  .nk-kanban-wrap {
    display: flex;
    flex-direction: column;
    gap: var(--nk-space-md, 1rem);
  }
  .nk-kanban-toolbar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--nk-space-sm, 0.5rem);
  }
  .nk-kanban-label {
    font-weight: 600;
    font-size: 0.9rem;
  }
  .nk-kanban-select {
    width: auto;
    min-width: 10rem;
    max-width: 16rem;
    padding: 0.35rem 0.6rem;
  }
  .nk-kanban-readonly {
    font-size: 0.875rem;
  }
  .nk-kanban-columns {
    display: flex;
    gap: var(--nk-space-md, 1rem);
    overflow-x: auto;
    padding-bottom: var(--nk-space-sm, 0.5rem);
    align-items: flex-start;
  }
  .nk-kanban-col {
    flex: 0 0 18.5rem;
    min-height: 12rem;
    background: var(--nk-surface-subtle);
    border: 1px solid var(--glass-border, var(--nk-hairline));
    border-radius: var(--nk-radius-lg, 18px);
    padding: 0.75rem;
    display: flex;
    flex-direction: column;
    gap: 0.55rem;
  }
  .nk-kanban-col.is-drag-over {
    border-color: var(--nk-accent, #1d4ed8);
    box-shadow: 0 0 0 2px rgba(29, 78, 216, 0.18);
  }
  .nk-kanban-col-head {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 0.4rem;
    padding: 0.15rem 0.25rem;
  }
  .nk-kanban-col-title {
    display: inline-flex;
    align-items: center;
    gap: 0.35rem;
    min-width: 0;
  }
  .nk-kanban-col-dot {
    display: inline-block;
    width: 0.6rem;
    height: 0.6rem;
    border-radius: 50%;
    flex-shrink: 0;
  }
  .nk-kanban-col-count {
    font-variant-numeric: tabular-nums;
    font-size: 0.85rem;
  }
  .nk-kanban-cards {
    display: flex;
    flex-direction: column;
    gap: var(--nk-space-xs, 0.25rem);
    min-height: 6rem;
  }
  .nk-kanban-empty-col {
    margin: 0.25rem;
    font-size: 0.85rem;
  }
  .nk-kanban-card {
    background: var(--nk-surface-subtle);
    border: 1px solid var(--nk-hairline, var(--nk-border));
    border-radius: 12px;
    padding: 0.6rem 0.65rem;
    display: flex;
    flex-direction: column;
    gap: 0.35rem;
    transition: background 120ms ease, border-color 120ms ease;
  }
  .nk-kanban-card:hover {
    background: var(--nk-surface-hover);
    border-color: var(--nk-border);
  }
  .nk-kanban-card.is-draggable {
    cursor: grab;
  }
  .nk-card-title-btn {
    background: transparent;
    border: none;
    text-align: left;
    font-weight: 600;
    font-size: 0.95rem;
    cursor: pointer;
    padding: 0;
    color: var(--nk-text, #0f172a);
  }
  .nk-card-title-btn:hover {
    color: var(--nk-accent, #1d4ed8);
    text-decoration: underline;
  }
  .nk-kanban-move-select {
    font-size: 0.82rem;
    padding: 0.25rem 0.45rem;
  }
</style>

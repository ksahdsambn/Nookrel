<script module lang="ts">
  export type { GridFieldDef, GridLeaseSnapshot, GridRecordItem } from "./types";
  export type { CellCoord, CellRange } from "./gridSelection.svelte";

  export type GridBatchOp =
    | { op: "create"; values: Record<string, unknown> }
    | {
        op: "update";
        record_uid: string;
        values: Record<string, unknown>;
        expected_version?: number;
        lease_token?: string;
      }
    | {
        op: "delete";
        record_uid: string;
        expected_version?: number;
        lease_token?: string;
      };

  export type ConditionalOperator =
    | "equals"
    | "not_equals"
    | "contains"
    | "gt"
    | "lt"
    | "is_empty"
    | "not_empty";

  export type ConditionalTone = "success" | "warning" | "danger" | "info";

  export interface ConditionalFormatRule {
    id: string;
    fieldUid: string;
    operator: ConditionalOperator;
    value: string;
    tone: ConditionalTone;
  }

  export type SummaryMode = "none" | "count" | "non_empty" | "sum" | "avg" | "min" | "max";

  export interface GridLayoutConfig {
    colWidths: Record<string, number>;
    rowHeight: number;
    frozenCount: number;
    hiddenFieldUids: string[];
    hiddenRowUids: string[];
    wrapText: boolean;
    conditionalRules: ConditionalFormatRule[];
    summaryModes: Record<string, SummaryMode>;
  }

  export interface GridControlsState {
    canUndo: boolean;
    canRedo: boolean;
    frozenCount: number;
    maxFreezeCount: number;
    rowHeight: number;
    wrapText: boolean;
    fullscreen: boolean;
    findPanelOpen: boolean;
    columnsMenuOpen: boolean;
    condPanelOpen: boolean;
    summaryFooterVisible: boolean;
    selectedCellCount: number;
    selectedRowCount: number;
    hiddenRowCount: number;
  }

  export { BoundedPageCache } from "./pageCache";
</script>

<script lang="ts">
  import { onDestroy, onMount, tick } from "svelte";
  import type { Locale, MessageParams } from "../i18n/index";
  import Icon from "../ui/Icon.svelte";
  import { liquidGlass } from "../ui/liquidGlass";
  import Popover from "../ui/Popover.svelte";
  import {
    formatComputedTimestamp,
    formatDerivedCellValue,
    formatDerivedErrorLabel,
    formatDerivedValue,
    getComputedError,
    getComputedStatus,
    getDerivedError,
    hasLastValidValue,
    isRedactedCell,
  } from "./derivedFormat";
  import {
    collectSelectedCellsOrdered,
    computeSelectedCellCount,
    GridSelectionController,
    resolveCellRangeBounds,
    type CellCoord,
    type CellRange,
  } from "./gridSelection.svelte";
  import type { GridFieldDef, GridLeaseSnapshot, GridRecordItem } from "./types";

  type Translator = (id: string, params?: MessageParams) => string;

  interface PasteIssue {
    id: string;
    matrixRow: number;
    matrixCol: number;
    recordUid: string | null;
    fieldUid: string | null;
    locationLabel: string;
    rawValue: string;
    reasonKey: string;
    category: "duplicate" | "invalid" | "readonly" | "out_of_range";
    editable: boolean;
  }

  interface PasteTargetCell {
    matrixRow: number;
    matrixCol: number;
    recordUid: string;
    fieldUid: string;
    parsedValue: unknown;
  }

  interface PastePrecheckResult {
    rowCount: number;
    colCount: number;
    validCells: PasteTargetCell[];
    issues: PasteIssue[];
    hiddenRowsInSpan: number;
  }

  interface UndoCellChange {
    recordUid: string;
    fieldUid: string;
    before: unknown;
    after: unknown;
  }

  interface UndoEntry {
    changes: UndoCellChange[];
  }

  const READONLY_FIELD_TYPES = new Set([
    "auto_number",
    "created_at",
    "created_by",
    "updated_at",
    "updated_by",
    "formula",
    "lookup",
    "rollup",
    "relation",
  ]);

  const REFERENCE_FIELD_TYPES = new Set([
    "member",
    "agent",
    "task",
    "document",
    "attachment",
  ]);

  interface GridReferenceCandidate {
    uid: string;
    label: string;
  }

  const ROW_HEADER_WIDTH = 84;
  const ADD_COL_WIDTH = 44;
  const DEFAULT_COL_WIDTH = 168;
  const MIN_COL_WIDTH = 80;
  const MAX_COL_WIDTH = 520;
  const ROW_OVERSCAN = 4;
  const COL_OVERSCAN = 2;
  const MAX_RENDERED_ROWS = 48;
  const MAX_RENDERED_SCROLL_COLS = 18;
  const MAX_UNDO_STEPS = 50;
  const PAGE_SIZE = 50;
  const MAX_CACHED_PAGES = 10;

  let {
    ft,
    locale = "zh-CN",
    userUid = "",
    tableUid,
    fields,
    records,
    totalRecordCount,
    canWrite = true,
    busy = false,
    hasMore = false,
    hideToolbar = false,
    recordLeasesByUid = {},
    refCandidatesByKind = {},
    initialLayout,
    onBatchRecords,
    onCreateRecord,
    onOpenNewRecordForm,
    onAddField,
    onRenameField,
    onDeleteField,
    onSetPrimaryField,
    onReorderFields,
    onReorderRecords,
    onLoadMore,
    onLayoutChange,
    onOpenRecordDetail,
    onSelectionChange,
    onOpenFieldsDrawer,
    onControlsStateChange,
  }: {
    ft: Translator;
    locale?: Locale;
    userUid?: string;
    tableUid: string;
    fields: GridFieldDef[];
    records: GridRecordItem[];
    totalRecordCount?: number;
    canWrite?: boolean;
    busy?: boolean;
    hasMore?: boolean;
    hideToolbar?: boolean;
    recordLeasesByUid?: Record<string, GridLeaseSnapshot>;
    refCandidatesByKind?: Record<string, GridReferenceCandidate[]>;
    initialLayout?: Partial<GridLayoutConfig> | null | undefined;
    onBatchRecords: (ops: GridBatchOp[]) => Promise<boolean>;
    onCreateRecord?: (values?: Record<string, unknown>) => Promise<GridRecordItem | null | void>;
    onOpenNewRecordForm?: (prefill?: Record<string, unknown>) => void | Promise<void>;
    onAddField?: (name: string, fieldType: string, config?: Record<string, unknown>) => Promise<void>;
    onRenameField?: (fieldUid: string, nextName: string) => Promise<void>;
    onDeleteField?: (fieldUid: string) => Promise<void>;
    onSetPrimaryField?: (fieldUid: string) => Promise<void> | void;
    onReorderFields?: (fieldUids: string[]) => Promise<void>;
    onReorderRecords?: (recordUids: string[]) => Promise<void>;
    onLoadMore?: () => Promise<void>;
    onLayoutChange?: (layout: GridLayoutConfig) => void;
    onOpenRecordDetail?: (recordUid: string) => void;
    onSelectionChange?: (selectedRecordUids: string[]) => void;
    onOpenFieldsDrawer?: () => void;
    onControlsStateChange?: (state: GridControlsState) => void;
  } = $props();

  // ---- Layout & View State (T067) ----
  let colWidths = $state<Record<string, number>>({});
  let rowHeight = $state<number>(42);
  let frozenCount = $state<number>(1);
  let hiddenFieldUids = $state<string[]>([]);
  let hiddenRowUids = $state<string[]>([]);
  let wrapText = $state<boolean>(false);
  let conditionalRules = $state<ConditionalFormatRule[]>([]);
  let summaryModes = $state<Record<string, SummaryMode>>({});

  let lastAppliedLayoutTableUid = $state<string>("");
  let hasAppliedLoadedLayoutForTable = $state<boolean>(false);
  let userModifiedLayoutForTable = $state<boolean>(false);

  function applyLayoutConfig(layout?: Partial<GridLayoutConfig> | null): void {
    colWidths = { ...(layout?.colWidths ?? {}) };
    rowHeight = layout?.rowHeight ?? 42;
    frozenCount = layout?.frozenCount ?? 1;
    hiddenFieldUids = [...(layout?.hiddenFieldUids ?? [])];
    hiddenRowUids = [...(layout?.hiddenRowUids ?? [])];
    wrapText = layout?.wrapText ?? false;
    conditionalRules = [...(layout?.conditionalRules ?? [])];
    summaryModes = { ...(layout?.summaryModes ?? {}) };
  }

  $effect(() => {
    const incoming = initialLayout;
    if (tableUid !== lastAppliedLayoutTableUid) {
      lastAppliedLayoutTableUid = tableUid;
      userModifiedLayoutForTable = false;
      applyLayoutConfig(incoming);
      hasAppliedLoadedLayoutForTable = Boolean(incoming);
      // Reset transient overlays & selection on table switch
      editingCell = null;
      pendingNewRow = null;
      pendingNewRowDraft = "";
      pendingNewRowComposing = false;
      renamingHeaderFieldUid = null;
      renamingHeaderDraft = "";
      renamingHeaderComposing = false;
      contextMenu = null;
      pasteModalOpen = false;
      findPanelOpen = false;
      quickAddDraft = {};
      quickAddBoolDraft = {};
      summaryFooterPref = "auto";
      sel.reset();
      undoStack = [];
      redoStack = [];
    } else if (!hasAppliedLoadedLayoutForTable && !userModifiedLayoutForTable && incoming) {
      applyLayoutConfig(incoming);
      hasAppliedLoadedLayoutForTable = true;
    }
  });

  function emitLayout(): void {
    userModifiedLayoutForTable = true;
    onLayoutChange?.({
      colWidths: { ...colWidths },
      rowHeight,
      frozenCount,
      hiddenFieldUids: [...hiddenFieldUids],
      hiddenRowUids: [...hiddenRowUids],
      wrapText,
      conditionalRules: [...conditionalRules],
      summaryModes: { ...summaryModes },
    });
  }

  // ---- Bounded Page Window Telemetry (T065: O(1) without scroll-triggered array slicing) ----
  const cachedPageCount = $derived(
    records.length === 0 ? 0 : Math.min(MAX_CACHED_PAGES, Math.ceil(records.length / PAGE_SIZE)),
  );

  // ---- Viewport & Scroll Virtualization State (T065) ----
  let viewportEl = $state<HTMLDivElement | null>(null);
  let scrollTop = $state<number>(0);
  let scrollLeft = $state<number>(0);
  let viewportHeight = $state<number>(460);
  let viewportWidth = $state<number>(920);
  let fullscreen = $state<boolean>(false);
  let savedWindowScrollY = 0;
  let savedGridScrollTop = 0;
  let savedGridScrollLeft = 0;

  // ---- Status Feedback ----
  let noticeMsg = $state<string | null>(null);
  let localBusy = $state<boolean>(false);

  // ---- Derived Visible Columns & Rows ----
  const hiddenFieldSet = $derived(new Set(hiddenFieldUids));
  const hiddenRowSet = $derived(new Set(hiddenRowUids));

  const visibleFields = $derived(fields.filter((f) => !hiddenFieldSet.has(f.field_uid)));
  const visibleRecords = $derived(records.filter((r) => !hiddenRowSet.has(r.record_uid)));

  const effectiveRowHeight = $derived(
    wrapText ? Math.max(rowHeight, 56) : Math.max(28, Math.min(140, rowHeight)),
  );

  const clampedFrozenCount = $derived(
    Math.max(0, Math.min(frozenCount, Math.min(5, visibleFields.length))),
  );
  const frozenCols = $derived(visibleFields.slice(0, clampedFrozenCount));
  const scrollableCols = $derived(visibleFields.slice(clampedFrozenCount));

  function getColWidth(fieldUid: string): number {
    const w = colWidths[fieldUid];
    if (typeof w === "number" && Number.isFinite(w)) {
      return Math.max(MIN_COL_WIDTH, Math.min(MAX_COL_WIDTH, w));
    }
    return DEFAULT_COL_WIDTH;
  }

  const frozenColOffsets = $derived.by(() => {
    const offsets: number[] = [];
    let acc = ROW_HEADER_WIDTH;
    for (const col of frozenCols) {
      offsets.push(acc);
      acc += getColWidth(col.field_uid);
    }
    return { offsets, totalWidth: acc };
  });

  const scrollColMetrics = $derived.by(() => {
    const offsets: number[] = [0];
    let acc = 0;
    for (const col of scrollableCols) {
      acc += getColWidth(col.field_uid);
      offsets.push(acc);
    }
    return { offsets, totalWidth: acc };
  });

  function findFirstVisibleColIndex(offsets: number[], targetLeft: number): number {
    let lo = 0;
    let hi = Math.max(0, offsets.length - 2);
    while (lo < hi) {
      const mid = (lo + hi) >>> 1;
      const rightEdge = offsets[mid + 1] ?? 0;
      if (rightEdge <= targetLeft) {
        lo = mid + 1;
      } else {
        hi = mid;
      }
    }
    return lo;
  }

  const visibleRowStart = $derived(
    Math.max(0, Math.floor(scrollTop / effectiveRowHeight) - ROW_OVERSCAN),
  );
  const visibleRowEnd = $derived(
    Math.min(
      visibleRecords.length,
      Math.min(
        visibleRowStart + MAX_RENDERED_ROWS,
        Math.ceil((scrollTop + viewportHeight) / effectiveRowHeight) + ROW_OVERSCAN,
      ),
    ),
  );
  const renderedRows = $derived.by(() => {
    const out: Array<{ rec: GridRecordItem; rowIdx: number }> = [];
    for (let i = visibleRowStart; i < visibleRowEnd; i += 1) {
      const rec = visibleRecords[i];
      if (rec) out.push({ rec, rowIdx: i });
    }
    return out;
  });

  const visibleColRange = $derived.by(() => {
    if (scrollableCols.length === 0) return { start: 0, end: 0 };
    const scrollableViewportWidth = Math.max(160, viewportWidth - frozenColOffsets.totalWidth);
    const first = findFirstVisibleColIndex(scrollColMetrics.offsets, scrollLeft);
    const start = Math.max(0, first - COL_OVERSCAN);
    let end = start;
    const rightBound = scrollLeft + scrollableViewportWidth;
    while (
      end < scrollableCols.length &&
      end - start < MAX_RENDERED_SCROLL_COLS &&
      (scrollColMetrics.offsets[end] ?? 0) < rightBound
    ) {
      end += 1;
    }
    end = Math.min(scrollableCols.length, end + COL_OVERSCAN);
    if (end - start > MAX_RENDERED_SCROLL_COLS) {
      end = start + MAX_RENDERED_SCROLL_COLS;
    }
    return { start, end };
  });

  const renderedScrollCols = $derived.by(() => {
    const out: Array<{ field: GridFieldDef; colIdx: number; left: number; width: number }> = [];
    for (let i = visibleColRange.start; i < visibleColRange.end; i += 1) {
      const field = scrollableCols[i];
      if (!field) continue;
      out.push({
        field,
        colIdx: clampedFrozenCount + i,
        left: scrollColMetrics.offsets[i] ?? 0,
        width: getColWidth(field.field_uid),
      });
    }
    return out;
  });

  const renderedCellCount = $derived(
    renderedRows.length * (frozenCols.length + renderedScrollCols.length),
  );

  // Fast lookup maps by stable UID
  const visibleRecordIndexByUid = $derived.by(() => {
    const map = new Map<string, number>();
    for (let i = 0; i < visibleRecords.length; i += 1) {
      const r = visibleRecords[i];
      if (r) map.set(r.record_uid, i);
    }
    return map;
  });

  const visibleFieldIndexByUid = $derived.by(() => {
    const map = new Map<string, number>();
    for (let i = 0; i < visibleFields.length; i += 1) {
      const f = visibleFields[i];
      if (f) map.set(f.field_uid, i);
    }
    return map;
  });

  const recordByUid = $derived.by(() => {
    const map = new Map<string, GridRecordItem>();
    for (const r of records) map.set(r.record_uid, r);
    return map;
  });

  const fieldByUid = $derived.by(() => {
    const map = new Map<string, GridFieldDef>();
    for (const f of fields) map.set(f.field_uid, f);
    return map;
  });

  // ---- Selection State Controller (Stable record_uid + field_uid, T065/T066) ----
  const sel = new GridSelectionController();

  // Inline Editing & IME Guard State (T065)
  let editingCell = $state<CellCoord | null>(null);
  let editDraft = $state<string>("");
  let editOriginalValue = $state<unknown>(null);
  let isComposing = $state<boolean>(false);
  let editorInputEl = $state<HTMLInputElement | HTMLTextAreaElement | null>(null);
  let editorSelectEl = $state<HTMLSelectElement | null>(null);
  let summaryFooterPref = $state<"auto" | "show" | "hide">("auto");
  const effectiveSummaryVisible = $derived(
    summaryFooterPref === "show"
      ? true
      : summaryFooterPref === "hide"
        ? false
        : visibleRecords.length > 0,
  );

  // Always-ready inline quick-add row state
  let quickAddDraft = $state<Record<string, string>>({});
  let quickAddBoolDraft = $state<Record<string, boolean>>({});
  let quickAddBusy = $state<boolean>(false);
  let quickAddComposing = $state<boolean>(false);
  let quickAddRowEl = $state<HTMLDivElement | null>(null);
  let quickAddInputEl = $state<HTMLInputElement | null>(null);
  let quickColInputEl = $state<HTMLInputElement | null>(null);

  // Staged inline new row (used when table has required columns without defaults)
  let pendingNewRow = $state<{
    values: Record<string, unknown>;
    editingFieldUid: string | null;
  } | null>(null);
  let pendingNewRowDraft = $state<string>("");
  let pendingNewRowBusy = $state<boolean>(false);
  let pendingNewRowComposing = $state<boolean>(false);
  let pendingNewRowEl = $state<HTMLDivElement | null>(null);
  let pendingNewRowInputEl = $state<HTMLInputElement | null>(null);
  let pendingNewRowSelectEl = $state<HTMLSelectElement | null>(null);

  // Direct inline column header rename state
  let renamingHeaderFieldUid = $state<string | null>(null);
  let renamingHeaderDraft = $state<string>("");
  let renamingHeaderBusy = $state<boolean>(false);
  let renamingHeaderComposing = $state<boolean>(false);
  let renamingHeaderInputEl = $state<HTMLInputElement | null>(null);

  // Single-click-to-edit tracker (zero conflict with drag selection)
  let pendingClickCell: {
    recordUid: string;
    fieldUid: string;
    x: number;
    y: number;
    wasFocused: boolean;
    wasEmpty: boolean;
  } | null = null;

  interface InlineSelectOption {
    id: string;
    label: string;
    color?: string;
  }

  function getSelectOptions(field: GridFieldDef): InlineSelectOption[] {
    const raw = field.config?.["options"];
    if (!Array.isArray(raw)) return [];
    const out: InlineSelectOption[] = [];
    for (const item of raw) {
      if (typeof item === "string" && item.trim() !== "") {
        out.push({ id: item, label: item });
      } else if (item && typeof item === "object" && !Array.isArray(item)) {
        const obj = item as Record<string, unknown>;
        const id = typeof obj["id"] === "string" ? obj["id"] : "";
        const label = typeof obj["label"] === "string" ? obj["label"] : id;
        const color = typeof obj["color"] === "string" ? obj["color"] : undefined;
        if (id) out.push(color !== undefined ? { id, label, color } : { id, label });
      }
    }
    return out;
  }

  function findSelectOption(field: GridFieldDef, rawVal: unknown): InlineSelectOption | null {
    if (typeof rawVal !== "string" || rawVal === "") return null;
    const trimmed = rawVal.trim();
    const opts = getSelectOptions(field);
    return (
      opts.find((o) => o.id === trimmed) ??
      opts.find((o) => o.label === trimmed) ??
      opts.find((o) => o.label.toLowerCase() === trimmed.toLowerCase()) ??
      null
    );
  }

  function isSingleRefField(field: GridFieldDef): boolean {
    return REFERENCE_FIELD_TYPES.has(field.field_type) && field.config?.["multiple"] !== true;
  }

  function getRefCandidates(field: GridFieldDef): GridReferenceCandidate[] {
    return refCandidatesByKind[field.field_type] ?? [];
  }

  function extractRefUidValue(val: unknown): string {
    if (val === null || val === undefined) return "";
    if (typeof val === "string") return val;
    if (typeof val === "object" && !Array.isArray(val)) {
      const obj = val as Record<string, unknown>;
      if (obj["stale"] === true) return "";
      if (typeof obj["ref_uid"] === "string") return obj["ref_uid"];
      if (typeof obj["uid"] === "string") return obj["uid"];
    }
    return "";
  }

  function isFieldEditableForNewRow(field: GridFieldDef): boolean {
    if (field.is_readonly) return false;
    if (READONLY_FIELD_TYPES.has(field.field_type)) return false;
    if (field.config && field.config["readonly"] === true) return false;
    return true;
  }

  function isFieldRequiredWithoutDefault(field: GridFieldDef): boolean {
    if (!field.is_required || !isFieldEditableForNewRow(field)) return false;
    const def = field.default_value;
    if (def === null || def === undefined) return true;
    if (typeof def === "string" && def.trim() === "") return true;
    if (Array.isArray(def) && def.length === 0) return true;
    return false;
  }

  function isDraftValuePresent(field: GridFieldDef, val: unknown): boolean {
    if (val === null || val === undefined) return false;
    if (field.field_type === "checkbox") return typeof val === "boolean";
    if (Array.isArray(val)) return val.length > 0;
    if (typeof val === "string") return val.trim() !== "";
    return true;
  }

  function getMissingRequiredFields(values: Record<string, unknown>): GridFieldDef[] {
    return fields.filter(
      (f) => isFieldRequiredWithoutDefault(f) && !isDraftValuePresent(f, values[f.field_uid]),
    );
  }

  function buildDefaultNewRowValues(): Record<string, unknown> {
    const defaults: Record<string, unknown> = {};
    for (const f of fields) {
      if (!isFieldEditableForNewRow(f)) continue;
      if (f.default_value !== null && f.default_value !== undefined && f.default_value !== "") {
        defaults[f.field_uid] = f.default_value;
      }
    }
    return defaults;
  }

  function hasQuickAddDraftInput(): boolean {
    return (
      Object.values(quickAddDraft).some((v) => v.trim() !== "") ||
      Object.values(quickAddBoolDraft).some(Boolean)
    );
  }

  const firstEditableFieldUid = $derived.by(() => {
    const primary = visibleFields.find(
      (f) => f.is_primary && !READONLY_FIELD_TYPES.has(f.field_type),
    );
    if (primary) return primary.field_uid;
    const first = visibleFields.find((f) => !READONLY_FIELD_TYPES.has(f.field_type));
    return first?.field_uid ?? null;
  });

  // Clipboard & Paste Precheck State (T066)
  let internalClipboardTsv = $state<string>("");
  let pasteModalOpen = $state<boolean>(false);
  let pasteRawTsv = $state<string>("");
  let pasteMatrix = $state<string[][]>([]);
  let pasteIncludeHidden = $state<boolean>(false);
  let pasteSkipInvalid = $state<boolean>(false);
  let pasteTouchedIssueCells = $state<Set<string>>(new Set());

  // Find & Replace State (T066)
  let findPanelOpen = $state<boolean>(false);
  let findQuery = $state<string>("");
  let replaceText = $state<string>("");
  let findCaseSensitive = $state<boolean>(false);
  let findInSelectionOnly = $state<boolean>(false);
  let activeMatchIdx = $state<number>(0);

  // Undo / Redo Stacks (T066)
  let undoStack = $state<UndoEntry[]>([]);
  let redoStack = $state<UndoEntry[]>([]);

  // Panels & Popovers (T067)
  let columnsMenuOpen = $state<boolean>(false);
  let condPanelOpen = $state<boolean>(false);
  let newColName = $state<string>("");
  let newColType = $state<string>("text");
  let renamingColUid = $state<string | null>(null);
  let renameColDraft = $state<string>("");

  // Conditional Rule Builder Draft
  let ruleFieldUid = $state<string>("");
  let ruleOperator = $state<ConditionalOperator>("equals");
  let ruleValue = $state<string>("");
  let ruleTone = $state<ConditionalTone>("warning");

  $effect(() => {
    if ((!ruleFieldUid || !fields.some((f) => f.field_uid === ruleFieldUid)) && fields[0]) {
      ruleFieldUid = fields[0].field_uid;
    }
  });

  // Column Resize & Drag Reorder State (T067)
  let resizingFieldUid = $state<string | null>(null);
  let hoveringResizerFieldUid = $state<string | null>(null);
  let resizeStartX = 0;
  let resizeStartWidth = DEFAULT_COL_WIDTH;
  let draggingFieldUid = $state<string | null>(null);
  let draggingRecordUid = $state<string | null>(null);

  // Right-Click Context Menu State (Columns & Rows)
  type GridContextMenuState =
    | { kind: "col"; fieldUid: string; x: number; y: number; clientX: number; clientY: number }
    | { kind: "row"; recordUid: string; x: number; y: number; clientX: number; clientY: number };

  let contextMenu = $state<GridContextMenuState | null>(null);
  let contextMenuEl = $state<HTMLDivElement | null>(null);

  const ctxColField = $derived(
    contextMenu?.kind === "col" ? (fieldByUid.get(contextMenu.fieldUid) ?? null) : null,
  );
  const ctxRowRecord = $derived(
    contextMenu?.kind === "row" ? (recordByUid.get(contextMenu.recordUid) ?? null) : null,
  );
  const selectedColField = $derived.by(() => {
    if (sel.selectedFieldUids.size !== 1) return null;
    const [onlyUid] = [...sel.selectedFieldUids];
    return onlyUid ? (fieldByUid.get(onlyUid) ?? null) : null;
  });

  function clampContextMenuPos(
    clientX: number,
    clientY: number,
    width = 220,
    height = 220,
  ): { x: number; y: number } {
    if (typeof window === "undefined") return { x: clientX, y: clientY };
    const pad = 8;
    const maxX = Math.max(pad, window.innerWidth - width - pad);
    const maxY = Math.max(pad, window.innerHeight - height - pad);
    return {
      x: Math.max(pad, Math.min(clientX, maxX)),
      y: Math.max(pad, Math.min(clientY, maxY)),
    };
  }

  async function refineContextMenuPosition(): Promise<void> {
    await tick();
    if (!contextMenu || !contextMenuEl || typeof window === "undefined") return;
    const cur = contextMenu;
    const rect = contextMenuEl.getBoundingClientRect();
    const cbLeft = rect.left - cur.x;
    const cbTop = rect.top - cur.y;
    const pad = 8;
    const clampedViewportX = Math.max(
      pad,
      Math.min(cur.clientX, Math.max(pad, window.innerWidth - rect.width - pad)),
    );
    const clampedViewportY = Math.max(
      pad,
      Math.min(cur.clientY, Math.max(pad, window.innerHeight - rect.height - pad)),
    );
    const nextX = Math.round(clampedViewportX - cbLeft);
    const nextY = Math.round(clampedViewportY - cbTop);
    if (nextX !== cur.x || nextY !== cur.y) {
      contextMenu = { ...cur, x: nextX, y: nextY };
    }
  }

  function closeContextMenu(restoreFocus = false): void {
    if (!contextMenu) return;
    contextMenu = null;
    if (restoreFocus) {
      restoreGridFocus();
    }
  }

  function handleColHeaderContextMenu(ev: MouseEvent, fieldUid: string): void {
    if ((ev.target as HTMLElement | null)?.closest("input, textarea, select")) return;
    ev.preventDefault();
    ev.stopPropagation();
    if (editingCell) void commitActiveEdit();
    if (!sel.selectedFieldUids.has(fieldUid)) {
      const firstRec = visibleRecords[0];
      if (firstRec) {
        sel.focusCell = { recordUid: firstRec.record_uid, fieldUid };
        sel.anchorCell = { recordUid: firstRec.record_uid, fieldUid };
      }
      sel.selectedFieldUids = new Set([fieldUid]);
      sel.selectedRowUids = new Set();
      sel.selectionRanges = [];
    }
    const pos = clampContextMenuPos(ev.clientX, ev.clientY, 224, 210);
    contextMenu = {
      kind: "col",
      fieldUid,
      x: pos.x,
      y: pos.y,
      clientX: ev.clientX,
      clientY: ev.clientY,
    };
    void refineContextMenuPosition();
  }

  function handleRowContextMenu(ev: MouseEvent, recordUid: string): void {
    if ((ev.target as HTMLElement | null)?.closest("input, textarea, select")) return;
    ev.preventDefault();
    ev.stopPropagation();
    if (editingCell) void commitActiveEdit();
    if (!sel.selectedRowUids.has(recordUid)) {
      sel.selectedRowUids = new Set([recordUid]);
      sel.selectedFieldUids = new Set();
      sel.selectionRanges = [];
      if (visibleFields[0]) {
        sel.focusCell = { recordUid, fieldUid: visibleFields[0].field_uid };
        sel.anchorCell = { recordUid, fieldUid: visibleFields[0].field_uid };
      }
    }
    const pos = clampContextMenuPos(ev.clientX, ev.clientY, 210, 210);
    contextMenu = {
      kind: "row",
      recordUid,
      x: pos.x,
      y: pos.y,
      clientX: ev.clientX,
      clientY: ev.clientY,
    };
    void refineContextMenuPosition();
  }

  function onContextMenuWindowPointerDown(ev: PointerEvent): void {
    if (!contextMenu) return;
    const target = ev.target as Node | null;
    if (contextMenuEl && target && contextMenuEl.contains(target)) return;
    closeContextMenu(false);
  }

  function onContextMenuWindowClick(ev: MouseEvent): void {
    if (!contextMenu) return;
    const target = ev.target as Node | null;
    if (contextMenuEl && target && contextMenuEl.contains(target)) return;
    closeContextMenu(false);
  }

  function onContextMenuWindowKeyDown(ev: KeyboardEvent): void {
    if (!contextMenu) return;
    if (ev.key === "Escape") {
      ev.preventDefault();
      ev.stopPropagation();
      closeContextMenu(true);
      return;
    }
    if (ev.key === "Tab") {
      closeContextMenu(false);
      return;
    }
    if (
      ev.key === "ArrowDown" ||
      ev.key === "ArrowUp" ||
      ev.key === "Home" ||
      ev.key === "End"
    ) {
      if (!contextMenuEl) return;
      const items = Array.from(
        contextMenuEl.querySelectorAll<HTMLButtonElement>('[role="menuitem"]:not(:disabled)'),
      );
      if (items.length === 0) return;
      ev.preventDefault();
      ev.stopPropagation();
      const activeIdx = items.indexOf(document.activeElement as HTMLButtonElement);
      let nextIdx = 0;
      if (ev.key === "Home") nextIdx = 0;
      else if (ev.key === "End") nextIdx = items.length - 1;
      else if (ev.key === "ArrowDown") nextIdx = activeIdx < 0 ? 0 : (activeIdx + 1) % items.length;
      else nextIdx = activeIdx <= 0 ? items.length - 1 : activeIdx - 1;
      items[nextIdx]?.focus();
    }
  }

  $effect(() => {
    if (typeof window === "undefined") return;
    if (contextMenu) {
      window.addEventListener("pointerdown", onContextMenuWindowPointerDown, true);
      window.addEventListener("click", onContextMenuWindowClick, true);
      window.addEventListener("keydown", onContextMenuWindowKeyDown, true);
    }
    return () => {
      window.removeEventListener("pointerdown", onContextMenuWindowPointerDown, true);
      window.removeEventListener("click", onContextMenuWindowClick, true);
      window.removeEventListener("keydown", onContextMenuWindowKeyDown, true);
    };
  });

  // Prune stale column/row selection & context menu when columns or records are deleted/hidden
  $effect(() => {
    if (sel.selectedFieldUids.size > 0) {
      let changed = false;
      const next = new Set<string>();
      for (const uid of sel.selectedFieldUids) {
        if (visibleFieldIndexByUid.has(uid)) next.add(uid);
        else changed = true;
      }
      if (changed) {
        sel.selectedFieldUids = next;
      }
    }
  });

  $effect(() => {
    if (sel.selectedRowUids.size > 0) {
      let changed = false;
      const next = new Set<string>();
      for (const uid of sel.selectedRowUids) {
        if (recordByUid.has(uid)) next.add(uid);
        else changed = true;
      }
      if (changed) {
        sel.selectedRowUids = next;
      }
    }
  });

  $effect(() => {
    if (contextMenu?.kind === "col" && !fieldByUid.has(contextMenu.fieldUid)) {
      contextMenu = null;
    } else if (contextMenu?.kind === "row" && !recordByUid.has(contextMenu.recordUid)) {
      contextMenu = null;
    }
  });

  // ---- Readonly & Formatting Helpers ----
  function isRedactedValue(val: unknown): boolean {
    return isRedactedCell(val);
  }

  function isCellReadonly(recordUid: string, field: GridFieldDef): boolean {
    if (!canWrite) return true;
    if (field.is_readonly) return true;
    if (READONLY_FIELD_TYPES.has(field.field_type)) return true;
    if (field.config && field.config["readonly"] === true) return true;
    if (recordUid) {
      const rec = recordByUid.get(recordUid);
      if (rec) {
        const cellVal = rec.values[field.field_uid];
        const cellMeta = rec.computed_meta?.[field.field_uid];
        if (
          cellMeta?.status === "redacted" ||
          isRedactedValue(cellVal) ||
          getDerivedError(cellVal) !== null
        ) {
          return true;
        }
      }
      const lease = recordLeasesByUid[recordUid];
      if (lease && lease.holder_uid !== userUid) return true;
    }
    return false;
  }

  function formatCellDisplay(val: unknown, field: GridFieldDef): string {
    if (val === null || val === undefined) return "";
    if (isRedactedValue(val)) return ft("tables.sensitive.redacted");
    const derivedErr = getDerivedError(val);
    if (derivedErr) return formatDerivedErrorLabel(ft, derivedErr);
    if (
      field.field_type === "lookup" ||
      field.field_type === "rollup" ||
      field.field_type === "formula"
    ) {
      return formatDerivedValue(val, ft);
    }
    if (field.field_type === "checkbox") {
      return val === true || val === "true" || val === 1 ? "✓" : "";
    }
    if (field.field_type === "currency" && typeof val === "object" && val !== null) {
      const obj = val as Record<string, unknown>;
      const amt = obj["amount"];
      const cur = obj["currency"];
      if (amt !== undefined && cur !== undefined) {
        return `${String(cur)} ${String(amt)}`;
      }
    }
    if (
      (field.field_type === "status" || field.field_type === "single_select") &&
      Array.isArray(field.config?.["options"])
    ) {
      const id = String(val);
      for (const opt of field.config["options"]) {
        if (opt && typeof opt === "object" && !Array.isArray(opt)) {
          const o = opt as Record<string, unknown>;
          if (o["id"] === id && typeof o["label"] === "string") return o["label"];
        }
      }
      return id;
    }
    if (field.field_type === "multi_select" && Array.isArray(val)) {
      const opts = Array.isArray(field.config?.["options"]) ? field.config["options"] : [];
      const map = new Map<string, string>();
      for (const opt of opts) {
        if (opt && typeof opt === "object" && !Array.isArray(opt)) {
          const o = opt as Record<string, unknown>;
          if (typeof o["id"] === "string" && typeof o["label"] === "string") {
            map.set(o["id"], o["label"]);
          }
        }
      }
      return val.map((item) => map.get(String(item)) ?? String(item)).join(", ");
    }
    if (field.field_type === "relation") {
      const formatRelItem = (item: unknown): string => {
        if (item === null || item === undefined) return "";
        if (typeof item === "string") return item;
        if (typeof item === "object" && !Array.isArray(item)) {
          const obj = item as Record<string, unknown>;
          if (obj["stale"] === true) return ft("tables.relation.stale_badge");
          if (typeof obj["display_label"] === "string" && obj["display_label"].trim() !== "") {
            return obj["display_label"];
          }
          if (typeof obj["label"] === "string" && obj["label"].trim() !== "") {
            return obj["label"];
          }
          if (
            typeof obj["target_record_uid"] === "string" &&
            obj["target_record_uid"].trim() !== ""
          ) {
            return obj["target_record_uid"];
          }
          if (typeof obj["record_uid"] === "string" && obj["record_uid"].trim() !== "") {
            return obj["record_uid"];
          }
        }
        return String(item);
      };
      if (Array.isArray(val)) {
        return val
          .map(formatRelItem)
          .filter((s) => s.length > 0)
          .join(", ");
      }
      return formatRelItem(val);
    }
    if (typeof val === "object" && !Array.isArray(val)) {
      const obj = val as Record<string, unknown>;
      if (typeof obj["ref_uid"] === "string" && typeof obj["stale"] === "boolean") {
        if (obj["stale"]) return `${ft("tables.ref.stale")} (${obj["ref_uid"]})`;
        if (typeof obj["label"] === "string" && obj["label"].trim() !== "") return obj["label"];
        return obj["ref_uid"];
      }
      if (typeof obj["label"] === "string" && obj["label"].trim() !== "") return obj["label"];
      if (typeof obj["uid"] === "string" && obj["uid"].trim() !== "") return obj["uid"];
    }
    if (typeof val === "object") return JSON.stringify(val);
    return String(val);
  }

  function rawEditableString(val: unknown, field?: GridFieldDef): string {
    if (val === null || val === undefined) return "";
    if (isRedactedValue(val) || getDerivedError(val) !== null) return "";
    if (field?.field_type === "multi_select" && Array.isArray(val)) {
      const opts = getSelectOptions(field);
      const labelMap = new Map(opts.map((o) => [o.id, o.label]));
      return val.map((item) => labelMap.get(String(item)) ?? String(item)).join(", ");
    }
    if (field && REFERENCE_FIELD_TYPES.has(field.field_type)) {
      if (Array.isArray(val)) {
        return val
          .map((item) => extractRefUidValue(item))
          .filter((s) => s.length > 0)
          .join(", ");
      }
      return extractRefUidValue(val);
    }
    if (typeof val === "object") {
      const obj = val as Record<string, unknown>;
      if ("amount" in obj && "currency" in obj) {
        return `${String(obj["currency"])} ${String(obj["amount"])}`;
      }
      return JSON.stringify(val);
    }
    return String(val);
  }

  // ---- Selection Evaluation ----
  function resolveRangeBounds(range: CellRange): {
    minRow: number;
    maxRow: number;
    minCol: number;
    maxCol: number;
  } | null {
    return resolveCellRangeBounds(range, visibleRecordIndexByUid, visibleFieldIndexByUid);
  }

  function isCellSelected(recordUid: string, fieldUid: string): boolean {
    if (sel.selectedRowUids.has(recordUid) || sel.selectedFieldUids.has(fieldUid)) return true;
    const rIdx = visibleRecordIndexByUid.get(recordUid);
    const cIdx = visibleFieldIndexByUid.get(fieldUid);
    for (const range of sel.selectionRanges) {
      if (
        range.startRecordUid === range.endRecordUid &&
        range.startFieldUid === range.endFieldUid
      ) {
        if (range.startRecordUid === recordUid && range.startFieldUid === fieldUid) return true;
        continue;
      }
      if (rIdx === undefined || cIdx === undefined) continue;
      const bounds = resolveRangeBounds(range);
      if (
        bounds &&
        rIdx >= bounds.minRow &&
        rIdx <= bounds.maxRow &&
        cIdx >= bounds.minCol &&
        cIdx <= bounds.maxCol
      ) {
        return true;
      }
    }
    return false;
  }

  const primaryBounds = $derived.by(() => {
    const last = sel.selectionRanges[sel.selectionRanges.length - 1];
    if (!last) return null;
    return resolveRangeBounds(last);
  });

  const fillPreviewBounds = $derived.by(() => {
    if (!sel.draggingFill || !primaryBounds || !sel.fillTargetCell) return null;
    const tr = visibleRecordIndexByUid.get(sel.fillTargetCell.recordUid);
    const tc = visibleFieldIndexByUid.get(sel.fillTargetCell.fieldUid);
    if (tr === undefined || tc === undefined) return null;
    return {
      minRow: Math.min(primaryBounds.minRow, tr),
      maxRow: Math.max(primaryBounds.maxRow, tr),
      minCol: Math.min(primaryBounds.minCol, tc),
      maxCol: Math.max(primaryBounds.maxCol, tc),
    };
  });

  function isCellInFillPreview(rowIdx: number, colIdx: number): boolean {
    if (!fillPreviewBounds) return false;
    return (
      rowIdx >= fillPreviewBounds.minRow &&
      rowIdx <= fillPreviewBounds.maxRow &&
      colIdx >= fillPreviewBounds.minCol &&
      colIdx <= fillPreviewBounds.maxCol
    );
  }

  function isFillHandleCell(rowIdx: number, colIdx: number): boolean {
    if (!canWrite || !primaryBounds) return false;
    return rowIdx === primaryBounds.maxRow && colIdx === primaryBounds.maxCol;
  }

  function getSelectedCellsOrdered(): Array<{
    recordUid: string;
    fieldUid: string;
    rowIdx: number;
    colIdx: number;
  }> {
    return collectSelectedCellsOrdered({
      visibleRecords,
      visibleFields,
      selectionRanges: sel.selectionRanges,
      selectedRowUids: sel.selectedRowUids,
      selectedFieldUids: sel.selectedFieldUids,
      visibleRecordIndexByUid,
      visibleFieldIndexByUid,
    });
  }

  const selectedCellCount = $derived.by(() =>
    computeSelectedCellCount({
      visibleRowCount: visibleRecords.length,
      visibleColCount: visibleFields.length,
      selectionRanges: sel.selectionRanges,
      selectedRowUids: sel.selectedRowUids,
      selectedFieldUids: sel.selectedFieldUids,
      visibleRecordIndexByUid,
      visibleFieldIndexByUid,
    }),
  );

  const selectedDistinctRowUids = $derived.by(() => {
    const set = new Set<string>(sel.selectedRowUids);
    for (const range of sel.selectionRanges) {
      const bounds = resolveRangeBounds(range);
      if (bounds) {
        for (let i = bounds.minRow; i <= bounds.maxRow; i += 1) {
          const rec = visibleRecords[i];
          if (rec) set.add(rec.record_uid);
        }
      } else {
        set.add(range.startRecordUid);
        set.add(range.endRecordUid);
      }
    }
    return [...set];
  });

  let lastNotifiedSelectionKey = "";
  $effect(() => {
    const validSelected = selectedDistinctRowUids.filter((uid) => recordByUid.has(uid));
    const key = validSelected.join(",");
    if (key !== lastNotifiedSelectionKey) {
      lastNotifiedSelectionKey = key;
      onSelectionChange?.(validSelected);
    }
  });

  const activeDetailRecordUid = $derived(
    sel.focusCell?.recordUid ?? selectedDistinctRowUids[0] ?? visibleRecords[0]?.record_uid ?? null,
  );

  function handleOpenActiveDetail(): void {
    if (activeDetailRecordUid) {
      onOpenRecordDetail?.(activeDetailRecordUid);
    }
  }

  function handleOpenRowDetail(ev: MouseEvent, recordUid: string): void {
    ev.stopPropagation();
    onOpenRecordDetail?.(recordUid);
  }

  function preventRowDetailDrag(ev: DragEvent): void {
    ev.preventDefault();
    ev.stopPropagation();
  }

  // ---- Selection Actions (Pointer Events for mouse, touch & pen) ----
  function selectSingleCell(recordUid: string, fieldUid: string): void {
    sel.selectSingleCell(recordUid, fieldUid);
  }

  function handleCellPointerDown(ev: PointerEvent, recordUid: string, fieldUid: string): void {
    if (ev.pointerType === "mouse" && ev.button !== 0) return;
    if (
      editingCell &&
      editingCell.recordUid === recordUid &&
      editingCell.fieldUid === fieldUid
    ) {
      return;
    }
    if (
      editingCell &&
      (editingCell.recordUid !== recordUid || editingCell.fieldUid !== fieldUid)
    ) {
      void commitActiveEdit();
    }
    noticeMsg = null;

    if (ev.shiftKey && sel.anchorCell) {
      pendingClickCell = null;
      sel.extendToCell(recordUid, fieldUid, true);
    } else if (ev.ctrlKey || ev.metaKey) {
      pendingClickCell = null;
      sel.toggleOrAppendCell(recordUid, fieldUid);
    } else {
      const wasFocused =
        sel.focusCell?.recordUid === recordUid && sel.focusCell?.fieldUid === fieldUid;
      const rec = recordByUid.get(recordUid);
      const val = rec?.values[fieldUid];
      const wasEmpty = val === null || val === undefined || val === "";
      pendingClickCell = {
        recordUid,
        fieldUid,
        x: ev.clientX,
        y: ev.clientY,
        wasFocused,
        wasEmpty,
      };
      sel.selectSingleCell(recordUid, fieldUid);
      sel.draggingSelect = true;
    }
  }

  function handleCellPointerEnter(recordUid: string, fieldUid: string): void {
    if (sel.draggingFill) {
      sel.fillTargetCell = { recordUid, fieldUid };
      return;
    }
    if (sel.draggingSelect && sel.anchorCell) {
      sel.extendToCell(recordUid, fieldUid, false);
    }
  }

  function startFillHandleDrag(ev: PointerEvent, recordUid: string, fieldUid: string): void {
    if (ev.pointerType === "mouse" && ev.button !== 0) return;
    ev.preventDefault();
    ev.stopPropagation();
    sel.draggingFill = true;
    sel.fillTargetCell = { recordUid, fieldUid };
  }

  function handleRowHeaderClick(ev: MouseEvent, recordUid: string): void {
    if (editingCell) void commitActiveEdit();
    const firstField = visibleFields[0];
    if (firstField) {
      sel.focusCell = { recordUid, fieldUid: firstField.field_uid };
    }
    if (ev.shiftKey && sel.anchorCell) {
      const r1 = visibleRecordIndexByUid.get(sel.anchorCell.recordUid);
      const r2 = visibleRecordIndexByUid.get(recordUid);
      if (r1 !== undefined && r2 !== undefined) {
        const next = new Set<string>();
        for (let i = Math.min(r1, r2); i <= Math.max(r1, r2); i += 1) {
          const rec = visibleRecords[i];
          if (rec) next.add(rec.record_uid);
        }
        sel.selectedRowUids = next;
        sel.selectedFieldUids = new Set();
        sel.selectionRanges = [];
        return;
      }
    }
    if (ev.ctrlKey || ev.metaKey) {
      const next = new Set(sel.selectedRowUids);
      if (next.has(recordUid)) next.delete(recordUid);
      else next.add(recordUid);
      sel.selectedRowUids = next;
    } else {
      sel.selectedRowUids = new Set([recordUid]);
      sel.selectedFieldUids = new Set();
      sel.selectionRanges = [];
      if (firstField) sel.anchorCell = { recordUid, fieldUid: firstField.field_uid };
    }
  }

  function handleColHeaderClick(ev: MouseEvent, fieldUid: string): void {
    if (editingCell) void commitActiveEdit();
    const firstRec = visibleRecords[0];
    if (firstRec) {
      sel.focusCell = { recordUid: firstRec.record_uid, fieldUid };
    }
    if (ev.shiftKey && sel.anchorCell) {
      const c1 = visibleFieldIndexByUid.get(sel.anchorCell.fieldUid);
      const c2 = visibleFieldIndexByUid.get(fieldUid);
      if (c1 !== undefined && c2 !== undefined) {
        const next = new Set<string>();
        for (let i = Math.min(c1, c2); i <= Math.max(c1, c2); i += 1) {
          const f = visibleFields[i];
          if (f) next.add(f.field_uid);
        }
        sel.selectedFieldUids = next;
        sel.selectedRowUids = new Set();
        sel.selectionRanges = [];
        return;
      }
    }
    if (ev.ctrlKey || ev.metaKey) {
      const next = new Set(sel.selectedFieldUids);
      if (next.has(fieldUid)) next.delete(fieldUid);
      else next.add(fieldUid);
      sel.selectedFieldUids = next;
    } else {
      sel.selectedFieldUids = new Set([fieldUid]);
      sel.selectedRowUids = new Set();
      sel.selectionRanges = [];
      if (firstRec) sel.anchorCell = { recordUid: firstRec.record_uid, fieldUid };
    }
  }

  function handleRowHeaderKeyDown(ev: KeyboardEvent, recordUid: string): void {
    if (ev.key === "F2" && canWrite && firstEditableFieldUid) {
      ev.preventDefault();
      ev.stopPropagation();
      selectSingleCell(recordUid, firstEditableFieldUid);
      void startEditing(recordUid, firstEditableFieldUid);
      return;
    }
    if (ev.key === "Enter" || ev.key === " ") {
      ev.preventDefault();
      handleRowHeaderClick(ev as unknown as MouseEvent, recordUid);
    }
  }

  function handleColHeaderKeyDown(ev: KeyboardEvent, fieldUid: string): void {
    if (ev.key === "F2" && canWrite && onRenameField) {
      const field = fieldByUid.get(fieldUid);
      if (field) {
        ev.preventDefault();
        ev.stopPropagation();
        void startHeaderRename(field);
      }
      return;
    }
    if (ev.key === "Enter" || ev.key === " ") {
      ev.preventDefault();
      handleColHeaderClick(ev as unknown as MouseEvent, fieldUid);
    }
  }

  async function startHeaderRename(field: GridFieldDef): Promise<void> {
    if (!canWrite || !onRenameField || busy || localBusy || renamingHeaderBusy) return;
    if (editingCell) {
      await commitActiveEdit();
    }
    renamingHeaderFieldUid = field.field_uid;
    renamingHeaderDraft = field.name;
    renamingHeaderComposing = false;
    await tick();
    if (renamingHeaderInputEl) {
      renamingHeaderInputEl.focus();
      renamingHeaderInputEl.select();
    }
  }

  function cancelHeaderRename(): void {
    renamingHeaderFieldUid = null;
    renamingHeaderDraft = "";
    renamingHeaderComposing = false;
  }

  async function commitHeaderRename(field: GridFieldDef): Promise<void> {
    if (renamingHeaderFieldUid !== field.field_uid || renamingHeaderBusy) return;
    const trimmed = renamingHeaderDraft.trim();
    if (!trimmed || trimmed === field.name || !onRenameField) {
      cancelHeaderRename();
      return;
    }
    renamingHeaderBusy = true;
    try {
      await onRenameField(field.field_uid, trimmed);
      cancelHeaderRename();
    } finally {
      renamingHeaderBusy = false;
    }
  }

  function handleHeaderRenameKeyDown(ev: KeyboardEvent, field: GridFieldDef): void {
    ev.stopPropagation();
    if (ev.isComposing || renamingHeaderComposing || ev.key === "Process" || ev.keyCode === 229) {
      return;
    }
    if (ev.key === "Enter") {
      ev.preventDefault();
      void commitHeaderRename(field);
    } else if (ev.key === "Escape") {
      ev.preventDefault();
      cancelHeaderRename();
    }
  }

  function handleSelectAllVisible(): void {
    sel.selectedRowUids = new Set(visibleRecords.map((r) => r.record_uid));
    sel.selectedFieldUids = new Set();
    sel.selectionRanges = [];
  }

  // ---- Scroll Into View ----
  function scrollToCell(rowIdx: number, colIdx: number): void {
    if (!viewportEl) return;
    const rowTop = rowIdx * effectiveRowHeight;
    const rowBottom = rowTop + effectiveRowHeight;
    if (rowTop < viewportEl.scrollTop) {
      viewportEl.scrollTop = rowTop;
    } else if (rowBottom > viewportEl.scrollTop + viewportEl.clientHeight) {
      viewportEl.scrollTop = Math.max(0, rowBottom - viewportEl.clientHeight);
    }

    if (colIdx >= clampedFrozenCount) {
      const sIdx = colIdx - clampedFrozenCount;
      const colLeft = scrollColMetrics.offsets[sIdx] ?? 0;
      const field = scrollableCols[sIdx];
      const colW = field ? getColWidth(field.field_uid) : DEFAULT_COL_WIDTH;
      const colRight = colLeft + colW;
      const availW = Math.max(120, viewportEl.clientWidth - frozenColOffsets.totalWidth);
      if (colLeft < viewportEl.scrollLeft) {
        viewportEl.scrollLeft = colLeft;
      } else if (colRight > viewportEl.scrollLeft + availW) {
        viewportEl.scrollLeft = Math.max(0, colRight - availW);
      }
    }
  }

  // ---- Inline Editing + IME Composition Guard (T065) ----
  async function startEditing(
    recordUid: string,
    fieldUid: string,
    initialText?: string,
  ): Promise<void> {
    if (
      editingCell &&
      editingCell.recordUid === recordUid &&
      editingCell.fieldUid === fieldUid
    ) {
      return;
    }
    const field = fieldByUid.get(fieldUid);
    const rec = recordByUid.get(recordUid);
    if (!field || !rec) return;
    if (field.field_type === "relation") {
      if (onOpenRecordDetail) {
        onOpenRecordDetail(recordUid);
      } else {
        noticeMsg = ft("tables.relation.detail_hint");
      }
      return;
    }
    if (isCellReadonly(recordUid, field)) {
      noticeMsg = ft("tables.grid.readonly_notice");
      return;
    }
    if (field.field_type === "checkbox") {
      const curr = rec.values[fieldUid];
      const nextVal = !(curr === true || curr === "true" || curr === 1);
      await applySingleCellChange(recordUid, fieldUid, nextVal);
      return;
    }
    editOriginalValue = rec.values[fieldUid] ?? null;
    const matchedOpt =
      field.field_type === "status" || field.field_type === "single_select"
        ? findSelectOption(field, editOriginalValue)
        : null;
    editDraft =
      initialText !== undefined
        ? initialText
        : matchedOpt
          ? matchedOpt.id
          : rawEditableString(editOriginalValue, field);
    editingCell = { recordUid, fieldUid };
    isComposing = false;
    await tick();
    if (editorSelectEl) {
      editorSelectEl.focus();
    } else if (editorInputEl) {
      editorInputEl.focus();
      if (editorInputEl.type !== "date") {
        if (initialText !== undefined) {
          const len = editorInputEl.value.length;
          editorInputEl.setSelectionRange(len, len);
        } else {
          editorInputEl.select();
        }
      }
    }
  }

  function restoreGridFocus(): void {
    void tick().then(() => {
      viewportEl?.focus({ preventScroll: true });
    });
  }

  function cancelActiveEdit(): void {
    editingCell = null;
    editDraft = "";
    isComposing = false;
    restoreGridFocus();
  }

  function parseValueForField(
    raw: string,
    field: GridFieldDef,
  ): { ok: true; value: unknown } | { ok: false; reasonKey: string } {
    const trimmed = raw.trim();
    if (trimmed === "") {
      if (field.is_required) {
        return { ok: false, reasonKey: "tables.grid.paste_reason.required" };
      }
      return { ok: true, value: null };
    }

    switch (field.field_type) {
      case "integer": {
        if (!/^-?\d+$/.test(trimmed)) {
          return { ok: false, reasonKey: "tables.grid.paste_reason.invalid_integer" };
        }
        return { ok: true, value: Number.parseInt(trimmed, 10) };
      }
      case "decimal":
      case "percent": {
        const cleaned = field.field_type === "percent" ? trimmed.replace(/%$/, "").trim() : trimmed;
        const n = Number(cleaned);
        if (!Number.isFinite(n)) {
          return { ok: false, reasonKey: "tables.grid.paste_reason.invalid_number" };
        }
        return { ok: true, value: n };
      }
      case "currency": {
        // Supports "USD 120.50", "CNY 300", or plain number "120.50"
        const match = /^([A-Za-z]{3})\s+(-?\d+(?:\.\d+)?)$/.exec(trimmed);
        if (match && match[1] && match[2]) {
          return {
            ok: true,
            value: { amount: match[2], currency: match[1].toUpperCase() },
          };
        }
        if (/^-?\d+(?:\.\d+)?$/.test(trimmed)) {
          const rawDefault = field.config?.["default_currency"] ?? field.config?.["currency"];
          const defaultCur =
            typeof rawDefault === "string" && rawDefault.trim() !== ""
              ? rawDefault.trim().toUpperCase()
              : "CNY";
          return { ok: true, value: { amount: trimmed, currency: defaultCur } };
        }
        return { ok: false, reasonKey: "tables.grid.paste_reason.invalid_number" };
      }
      case "date": {
        const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(trimmed);
        if (!m || !m[1] || !m[2] || !m[3]) {
          return { ok: false, reasonKey: "tables.grid.paste_reason.invalid_date" };
        }
        const y = Number(m[1]);
        const mo = Number(m[2]);
        const d = Number(m[3]);
        const dt = new Date(Date.UTC(y, mo - 1, d));
        if (
          dt.getUTCFullYear() !== y ||
          dt.getUTCMonth() !== mo - 1 ||
          dt.getUTCDate() !== d
        ) {
          return { ok: false, reasonKey: "tables.grid.paste_reason.invalid_date" };
        }
        return { ok: true, value: trimmed };
      }
      case "checkbox": {
        const low = trimmed.toLowerCase();
        if (["true", "1", "yes", "✓", "是"].includes(low)) return { ok: true, value: true };
        if (["false", "0", "no", "否"].includes(low)) return { ok: true, value: false };
        return { ok: false, reasonKey: "tables.grid.paste_reason.invalid_checkbox" };
      }
      case "email": {
        if (!/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(trimmed)) {
          return { ok: false, reasonKey: "tables.grid.paste_reason.invalid_email" };
        }
        return { ok: true, value: trimmed };
      }
      case "url": {
        try {
          const u = new URL(trimmed);
          if (u.protocol !== "http:" && u.protocol !== "https:") {
            return { ok: false, reasonKey: "tables.grid.paste_reason.invalid_url" };
          }
          return { ok: true, value: trimmed };
        } catch {
          return { ok: false, reasonKey: "tables.grid.paste_reason.invalid_url" };
        }
      }
      case "single_select":
      case "status": {
        const opts = getSelectOptions(field);
        if (opts.length > 0) {
          const matched = findSelectOption(field, trimmed);
          if (!matched) {
            return { ok: false, reasonKey: "tables.grid.paste_reason.invalid_option" };
          }
          return { ok: true, value: matched.id };
        }
        return { ok: true, value: trimmed };
      }
      case "multi_select": {
        let tokens: string[] = [];
        if (trimmed.startsWith("[") && trimmed.endsWith("]")) {
          try {
            const parsedArr = JSON.parse(trimmed);
            if (Array.isArray(parsedArr)) {
              tokens = parsedArr
                .map((x) => (typeof x === "string" ? x.trim() : String(x).trim()))
                .filter((s) => s.length > 0);
            } else {
              return { ok: false, reasonKey: "tables.grid.paste_reason.invalid_option" };
            }
          } catch {
            return { ok: false, reasonKey: "tables.grid.paste_reason.invalid_option" };
          }
        } else {
          tokens = trimmed
            .split(/[,，;；]/)
            .map((s) => s.trim())
            .filter((s) => s.length > 0);
        }
        const opts = getSelectOptions(field);
        const resolved: string[] = [];
        const seen = new Set<string>();
        for (const tok of tokens) {
          if (opts.length > 0) {
            const matched = findSelectOption(field, tok);
            if (!matched) {
              return { ok: false, reasonKey: "tables.grid.paste_reason.invalid_option" };
            }
            if (!seen.has(matched.id)) {
              seen.add(matched.id);
              resolved.push(matched.id);
            }
          } else if (!seen.has(tok)) {
            seen.add(tok);
            resolved.push(tok);
          }
        }
        return { ok: true, value: resolved };
      }
      case "member":
      case "agent":
      case "task":
      case "document":
      case "attachment": {
        const cands = getRefCandidates(field);
        const resolveRefToken = (tok: string): string => {
          const byUid = cands.find((c) => c.uid === tok);
          if (byUid) return byUid.uid;
          const byLabel = cands.filter((c) => c.label === tok);
          if (byLabel.length === 1 && byLabel[0]) return byLabel[0].uid;
          return tok;
        };
        if (field.config?.["multiple"] === true) {
          let tokens: string[] = [];
          if (trimmed.startsWith("[") && trimmed.endsWith("]")) {
            try {
              const arr = JSON.parse(trimmed);
              if (Array.isArray(arr)) {
                tokens = arr.map((x) => String(x).trim()).filter(Boolean);
              }
            } catch {
              tokens = [];
            }
          } else {
            tokens = trimmed
              .split(/[,，;；]/)
              .map((s) => s.trim())
              .filter(Boolean);
          }
          const unique = Array.from(new Set(tokens.map(resolveRefToken)));
          return { ok: true, value: unique };
        }
        return { ok: true, value: resolveRefToken(trimmed) };
      }
      default:
        return { ok: true, value: raw };
    }
  }

  async function commitCellChanges(changes: UndoCellChange[], recordHistory = true): Promise<boolean> {
    if (changes.length === 0) return true;
    const grouped = new Map<string, Record<string, unknown>>();
    for (const ch of changes) {
      let bucket = grouped.get(ch.recordUid);
      if (!bucket) {
        bucket = {};
        grouped.set(ch.recordUid, bucket);
      }
      bucket[ch.fieldUid] = ch.after;
    }

    const ops: GridBatchOp[] = [];
    for (const [rUid, vals] of grouped.entries()) {
      const rec = recordByUid.get(rUid);
      if (!rec) continue;
      ops.push({
        op: "update",
        record_uid: rUid,
        values: vals,
        expected_version: rec.version,
      });
    }
    if (ops.length === 0) return false;

    localBusy = true;
    try {
      const ok = await onBatchRecords(ops);
      if (ok && recordHistory) {
        undoStack = [...undoStack.slice(-(MAX_UNDO_STEPS - 1)), { changes }];
        redoStack = [];
      }
      return ok;
    } finally {
      localBusy = false;
    }
  }

  async function applySingleCellChange(
    recordUid: string,
    fieldUid: string,
    nextVal: unknown,
  ): Promise<boolean> {
    const rec = recordByUid.get(recordUid);
    if (!rec) return false;
    const prevVal = rec.values[fieldUid] ?? null;
    if (JSON.stringify(prevVal) === JSON.stringify(nextVal)) return true;
    return commitCellChanges([{ recordUid, fieldUid, before: prevVal, after: nextVal }], true);
  }

  async function commitActiveEdit(
    moveDelta?: { dr: number; dc: number },
    openNextEditor = false,
  ): Promise<void> {
    if (!editingCell) return;
    const { recordUid, fieldUid } = editingCell;
    const curRowIdx = visibleRecordIndexByUid.get(recordUid) ?? -1;
    const curColIdx = visibleFieldIndexByUid.get(fieldUid) ?? -1;
    const field = fieldByUid.get(fieldUid);
    const draft = editDraft;
    editingCell = null;
    isComposing = false;

    if (field) {
      const parsed = parseValueForField(draft, field);
      if (!parsed.ok) {
        noticeMsg = ft(parsed.reasonKey);
      } else {
        await applySingleCellChange(recordUid, fieldUid, parsed.value);
      }
    }

    if (moveDelta) {
      const isAtLastRow = curRowIdx === visibleRecords.length - 1;
      const isAtLastCell = isAtLastRow && curColIdx === visibleFields.length - 1;
      if (
        ((moveDelta.dr > 0 && isAtLastRow) || (moveDelta.dc > 0 && isAtLastCell)) &&
        canWrite &&
        onCreateRecord
      ) {
        focusQuickAdd();
        return;
      }
      moveFocusBy(moveDelta.dr, moveDelta.dc, false);
      if (openNextEditor && sel.focusCell) {
        const nextField = fieldByUid.get(sel.focusCell.fieldUid);
        if (
          nextField &&
          !isCellReadonly(sel.focusCell.recordUid, nextField) &&
          nextField.field_type !== "relation" &&
          nextField.field_type !== "checkbox"
        ) {
          await startEditing(sel.focusCell.recordUid, sel.focusCell.fieldUid);
          return;
        }
      }
      restoreGridFocus();
    }
  }

  function handleEditorKeyDown(ev: KeyboardEvent): void {
    // CRITICAL: Chinese IME composition guard — never intercept keys during IME composition
    if (ev.isComposing || isComposing || ev.key === "Process" || ev.keyCode === 229) {
      return;
    }
    if (ev.key === "Enter" && !ev.shiftKey) {
      ev.preventDefault();
      ev.stopPropagation();
      void commitActiveEdit({ dr: 1, dc: 0 });
    } else if (ev.key === "Escape") {
      ev.preventDefault();
      ev.stopPropagation();
      cancelActiveEdit();
    } else if (ev.key === "Tab") {
      ev.preventDefault();
      ev.stopPropagation();
      void commitActiveEdit({ dr: 0, dc: ev.shiftKey ? -1 : 1 }, true);
    }
  }

  // ---- Keyboard Navigation (T065 + T066 shortcuts) ----
  function moveFocusBy(dr: number, dc: number, extendSelection: boolean): void {
    if (visibleRecords.length === 0 || visibleFields.length === 0) return;
    const cur = sel.focusCell ?? sel.anchorCell ?? {
      recordUid: visibleRecords[0]!.record_uid,
      fieldUid: visibleFields[0]!.field_uid,
    };
    let rIdx = visibleRecordIndexByUid.get(cur.recordUid) ?? 0;
    let cIdx = visibleFieldIndexByUid.get(cur.fieldUid) ?? 0;

    let nextR = rIdx + dr;
    let nextC = cIdx + dc;

    // Tab wrap at row boundaries
    if (dr === 0 && dc !== 0) {
      if (nextC >= visibleFields.length) {
        if (nextR + 1 < visibleRecords.length) {
          nextR += 1;
          nextC = 0;
        } else {
          nextC = visibleFields.length - 1;
        }
      } else if (nextC < 0) {
        if (nextR - 1 >= 0) {
          nextR -= 1;
          nextC = visibleFields.length - 1;
        } else {
          nextC = 0;
        }
      }
    }

    nextR = Math.max(0, Math.min(visibleRecords.length - 1, nextR));
    nextC = Math.max(0, Math.min(visibleFields.length - 1, nextC));

    const targetRec = visibleRecords[nextR];
    const targetField = visibleFields[nextC];
    if (!targetRec || !targetField) return;

    if (extendSelection && sel.anchorCell) {
      sel.extendToCell(targetRec.record_uid, targetField.field_uid, false);
    } else {
      selectSingleCell(targetRec.record_uid, targetField.field_uid);
    }
    scrollToCell(nextR, nextC);
  }

  function handleGridKeyDown(ev: KeyboardEvent): void {
    if (pasteModalOpen) return;
    // Do not hijack input inside toolbar / find bar / panels
    const target = ev.target as HTMLElement | null;
    if (
      target &&
      (target.tagName === "INPUT" ||
        target.tagName === "TEXTAREA" ||
        target.tagName === "SELECT") &&
      !target.dataset["gridCellEditor"]
    ) {
      return;
    }

    if (editingCell) return;

    // IME composition guard at grid level
    if (ev.isComposing || isComposing || ev.key === "Process" || ev.keyCode === 229) {
      if (sel.focusCell) {
        void startEditing(sel.focusCell.recordUid, sel.focusCell.fieldUid, "");
      }
      return;
    }

    const mod = ev.ctrlKey || ev.metaKey;
    if (mod && ev.key.toLowerCase() === "c") {
      ev.preventDefault();
      void handleCopy(false);
      return;
    }
    if (mod && ev.key.toLowerCase() === "x") {
      ev.preventDefault();
      void handleCopy(true);
      return;
    }
    if (mod && ev.key.toLowerCase() === "v") {
      ev.preventDefault();
      void openPasteFromClipboard();
      return;
    }
    if (mod && ev.key.toLowerCase() === "z" && !ev.shiftKey) {
      ev.preventDefault();
      void handleUndo();
      return;
    }
    if (mod && (ev.key.toLowerCase() === "y" || (ev.key.toLowerCase() === "z" && ev.shiftKey))) {
      ev.preventDefault();
      void handleRedo();
      return;
    }
    if (mod && (ev.key.toLowerCase() === "f" || ev.key.toLowerCase() === "h")) {
      ev.preventDefault();
      findPanelOpen = true;
      return;
    }

    switch (ev.key) {
      case "ArrowUp":
        ev.preventDefault();
        moveFocusBy(-1, 0, ev.shiftKey);
        return;
      case "ArrowDown":
        ev.preventDefault();
        moveFocusBy(1, 0, ev.shiftKey);
        return;
      case "ArrowLeft":
        ev.preventDefault();
        moveFocusBy(0, -1, ev.shiftKey);
        return;
      case "ArrowRight":
        ev.preventDefault();
        moveFocusBy(0, 1, ev.shiftKey);
        return;
      case "Tab":
        ev.preventDefault();
        moveFocusBy(0, ev.shiftKey ? -1 : 1, false);
        return;
      case "Enter":
        ev.preventDefault();
        if (sel.focusCell) {
          void startEditing(sel.focusCell.recordUid, sel.focusCell.fieldUid);
        }
        return;
      case "F2":
        ev.preventDefault();
        if (sel.selectedFieldUids.size === 1 && sel.selectionRanges.length === 0 && canWrite && onRenameField) {
          const [onlyFieldUid] = [...sel.selectedFieldUids];
          const colField = onlyFieldUid ? fieldByUid.get(onlyFieldUid) : null;
          if (colField) {
            void startHeaderRename(colField);
            return;
          }
        }
        if (sel.focusCell) {
          void startEditing(sel.focusCell.recordUid, sel.focusCell.fieldUid);
        }
        return;
      case "Escape":
        if (fullscreen) {
          ev.preventDefault();
          toggleFullscreen();
        } else if (sel.selectionRanges.length > 1 && sel.focusCell) {
          selectSingleCell(sel.focusCell.recordUid, sel.focusCell.fieldUid);
        }
        return;
      case "Delete":
      case "Backspace":
        ev.preventDefault();
        if (canWrite && sel.selectedRowUids.size > 0 && sel.selectionRanges.length === 0) {
          void handleDeleteSelectedRows();
          return;
        }
        if (
          canWrite &&
          ev.key === "Delete" &&
          sel.selectedFieldUids.size === 1 &&
          sel.selectionRanges.length === 0 &&
          sel.selectedRowUids.size === 0 &&
          onDeleteField
        ) {
          const col = selectedColField;
          if (col) {
            if (!col.is_primary) {
              void handleDeleteColumn(col);
            } else {
              noticeMsg = ft("tables.field.primary_cannot_delete_hint");
            }
            return;
          }
        }
        void handleBatchClear();
        return;
      case "PageDown":
        ev.preventDefault();
        moveFocusBy(10, 0, ev.shiftKey);
        return;
      case "PageUp":
        ev.preventDefault();
        moveFocusBy(-10, 0, ev.shiftKey);
        return;
      default:
        break;
    }

    // Printable character initiates inline edit
    if (ev.key.length === 1 && !mod && !ev.altKey && sel.focusCell) {
      ev.preventDefault();
      void startEditing(sel.focusCell.recordUid, sel.focusCell.fieldUid, ev.key);
    }
  }

  // ---- Clipboard TSV Serialize & Parse (T066) ----
  function serializeTsv(rows: string[][]): string {
    return rows
      .map((row) =>
        row
          .map((cell) => {
            if (/[\t\n\r"]/.test(cell)) {
              return `"${cell.replace(/"/g, '""')}"`;
            }
            return cell;
          })
          .join("\t"),
      )
      .join("\n");
  }

  function parseTsv(raw: string): string[][] {
    const normalized = raw.replace(/\r\n/g, "\n").replace(/\r/g, "\n");
    if (normalized === "") return [];
    const lines = normalized.endsWith("\n")
      ? normalized.slice(0, -1).split("\n")
      : normalized.split("\n");
    return lines.map((line) => line.split("\t").map((cell) => {
      if (cell.startsWith('"') && cell.endsWith('"') && cell.length >= 2) {
        return cell.slice(1, -1).replace(/""/g, '"');
      }
      return cell;
    }));
  }

  async function handleCopy(isCut: boolean): Promise<void> {
    const cells = getSelectedCellsOrdered();
    if (cells.length === 0) return;

    const rowIndices = [...new Set(cells.map((c) => c.rowIdx))].sort((a, b) => a - b);
    const colIndices = [...new Set(cells.map((c) => c.colIdx))].sort((a, b) => a - b);
    const cellSet = new Set(cells.map((c) => `${c.rowIdx}:${c.colIdx}`));

    const matrix: string[][] = [];
    for (const rIdx of rowIndices) {
      const rec = visibleRecords[rIdx];
      if (!rec) continue;
      const line: string[] = [];
      for (const cIdx of colIndices) {
        const field = visibleFields[cIdx];
        if (!field || !cellSet.has(`${rIdx}:${cIdx}`)) {
          line.push("");
        } else {
          line.push(rawEditableString(rec.values[field.field_uid], field));
        }
      }
      matrix.push(line);
    }

    const tsv = serializeTsv(matrix);
    internalClipboardTsv = tsv;
    try {
      await navigator.clipboard?.writeText(tsv);
    } catch {
      // Clipboard API may be unavailable in non-secure contexts; internalClipboardTsv remains populated.
    }

    if (isCut) {
      const ok = await clearSelectedCellsInternal(false);
      if (ok) {
        noticeMsg = ft("tables.grid.cut_notice", {
          rows: rowIndices.length,
          cols: colIndices.length,
        });
      }
    } else {
      noticeMsg = ft("tables.grid.copied_notice", {
        rows: rowIndices.length,
        cols: colIndices.length,
      });
    }
  }

  async function clearSelectedCellsInternal(showNotice: boolean): Promise<boolean> {
    if (!canWrite) {
      noticeMsg = ft("tables.grid.readonly_notice");
      return false;
    }
    const cells = getSelectedCellsOrdered();
    const changes: UndoCellChange[] = [];
    let skippedReadonly = 0;
    for (const c of cells) {
      const field = fieldByUid.get(c.fieldUid);
      const rec = recordByUid.get(c.recordUid);
      if (!field || !rec) continue;
      if (isCellReadonly(c.recordUid, field)) {
        skippedReadonly += 1;
        continue;
      }
      const prev = rec.values[c.fieldUid] ?? null;
      if (prev !== null && prev !== "") {
        changes.push({ recordUid: c.recordUid, fieldUid: c.fieldUid, before: prev, after: null });
      }
    }
    if (changes.length > 0) {
      const ok = await commitCellChanges(changes, true);
      if (ok && showNotice) {
        noticeMsg = ft("tables.grid.cleared_notice", { count: changes.length });
      }
      return ok;
    } else if (skippedReadonly > 0 && showNotice) {
      noticeMsg = ft("tables.grid.readonly_notice");
      return false;
    }
    return true;
  }

  async function handleBatchClear(): Promise<void> {
    await clearSelectedCellsInternal(true);
  }

  // ---- Rectangular Paste Precheck (T066 + T067 Hidden Row Span Guard) ----
  async function openPasteFromClipboard(): Promise<void> {
    let text = internalClipboardTsv;
    try {
      const clip = await navigator.clipboard?.readText();
      if (clip && clip.length > 0) text = clip;
    } catch {
      // Use internalClipboardTsv fallback if Clipboard API is blocked
    }
    openPastePrecheck(text);
  }

  function openPastePrecheck(tsvText: string): void {
    pasteRawTsv = tsvText;
    pasteMatrix = parseTsv(tsvText);
    pasteIncludeHidden = false;
    pasteSkipInvalid = false;
    pasteTouchedIssueCells = new Set();
    pasteModalOpen = true;
  }

  function handlePasteTextInput(nextRaw: string): void {
    pasteRawTsv = nextRaw;
    pasteMatrix = parseTsv(nextRaw);
    pasteTouchedIssueCells = new Set();
  }

  function updatePasteMatrixCell(r: number, c: number, nextVal: string): void {
    const key = `${r}:${c}`;
    if (!pasteTouchedIssueCells.has(key)) {
      const nextTouched = new Set(pasteTouchedIssueCells);
      nextTouched.add(key);
      pasteTouchedIssueCells = nextTouched;
    }
    const next = pasteMatrix.map((row, ri) =>
      ri === r ? row.map((cell, ci) => (ci === c ? nextVal : cell)) : row,
    );
    pasteMatrix = next;
    pasteRawTsv = serializeTsv(next);
  }

  const pastePrecheck = $derived.by((): PastePrecheckResult => {
    const rowCount = pasteMatrix.length;
    const colCount = pasteMatrix.reduce((acc, row) => Math.max(acc, row.length), 0);
    if (rowCount === 0 || colCount === 0) {
      return { rowCount: 0, colCount: 0, validCells: [], issues: [], hiddenRowsInSpan: 0 };
    }

    const startVisRowIdx = sel.anchorCell
      ? (visibleRecordIndexByUid.get(sel.anchorCell.recordUid) ?? 0)
      : 0;
    const startVisColIdx = sel.anchorCell
      ? (visibleFieldIndexByUid.get(sel.anchorCell.fieldUid) ?? 0)
      : 0;

    // Count hidden rows in full record order between first target visible row and last target visible row
    let hiddenRowsInSpan = 0;
    const firstVisRec = visibleRecords[startVisRowIdx];
    const lastVisIdx = Math.min(visibleRecords.length - 1, startVisRowIdx + rowCount - 1);
    const lastVisRec = visibleRecords[lastVisIdx];
    let fullStartIdx = 0;
    if (firstVisRec) {
      fullStartIdx = records.findIndex((r) => r.record_uid === firstVisRec.record_uid);
      if (fullStartIdx < 0) fullStartIdx = 0;
      const fullEndByVis = lastVisRec
        ? records.findIndex((r) => r.record_uid === lastVisRec.record_uid)
        : fullStartIdx;
      const fullEndByCount = Math.min(records.length - 1, fullStartIdx + rowCount - 1);
      const fullEndIdx = Math.max(fullEndByVis, fullEndByCount);
      if (fullEndIdx > fullStartIdx) {
        for (let i = fullStartIdx; i <= fullEndIdx; i += 1) {
          const rec = records[i];
          if (rec && hiddenRowSet.has(rec.record_uid)) {
            hiddenRowsInSpan += 1;
          }
        }
      }
    }

    // Build target row list: by default ONLY visible rows; if user explicitly opts in, include hidden rows in span
    const targetRows: Array<GridRecordItem | null> = [];
    if (pasteIncludeHidden && hiddenRowsInSpan > 0) {
      for (let r = 0; r < rowCount; r += 1) {
        targetRows.push(records[fullStartIdx + r] ?? null);
      }
    } else {
      for (let r = 0; r < rowCount; r += 1) {
        targetRows.push(visibleRecords[startVisRowIdx + r] ?? null);
      }
    }

    const validCells: PasteTargetCell[] = [];
    const issues: PasteIssue[] = [];

    // Precompute uniqueness maps per unique field
    const uniqueFieldBuckets = new Map<string, Map<string, Set<string>>>();
    for (const f of visibleFields) {
      if (!f.is_unique) continue;
      const valToRecords = new Map<string, Set<string>>();
      for (const rec of records) {
        const v = rec.values[f.field_uid];
        if (v !== null && v !== undefined && String(v).trim() !== "") {
          const norm = String(v).trim();
          let set = valToRecords.get(norm);
          if (!set) {
            set = new Set();
            valToRecords.set(norm, set);
          }
          set.add(rec.record_uid);
        }
      }
      uniqueFieldBuckets.set(f.field_uid, valToRecords);
    }

    const seenInPasteByField = new Map<string, Set<string>>();

    for (let mr = 0; mr < rowCount; mr += 1) {
      const rowData = pasteMatrix[mr] ?? [];
      const targetRec = targetRows[mr] ?? null;
      for (let mc = 0; mc < colCount; mc += 1) {
        const rawVal = rowData[mc] ?? "";
        const targetField = visibleFields[startVisColIdx + mc] ?? null;

        if (!targetRec || !targetField) {
          issues.push({
            id: `${mr}:${mc}:oor`,
            matrixRow: mr,
            matrixCol: mc,
            recordUid: targetRec?.record_uid ?? null,
            fieldUid: targetField?.field_uid ?? null,
            locationLabel: `R${mr + 1}:C${mc + 1}`,
            rawValue: rawVal,
            reasonKey: "tables.grid.paste_reason.out_of_range",
            category: "out_of_range",
            editable: false,
          });
          continue;
        }

        const locLabel = `${targetRec.record_uid.slice(0, 8)} / ${targetField.name}`;

        if (isCellReadonly(targetRec.record_uid, targetField)) {
          issues.push({
            id: `${mr}:${mc}:ro`,
            matrixRow: mr,
            matrixCol: mc,
            recordUid: targetRec.record_uid,
            fieldUid: targetField.field_uid,
            locationLabel: locLabel,
            rawValue: rawVal,
            reasonKey: "tables.grid.paste_reason.readonly",
            category: "readonly",
            editable: false,
          });
          continue;
        }

        const parsed = parseValueForField(rawVal, targetField);
        if (!parsed.ok) {
          issues.push({
            id: `${mr}:${mc}:type`,
            matrixRow: mr,
            matrixCol: mc,
            recordUid: targetRec.record_uid,
            fieldUid: targetField.field_uid,
            locationLabel: locLabel,
            rawValue: rawVal,
            reasonKey: parsed.reasonKey,
            category: "invalid",
            editable: true,
          });
          continue;
        }

        // Uniqueness check against existing records + intra-paste duplicates
        if (targetField.is_unique && parsed.value !== null && String(parsed.value).trim() !== "") {
          const norm = String(parsed.value).trim();
          const existingHolders = uniqueFieldBuckets.get(targetField.field_uid)?.get(norm);
          const conflictsExisting =
            existingHolders !== undefined &&
            ([...existingHolders].some((uid) => uid !== targetRec.record_uid));
          let seenSet = seenInPasteByField.get(targetField.field_uid);
          if (!seenSet) {
            seenSet = new Set();
            seenInPasteByField.set(targetField.field_uid, seenSet);
          }
          const conflictsIntraPaste = seenSet.has(norm);
          seenSet.add(norm);

          if (conflictsExisting || conflictsIntraPaste) {
            issues.push({
              id: `${mr}:${mc}:dup`,
              matrixRow: mr,
              matrixCol: mc,
              recordUid: targetRec.record_uid,
              fieldUid: targetField.field_uid,
              locationLabel: locLabel,
              rawValue: rawVal,
              reasonKey: "tables.grid.paste_reason.duplicate",
              category: "duplicate",
              editable: true,
            });
            continue;
          }
        }

        validCells.push({
          matrixRow: mr,
          matrixCol: mc,
          recordUid: targetRec.record_uid,
          fieldUid: targetField.field_uid,
          parsedValue: parsed.value,
        });
      }
    }

    return { rowCount, colCount, validCells, issues, hiddenRowsInSpan };
  });

  const pasteDisplayRows = $derived.by(() => {
    const byKey = new Map<
      string,
      {
        cellKey: string;
        matrixRow: number;
        matrixCol: number;
        locationLabel: string;
        rawValue: string;
        reasonKey: string | null;
        category: PasteIssue["category"] | "resolved";
        editable: boolean;
      }
    >();
    for (const issue of pastePrecheck.issues) {
      const cellKey = `${issue.matrixRow}:${issue.matrixCol}`;
      byKey.set(cellKey, {
        cellKey,
        matrixRow: issue.matrixRow,
        matrixCol: issue.matrixCol,
        locationLabel: issue.locationLabel,
        rawValue: issue.rawValue,
        reasonKey: issue.reasonKey,
        category: issue.category,
        editable: issue.editable,
      });
    }
    for (const vc of pastePrecheck.validCells) {
      const cellKey = `${vc.matrixRow}:${vc.matrixCol}`;
      if (!pasteTouchedIssueCells.has(cellKey) || byKey.has(cellKey)) continue;
      const fName = fieldByUid.get(vc.fieldUid)?.name ?? vc.fieldUid;
      byKey.set(cellKey, {
        cellKey,
        matrixRow: vc.matrixRow,
        matrixCol: vc.matrixCol,
        locationLabel: `${vc.recordUid.slice(0, 8)} / ${fName}`,
        rawValue: pasteMatrix[vc.matrixRow]?.[vc.matrixCol] ?? "",
        reasonKey: null,
        category: "resolved",
        editable: true,
      });
    }
    return [...byKey.values()].sort(
      (a, b) => a.matrixRow - b.matrixRow || a.matrixCol - b.matrixCol,
    );
  });

  function cancelPasteModal(): void {
    pasteModalOpen = false;
    noticeMsg = ft("tables.grid.paste_cancelled");
  }

  async function commitPasteModal(): Promise<void> {
    if (pastePrecheck.issues.length > 0 && !pasteSkipInvalid) return;
    if (pastePrecheck.validCells.length === 0) {
      pasteModalOpen = false;
      return;
    }
    const changes: UndoCellChange[] = [];
    for (const vc of pastePrecheck.validCells) {
      const rec = recordByUid.get(vc.recordUid);
      if (!rec) continue;
      changes.push({
        recordUid: vc.recordUid,
        fieldUid: vc.fieldUid,
        before: rec.values[vc.fieldUid] ?? null,
        after: vc.parsedValue,
      });
    }
    const ok = await commitCellChanges(changes, true);
    if (ok) {
      pasteModalOpen = false;
      noticeMsg = ft("tables.grid.paste_committed", { count: changes.length });
    }
  }

  // ---- Drag Fill Handle Commit (T066) ----
  async function commitDragFill(bounds: {
    minRow: number;
    maxRow: number;
    minCol: number;
    maxCol: number;
  }): Promise<void> {
    if (!primaryBounds) return;
    const srcMinR = primaryBounds.minRow;
    const srcMaxR = primaryBounds.maxRow;
    const srcMinC = primaryBounds.minCol;
    const srcMaxC = primaryBounds.maxCol;
    const srcRows = srcMaxR - srcMinR + 1;
    const srcCols = srcMaxC - srcMinC + 1;

    const changes: UndoCellChange[] = [];

    for (let r = bounds.minRow; r <= bounds.maxRow; r += 1) {
      for (let c = bounds.minCol; c <= bounds.maxCol; c += 1) {
        // Skip source cells themselves
        if (r >= srcMinR && r <= srcMaxR && c >= srcMinC && c <= srcMaxC) continue;
        const targetRec = visibleRecords[r];
        const targetField = visibleFields[c];
        if (!targetRec || !targetField) continue;
        if (isCellReadonly(targetRec.record_uid, targetField)) continue;

        let nextVal: unknown = null;
        // Linear numeric extension for vertical single-column fill with >= 2 numeric source values
        if (
          srcRows >= 2 &&
          c >= srcMinC &&
          c <= srcMaxC &&
          (targetField.field_type === "integer" || targetField.field_type === "decimal")
        ) {
          const rA = visibleRecords[srcMinR];
          const rB = visibleRecords[srcMinR + 1];
          const rawA = rA?.values[targetField.field_uid];
          const rawB = rB?.values[targetField.field_uid];
          const vA =
            rawA !== null && rawA !== undefined && String(rawA).trim() !== ""
              ? Number(rawA)
              : NaN;
          const vB =
            rawB !== null && rawB !== undefined && String(rawB).trim() !== ""
              ? Number(rawB)
              : NaN;
          if (Number.isFinite(vA) && Number.isFinite(vB)) {
            const step = vB - vA;
            const computed = vA + step * (r - srcMinR);
            nextVal = targetField.field_type === "integer" ? Math.round(computed) : computed;
          }
        }

        if (nextVal === null) {
          const srcR = srcMinR + (((r - srcMinR) % srcRows) + srcRows) % srcRows;
          const srcC = srcMinC + (((c - srcMinC) % srcCols) + srcCols) % srcCols;
          const srcRec = visibleRecords[srcR];
          const srcField = visibleFields[srcC];
          if (srcRec && srcField) {
            nextVal = srcRec.values[srcField.field_uid] ?? null;
          }
        }

        const prevVal = targetRec.values[targetField.field_uid] ?? null;
        if (JSON.stringify(prevVal) !== JSON.stringify(nextVal)) {
          changes.push({
            recordUid: targetRec.record_uid,
            fieldUid: targetField.field_uid,
            before: prevVal,
            after: nextVal,
          });
        }
      }
    }

    if (changes.length > 0) {
      const ok = await commitCellChanges(changes, true);
      if (ok) {
        const startRec = visibleRecords[bounds.minRow];
        const endRec = visibleRecords[bounds.maxRow];
        const startField = visibleFields[bounds.minCol];
        const endField = visibleFields[bounds.maxCol];
        if (startRec && endRec && startField && endField) {
          sel.selectionRanges = [
            {
              startRecordUid: startRec.record_uid,
              endRecordUid: endRec.record_uid,
              startFieldUid: startField.field_uid,
              endFieldUid: endField.field_uid,
            },
          ];
        }
        noticeMsg = ft("tables.grid.filled_notice", { count: changes.length });
      }
    }
  }

  // ---- Find & Replace (T066) ----
  const findMatches = $derived.by(() => {
    const q = findQuery;
    if (!q) return [] as Array<{ recordUid: string; fieldUid: string; rowIdx: number; colIdx: number }>;
    const needle = findCaseSensitive ? q : q.toLowerCase();
    const out: Array<{ recordUid: string; fieldUid: string; rowIdx: number; colIdx: number }> = [];
    for (let rIdx = 0; rIdx < visibleRecords.length; rIdx += 1) {
      const rec = visibleRecords[rIdx];
      if (!rec) continue;
      for (let cIdx = 0; cIdx < visibleFields.length; cIdx += 1) {
        const field = visibleFields[cIdx];
        if (!field) continue;
        if (findInSelectionOnly && !isCellSelected(rec.record_uid, field.field_uid)) continue;
        const text = rawEditableString(rec.values[field.field_uid], field);
        const hay = findCaseSensitive ? text : text.toLowerCase();
        if (hay.includes(needle)) {
          out.push({ recordUid: rec.record_uid, fieldUid: field.field_uid, rowIdx: rIdx, colIdx: cIdx });
        }
      }
    }
    return out;
  });

  function jumpToMatch(idx: number): void {
    if (findMatches.length === 0) return;
    const wrapped = ((idx % findMatches.length) + findMatches.length) % findMatches.length;
    activeMatchIdx = wrapped;
    const hit = findMatches[wrapped];
    if (hit) {
      selectSingleCell(hit.recordUid, hit.fieldUid);
      scrollToCell(hit.rowIdx, hit.colIdx);
    }
  }

  function replaceAllOccurrences(source: string, needle: string, replacement: string): string {
    if (!needle) return source;
    if (findCaseSensitive) {
      return source.split(needle).join(replacement);
    }
    const escaped = needle.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    return source.replace(new RegExp(escaped, "gi"), () => replacement);
  }

  async function handleReplaceCurrent(): Promise<void> {
    if (findMatches.length === 0) return;
    const hit =
      findMatches[((activeMatchIdx % findMatches.length) + findMatches.length) % findMatches.length];
    if (!hit) return;
    const field = fieldByUid.get(hit.fieldUid);
    const rec = recordByUid.get(hit.recordUid);
    if (!field || !rec) return;
    if (isCellReadonly(hit.recordUid, field)) {
      noticeMsg = ft("tables.grid.readonly_notice");
      return;
    }
    const before = rec.values[hit.fieldUid] ?? null;
    const nextStr = replaceAllOccurrences(rawEditableString(before, field), findQuery, replaceText);
    const parsed = parseValueForField(nextStr, field);
    if (!parsed.ok) {
      noticeMsg = ft(parsed.reasonKey);
      return;
    }
    const ok = await commitCellChanges(
      [{ recordUid: hit.recordUid, fieldUid: hit.fieldUid, before, after: parsed.value }],
      true,
    );
    if (ok) noticeMsg = ft("tables.grid.replaced_notice", { count: 1 });
  }

  async function handleReplaceAll(): Promise<void> {
    if (findMatches.length === 0) return;
    const changes: UndoCellChange[] = [];
    let skippedReadonly = 0;
    for (const hit of findMatches) {
      const field = fieldByUid.get(hit.fieldUid);
      const rec = recordByUid.get(hit.recordUid);
      if (!field || !rec) continue;
      if (isCellReadonly(hit.recordUid, field)) {
        skippedReadonly += 1;
        continue;
      }
      const before = rec.values[hit.fieldUid] ?? null;
      const nextStr = replaceAllOccurrences(rawEditableString(before, field), findQuery, replaceText);
      const parsed = parseValueForField(nextStr, field);
      if (!parsed.ok) continue;
      if (JSON.stringify(before) !== JSON.stringify(parsed.value)) {
        changes.push({ recordUid: hit.recordUid, fieldUid: hit.fieldUid, before, after: parsed.value });
      }
    }
    if (changes.length > 0) {
      const ok = await commitCellChanges(changes, true);
      if (ok) noticeMsg = ft("tables.grid.replaced_notice", { count: changes.length });
    } else if (skippedReadonly > 0) {
      noticeMsg = ft("tables.grid.readonly_notice");
    }
  }

  // ---- Undo / Redo (T066) ----
  async function handleUndo(): Promise<void> {
    const top = undoStack[undoStack.length - 1];
    if (!top) return;
    const reversed: UndoCellChange[] = top.changes.map((c) => ({
      recordUid: c.recordUid,
      fieldUid: c.fieldUid,
      before: c.after,
      after: c.before,
    }));
    const ok = await commitCellChanges(reversed, false);
    if (ok) {
      undoStack = undoStack.slice(0, -1);
      redoStack = [...redoStack.slice(-(MAX_UNDO_STEPS - 1)), top];
      noticeMsg = ft("tables.grid.undo_done");
    }
  }

  async function handleRedo(): Promise<void> {
    const top = redoStack[redoStack.length - 1];
    if (!top) return;
    const ok = await commitCellChanges(top.changes, false);
    if (ok) {
      redoStack = redoStack.slice(0, -1);
      undoStack = [...undoStack.slice(-(MAX_UNDO_STEPS - 1)), top];
      noticeMsg = ft("tables.grid.redo_done");
    }
  }

  // ---- Row & Column Operations (T067) ----
  async function handleDuplicateSelectedRows(): Promise<void> {
    if (!canWrite || selectedDistinctRowUids.length === 0) return;
    const ops: GridBatchOp[] = [];
    for (const rUid of selectedDistinctRowUids) {
      const rec = recordByUid.get(rUid);
      if (!rec) continue;
      const cloned: Record<string, unknown> = {};
      for (const field of fields) {
        if (READONLY_FIELD_TYPES.has(field.field_type)) continue;
        const val = rec.values[field.field_uid];
        if (val !== undefined && !isRedactedValue(val)) {
          cloned[field.field_uid] =
            field.is_unique && typeof val === "string" ? `${val}-copy` : val;
        }
      }
      ops.push({ op: "create", values: cloned });
    }
    if (ops.length > 0) {
      await onBatchRecords(ops);
    }
  }

  async function handleDeleteSelectedRows(): Promise<void> {
    if (!canWrite || busy || localBusy || selectedDistinctRowUids.length === 0) return;
    const targetUids = new Set(selectedDistinctRowUids);
    const ops: GridBatchOp[] = [];
    for (const rUid of targetUids) {
      const rec = recordByUid.get(rUid);
      if (!rec) continue;
      ops.push({ op: "delete", record_uid: rUid, expected_version: rec.version });
    }
    if (ops.length === 0) return;
    if (editingCell && targetUids.has(editingCell.recordUid)) {
      editingCell = null;
      editDraft = "";
      isComposing = false;
    }
    localBusy = true;
    try {
      const ok = await onBatchRecords(ops);
      if (ok) {
        sel.selectedRowUids = new Set();
        sel.selectionRanges = [];
        if (sel.focusCell && targetUids.has(sel.focusCell.recordUid)) {
          sel.focusCell = null;
        }
        if (sel.anchorCell && targetUids.has(sel.anchorCell.recordUid)) {
          sel.anchorCell = null;
        }
      }
    } finally {
      localBusy = false;
    }
  }

  async function handleDeleteSingleRow(rec: GridRecordItem): Promise<void> {
    if (!canWrite || busy || localBusy) return;
    if (editingCell?.recordUid === rec.record_uid) {
      editingCell = null;
      editDraft = "";
      isComposing = false;
    }
    localBusy = true;
    try {
      const ok = await onBatchRecords([
        { op: "delete", record_uid: rec.record_uid, expected_version: rec.version },
      ]);
      if (ok) {
        if (sel.selectedRowUids.has(rec.record_uid)) {
          const next = new Set(sel.selectedRowUids);
          next.delete(rec.record_uid);
          sel.selectedRowUids = next;
        }
        sel.selectionRanges = sel.selectionRanges.filter(
          (rng) => rng.startRecordUid !== rec.record_uid && rng.endRecordUid !== rec.record_uid,
        );
        if (sel.focusCell?.recordUid === rec.record_uid) {
          sel.focusCell = null;
        }
        if (sel.anchorCell?.recordUid === rec.record_uid) {
          sel.anchorCell = null;
        }
      }
    } finally {
      localBusy = false;
    }
  }

  function handleHideSelectedRows(): void {
    if (selectedDistinctRowUids.length === 0) return;
    const next = new Set(hiddenRowUids);
    for (const uid of selectedDistinctRowUids) next.add(uid);
    hiddenRowUids = [...next];
    sel.selectedRowUids = new Set();
    sel.selectionRanges = [];
    emitLayout();
  }

  function handleUnhideAllRows(): void {
    hiddenRowUids = [];
    emitLayout();
  }

  function toggleFieldVisibility(fieldUid: string): void {
    const next = new Set(hiddenFieldUids);
    if (next.has(fieldUid)) next.delete(fieldUid);
    else next.add(fieldUid);
    hiddenFieldUids = [...next];
    emitLayout();
  }

  async function handleAddColumnSubmit(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    const trimmed = newColName.trim();
    if (!trimmed || !onAddField) return;
    await onAddField(trimmed, newColType);
    newColName = "";
  }

  async function handleDuplicateColumn(field: GridFieldDef): Promise<void> {
    if (!onAddField) return;
    await onAddField(
      `${field.name}${ft("tables.duplicate_suffix")}`,
      field.field_type,
      field.config,
    );
  }

  async function handleSaveRenameCol(fieldUid: string): Promise<void> {
    const trimmed = renameColDraft.trim();
    if (!trimmed || !onRenameField) return;
    await onRenameField(fieldUid, trimmed);
    renamingColUid = null;
  }

  async function handleDeleteColumn(field: GridFieldDef): Promise<void> {
    if (!canWrite || !onDeleteField) return;
    if (field.is_primary) {
      noticeMsg = ft("tables.field.primary_cannot_delete_hint");
      return;
    }
    if (fullscreen) {
      toggleFullscreen();
    }
    await onDeleteField(field.field_uid);
  }

  // Column drag reorder
  function handleColDragStart(ev: DragEvent, fieldUid: string): void {
    if (resizingFieldUid || hoveringResizerFieldUid === fieldUid) {
      ev.preventDefault();
      return;
    }
    draggingFieldUid = fieldUid;
    if (ev.dataTransfer) {
      ev.dataTransfer.effectAllowed = "move";
      ev.dataTransfer.setData("text/plain", `col:${fieldUid}`);
    }
  }

  function preventResizerDrag(ev: DragEvent): void {
    ev.preventDefault();
    ev.stopPropagation();
  }

  function handleResizerLeave(fieldUid: string): void {
    if (hoveringResizerFieldUid === fieldUid) {
      hoveringResizerFieldUid = null;
    }
  }

  async function handleColDrop(ev: DragEvent, targetFieldUid: string): Promise<void> {
    ev.preventDefault();
    const dt = ev.dataTransfer?.getData("text/plain") ?? "";
    const fallbackUid = dt.startsWith("col:") ? dt.slice(4) : null;
    const sourceUid = draggingFieldUid ?? fallbackUid;
    draggingFieldUid = null;
    if (!sourceUid || sourceUid === targetFieldUid || !onReorderFields) return;
    const ordered = fields.map((f) => f.field_uid);
    const sourceIdx = ordered.indexOf(sourceUid);
    const targetIdx = ordered.indexOf(targetFieldUid);
    if (sourceIdx < 0 || targetIdx < 0) return;
    ordered.splice(sourceIdx, 1);
    ordered.splice(targetIdx, 0, sourceUid);
    await onReorderFields(ordered);
  }

  // Row drag reorder
  function handleRowDragStart(ev: DragEvent, recordUid: string): void {
    draggingRecordUid = recordUid;
    if (ev.dataTransfer) {
      ev.dataTransfer.effectAllowed = "move";
      ev.dataTransfer.setData("text/plain", `row:${recordUid}`);
    }
  }

  async function handleRowDrop(ev: DragEvent, targetRecordUid: string): Promise<void> {
    ev.preventDefault();
    const dt = ev.dataTransfer?.getData("text/plain") ?? "";
    const fallbackUid = dt.startsWith("row:") ? dt.slice(4) : null;
    const sourceUid = draggingRecordUid ?? fallbackUid;
    draggingRecordUid = null;
    if (!sourceUid || sourceUid === targetRecordUid || !onReorderRecords) return;
    const ordered = records.map((r) => r.record_uid);
    const sourceIdx = ordered.indexOf(sourceUid);
    const targetIdx = ordered.indexOf(targetRecordUid);
    if (sourceIdx < 0 || targetIdx < 0) return;
    ordered.splice(sourceIdx, 1);
    ordered.splice(targetIdx, 0, sourceUid);
    await onReorderRecords(ordered);
  }

  // Column resize pointer handlers (Pointer Events for mouse, touch & pen)
  function startColResize(ev: PointerEvent, fieldUid: string): void {
    if (ev.pointerType === "mouse" && ev.button !== 0) return;
    ev.preventDefault();
    ev.stopPropagation();
    try {
      (ev.currentTarget as HTMLElement | null)?.setPointerCapture?.(ev.pointerId);
    } catch {
      // Synthetic pointer events in unit/headless environments may not have an active pointerId
    }
    resizingFieldUid = fieldUid;
    resizeStartX = ev.clientX;
    resizeStartWidth = getColWidth(fieldUid);
  }

  // Conditional Formatting Evaluation (keyed strictly by stable fieldUid, T067)
  function getConditionalTone(record: GridRecordItem, fieldUid: string): ConditionalTone | null {
    for (const rule of conditionalRules) {
      if (rule.fieldUid !== fieldUid) continue;
      const val = record.values[fieldUid];
      const cfField = fieldByUid.get(fieldUid);
      const str = rawEditableString(val, cfField).trim();
      const target = rule.value.trim();
      let matched = false;
      switch (rule.operator) {
        case "is_empty":
          matched = str === "";
          break;
        case "not_empty":
          matched = str !== "";
          break;
        case "equals":
          matched = str === target;
          break;
        case "not_equals":
          matched = str !== target;
          break;
        case "contains":
          matched = target !== "" && str.toLowerCase().includes(target.toLowerCase());
          break;
        case "gt": {
          const a = extractNumericAmount(val);
          const b = Number(target);
          matched = a !== null && Number.isFinite(b) && a > b;
          break;
        }
        case "lt": {
          const a = extractNumericAmount(val);
          const b = Number(target);
          matched = a !== null && Number.isFinite(b) && a < b;
          break;
        }
      }
      if (matched) return rule.tone;
    }
    return null;
  }

  function addConditionalRule(): void {
    if (!ruleFieldUid) return;
    conditionalRules = [
      ...conditionalRules,
      {
        id: `cf_${Date.now()}_${Math.random().toString(36).slice(2, 6)}`,
        fieldUid: ruleFieldUid,
        operator: ruleOperator,
        value: ruleValue,
        tone: ruleTone,
      },
    ];
    ruleValue = "";
    emitLayout();
  }

  function removeConditionalRule(id: string): void {
    conditionalRules = conditionalRules.filter((r) => r.id !== id);
    emitLayout();
  }

  // ---- Column Summary Footer with Currency Grouping (T067 & PRD §7.2) ----
  function extractNumericAmount(val: unknown): number | null {
    if (val === null || val === undefined || val === "") return null;
    if (isRedactedValue(val) || getDerivedError(val) !== null) return null;
    if (typeof val === "number") return Number.isFinite(val) ? val : null;
    if (typeof val === "object" && val !== null) {
      const obj = val as Record<string, unknown>;
      if ("amount" in obj) {
        const n = Number(obj["amount"]);
        return Number.isFinite(n) ? n : null;
      }
      return null;
    }
    const str = String(val).trim();
    const curMatch = /^[A-Za-z]{3}\s+(-?\d+(?:\.\d+)?)$/.exec(str);
    if (curMatch && curMatch[1]) {
      const n = Number(curMatch[1]);
      return Number.isFinite(n) ? n : null;
    }
    const n = Number(str.replace(/%$/, "").trim());
    return Number.isFinite(n) ? n : null;
  }

  function extractCurrencyEntry(
    val: unknown,
    field: GridFieldDef,
  ): { currency: string; amount: number } | null {
    if (val === null || val === undefined || val === "") return null;
    if (isRedactedValue(val) || getDerivedError(val) !== null) return null;
    const rawDefault = field.config?.["default_currency"] ?? field.config?.["currency"];
    const defaultCur =
      typeof rawDefault === "string" && rawDefault.trim() !== ""
        ? rawDefault.trim().toUpperCase()
        : "DEFAULT";

    if (typeof val === "object" && val !== null) {
      const obj = val as Record<string, unknown>;
      const n = Number(obj["amount"]);
      const c =
        typeof obj["currency"] === "string" && obj["currency"].trim() !== ""
          ? obj["currency"].trim().toUpperCase()
          : defaultCur;
      return Number.isFinite(n) ? { currency: c, amount: n } : null;
    }
    if (typeof val === "number") {
      return Number.isFinite(val) ? { currency: defaultCur, amount: val } : null;
    }
    const str = String(val).trim();
    const m = /^([A-Za-z]{3})\s+(-?\d+(?:\.\d+)?)$/.exec(str);
    if (m && m[1] && m[2]) {
      const n = Number(m[2]);
      return Number.isFinite(n) ? { currency: m[1].toUpperCase(), amount: n } : null;
    }
    const plain = Number(str);
    return Number.isFinite(plain) ? { currency: defaultCur, amount: plain } : null;
  }

  function aggregateNumbers(nums: number[], mode: SummaryMode): number {
    if (nums.length === 0) return 0;
    if (mode === "sum") return nums.reduce((a, b) => a + b, 0);
    if (mode === "avg") return nums.reduce((a, b) => a + b, 0) / nums.length;
    if (mode === "min") return Math.min(...nums);
    if (mode === "max") return Math.max(...nums);
    return nums.length;
  }

  const numberFormatCache = new Map<string, Intl.NumberFormat>();

  function getCachedNumberFormat(loc: string, maximumFractionDigits?: number): Intl.NumberFormat {
    const key = `${loc}:${maximumFractionDigits ?? "default"}`;
    let fmt = numberFormatCache.get(key);
    if (!fmt) {
      fmt =
        maximumFractionDigits !== undefined
          ? new Intl.NumberFormat(loc, { maximumFractionDigits })
          : new Intl.NumberFormat(loc);
      numberFormatCache.set(key, fmt);
    }
    return fmt;
  }

  function computeSummaryTextForField(field: GridFieldDef): string {
    const mode = summaryModes[field.field_uid] ?? "none";
    if (mode === "none") return "";
    if (mode === "count") {
      return getCachedNumberFormat(locale).format(visibleRecords.length);
    }
    if (mode === "non_empty") {
      let count = 0;
      for (const rec of visibleRecords) {
        if (rec.computed_meta?.[field.field_uid]?.status === "redacted") continue;
        const v = rec.values[field.field_uid];
        if (
          v !== null &&
          v !== undefined &&
          !isRedactedValue(v) &&
          getDerivedError(v) === null &&
          String(v).trim() !== ""
        ) {
          count += 1;
        }
      }
      return getCachedNumberFormat(locale).format(count);
    }

    const fmt = getCachedNumberFormat(locale, 2);

    // Currency fields MUST group by currency code and never sum mixed currencies without FX rate
    if (field.field_type === "currency") {
      const groups = new Map<string, number[]>();
      for (const rec of visibleRecords) {
        if (rec.computed_meta?.[field.field_uid]?.status === "redacted") continue;
        const entry = extractCurrencyEntry(rec.values[field.field_uid], field);
        if (!entry) continue;
        let arr = groups.get(entry.currency);
        if (!arr) {
          arr = [];
          groups.set(entry.currency, arr);
        }
        arr.push(entry.amount);
      }
      if (groups.size === 0) return "—";
      const parts: string[] = [];
      for (const [cur, nums] of [...groups.entries()].sort(([a], [b]) => a.localeCompare(b))) {
        const agg = aggregateNumbers(nums, mode);
        parts.push(cur === "DEFAULT" ? fmt.format(agg) : `${cur} ${fmt.format(agg)}`);
      }
      return parts.join(" | ");
    }

    const nums: number[] = [];
    for (const rec of visibleRecords) {
      if (rec.computed_meta?.[field.field_uid]?.status === "redacted") continue;
      const n = extractNumericAmount(rec.values[field.field_uid]);
      if (n !== null) nums.push(n);
    }
    if (nums.length === 0) return "—";
    return fmt.format(aggregateNumbers(nums, mode));
  }

  const summaryTextByFieldUid = $derived.by(() => {
    const map = new Map<string, string>();
    for (const field of visibleFields) {
      const text = computeSummaryTextForField(field);
      if (text) map.set(field.field_uid, text);
    }
    return map;
  });

  function setSummaryMode(fieldUid: string, mode: SummaryMode): void {
    summaryModes = { ...summaryModes, [fieldUid]: mode };
    emitLayout();
  }

  // ---- Fullscreen Toggle + In-Place Return (T065) ----
  function toggleFullscreen(): void {
    if (!fullscreen) {
      savedWindowScrollY = window.scrollY;
      savedGridScrollTop = viewportEl?.scrollTop ?? 0;
      savedGridScrollLeft = viewportEl?.scrollLeft ?? 0;
      fullscreen = true;
      void tick().then(() => {
        measureViewport();
        if (viewportEl) {
          viewportEl.scrollTop = savedGridScrollTop;
          viewportEl.scrollLeft = savedGridScrollLeft;
          scrollTop = viewportEl.scrollTop;
          scrollLeft = viewportEl.scrollLeft;
        }
      });
    } else {
      const curTop = viewportEl?.scrollTop ?? savedGridScrollTop;
      const curLeft = viewportEl?.scrollLeft ?? savedGridScrollLeft;
      fullscreen = false;
      void tick().then(() => {
        window.scrollTo(0, savedWindowScrollY);
        measureViewport();
        if (viewportEl) {
          viewportEl.scrollTop = curTop;
          viewportEl.scrollLeft = curLeft;
          scrollTop = viewportEl.scrollTop;
          scrollLeft = viewportEl.scrollLeft;
        }
      });
    }
  }

  // ---- Scroll & Resize Lifecycle ----
  function handleViewportScroll(): void {
    if (!viewportEl) return;
    if (contextMenu) contextMenu = null;
    scrollTop = viewportEl.scrollTop;
    scrollLeft = viewportEl.scrollLeft;

    // Trigger lazy page fetch when approaching bottom of loaded records
    if (
      hasMore &&
      onLoadMore &&
      !busy &&
      !localBusy &&
      viewportEl.scrollTop + viewportEl.clientHeight >=
        visibleRecords.length * effectiveRowHeight - effectiveRowHeight * 4
    ) {
      void onLoadMore();
    }
  }

  function measureViewport(): void {
    if (!viewportEl) return;
    viewportHeight = Math.max(200, viewportEl.clientHeight || 460);
    viewportWidth = Math.max(320, viewportEl.clientWidth || 920);
  }

  let resizeObserver: ResizeObserver | null = null;

  function onGlobalPointerMove(ev: PointerEvent): void {
    if (resizingFieldUid) {
      const delta = ev.clientX - resizeStartX;
      const nextW = Math.max(MIN_COL_WIDTH, Math.min(MAX_COL_WIDTH, resizeStartWidth + delta));
      colWidths = { ...colWidths, [resizingFieldUid]: nextW };
      return;
    }
    if ((sel.draggingSelect || sel.draggingFill) && ev.pointerType !== "mouse" && typeof document !== "undefined") {
      const el = document.elementFromPoint(ev.clientX, ev.clientY)?.closest<HTMLElement>(
        "[data-record-uid][data-field-uid]",
      );
      const rUid = el?.dataset["recordUid"];
      const fUid = el?.dataset["fieldUid"];
      if (rUid && fUid) {
        handleCellPointerEnter(rUid, fUid);
      }
    }
  }

  function onGlobalPointerUp(ev?: PointerEvent): void {
    if (resizingFieldUid) {
      resizingFieldUid = null;
      emitLayout();
    }
    const clicked = pendingClickCell;
    pendingClickCell = null;
    if (sel.draggingSelect) {
      sel.draggingSelect = false;
    }
    if (sel.draggingFill) {
      const boundsSnapshot = fillPreviewBounds ? { ...fillPreviewBounds } : null;
      sel.draggingFill = false;
      sel.fillTargetCell = null;
      if (boundsSnapshot) {
        void commitDragFill(boundsSnapshot);
      }
      return;
    }
    // Smart 1-click inline edit on blank cells, selects/dates, or clicking an already-focused cell
    if (
      clicked &&
      canWrite &&
      !editingCell &&
      sel.selectionRanges.length === 1 &&
      sel.selectionRanges[0]?.startRecordUid === clicked.recordUid &&
      sel.selectionRanges[0]?.endRecordUid === clicked.recordUid &&
      sel.selectionRanges[0]?.startFieldUid === clicked.fieldUid &&
      sel.selectionRanges[0]?.endFieldUid === clicked.fieldUid
    ) {
      const dist = ev ? Math.hypot(ev.clientX - clicked.x, ev.clientY - clicked.y) : 0;
      const field = fieldByUid.get(clicked.fieldUid);
      if (
        dist < 5 &&
        field &&
        field.field_type !== "checkbox" &&
        field.field_type !== "relation" &&
        !isCellReadonly(clicked.recordUid, field)
      ) {
        const isPickerField =
          field.field_type === "status" ||
          field.field_type === "single_select" ||
          field.field_type === "date" ||
          (isSingleRefField(field) && getRefCandidates(field).length > 0);
        if (isPickerField || clicked.wasFocused || clicked.wasEmpty) {
          void startEditing(clicked.recordUid, clicked.fieldUid);
        }
      }
    }
  }

  function focusQuickAddField(fieldUid: string): void {
    if (fieldUid === firstEditableFieldUid && quickAddInputEl) {
      quickAddInputEl.focus();
      return;
    }
    const target = quickAddRowEl?.querySelector<HTMLElement>(
      `[data-quick-add-field="${fieldUid}"]`,
    );
    if (target) {
      target.focus();
      return;
    }
    focusQuickAdd();
  }

  function hasPendingUserInput(values: Record<string, unknown>): boolean {
    const defaults = buildDefaultNewRowValues();
    for (const [k, v] of Object.entries(values)) {
      if (v === null || v === undefined || v === "") continue;
      if (Array.isArray(v) && v.length === 0) continue;
      if (JSON.stringify(v) !== JSON.stringify(defaults[k])) return true;
    }
    return false;
  }

  async function openPendingNewRowCell(fieldUid: string): Promise<void> {
    if (!pendingNewRow) return;
    if (pendingNewRow.editingFieldUid && pendingNewRow.editingFieldUid !== fieldUid) {
      const saved = storeActivePendingCellDraft();
      if (!saved) return;
    }
    const field = fieldByUid.get(fieldUid);
    if (!field || !isFieldEditableForNewRow(field)) return;
    if (field.field_type === "checkbox") {
      const curr = pendingNewRow.values[fieldUid];
      const nextVal = !(curr === true || curr === "true" || curr === 1);
      pendingNewRow = {
        values: { ...pendingNewRow.values, [fieldUid]: nextVal },
        editingFieldUid: null,
      };
      return;
    }
    const existingVal = pendingNewRow.values[fieldUid];
    const matchedOpt =
      field.field_type === "status" || field.field_type === "single_select"
        ? findSelectOption(field, existingVal)
        : null;
    pendingNewRowDraft = matchedOpt
      ? matchedOpt.id
      : isSingleRefField(field)
        ? extractRefUidValue(existingVal)
        : rawEditableString(existingVal, field);
    pendingNewRow = { ...pendingNewRow, editingFieldUid: fieldUid };
    pendingNewRowComposing = false;
    await tick();
    if (pendingNewRowSelectEl) {
      pendingNewRowSelectEl.focus();
    } else if (pendingNewRowInputEl) {
      pendingNewRowInputEl.focus();
      if (pendingNewRowInputEl.type !== "date") {
        pendingNewRowInputEl.select();
      }
    }
  }

  function storeActivePendingCellDraft(): boolean {
    if (!pendingNewRow || !pendingNewRow.editingFieldUid) return true;
    const fUid = pendingNewRow.editingFieldUid;
    const field = fieldByUid.get(fUid);
    if (!field) return true;
    const raw = pendingNewRowDraft;
    if (raw.trim() === "") {
      const nextVals = { ...pendingNewRow.values };
      delete nextVals[fUid];
      pendingNewRow = { ...pendingNewRow, values: nextVals };
      return true;
    }
    const parsed = parseValueForField(raw, field);
    if (!parsed.ok) {
      noticeMsg = ft(parsed.reasonKey);
      return false;
    }
    pendingNewRow = {
      ...pendingNewRow,
      values: { ...pendingNewRow.values, [fUid]: parsed.value },
    };
    return true;
  }

  function cancelPendingNewRow(): void {
    pendingNewRow = null;
    pendingNewRowDraft = "";
    pendingNewRowComposing = false;
    noticeMsg = null;
    restoreGridFocus();
  }

  async function commitPendingNewRow(): Promise<boolean> {
    if (!pendingNewRow || !onCreateRecord || !canWrite || pendingNewRowBusy) return false;
    if (!storeActivePendingCellDraft()) return false;
    const snapshotValues = { ...pendingNewRow.values };
    const missing = getMissingRequiredFields(snapshotValues);
    if (missing.length > 0) {
      const visibleMissing = missing.find((m) => visibleFieldIndexByUid.has(m.field_uid));
      if (visibleMissing) {
        noticeMsg = ft("tables.grid.required_field_prompt", { field: visibleMissing.name });
        await openPendingNewRowCell(visibleMissing.field_uid);
        return false;
      }
      pendingNewRow = null;
      pendingNewRowDraft = "";
      if (onOpenNewRecordForm) {
        await onOpenNewRecordForm(snapshotValues);
      } else {
        noticeMsg = ft("tables.field.required_named", { field: missing[0]!.name });
      }
      return false;
    }
    pendingNewRowBusy = true;
    noticeMsg = null;
    try {
      const created = await onCreateRecord(snapshotValues);
      if (created) {
        pendingNewRow = null;
        pendingNewRowDraft = "";
        pendingNewRowComposing = false;
        await tick();
        if (firstEditableFieldUid) {
          selectSingleCell(created.record_uid, firstEditableFieldUid);
          const rIdx = visibleRecordIndexByUid.get(created.record_uid);
          const cIdx = visibleFieldIndexByUid.get(firstEditableFieldUid);
          if (rIdx !== undefined && cIdx !== undefined) {
            scrollToCell(rIdx, cIdx);
          }
        }
        return true;
      }
      return false;
    } finally {
      pendingNewRowBusy = false;
    }
  }

  function movePendingNewRowCol(delta: number): void {
    if (!pendingNewRow) return;
    if (!storeActivePendingCellDraft()) return;
    const editableVisible = visibleFields.filter(
      (f) => isFieldEditableForNewRow(f) && f.field_type !== "checkbox",
    );
    if (editableVisible.length === 0) return;
    const curIdx = editableVisible.findIndex((f) => f.field_uid === pendingNewRow?.editingFieldUid);
    const nextIdx =
      curIdx < 0
        ? 0
        : Math.max(0, Math.min(editableVisible.length - 1, curIdx + delta));
    const target = editableVisible[nextIdx];
    if (target) {
      void openPendingNewRowCell(target.field_uid);
    }
  }

  function handlePendingNewRowKeyDown(ev: KeyboardEvent): void {
    ev.stopPropagation();
    if (ev.isComposing || pendingNewRowComposing || ev.key === "Process" || ev.keyCode === 229) {
      return;
    }
    if (ev.key === "Enter" && !ev.shiftKey) {
      ev.preventDefault();
      void commitPendingNewRow();
    } else if (ev.key === "Escape") {
      ev.preventDefault();
      cancelPendingNewRow();
    } else if (ev.key === "Tab") {
      ev.preventDefault();
      movePendingNewRowCol(ev.shiftKey ? -1 : 1);
    }
  }

  function handlePendingNewRowBlur(): void {
    if (pendingNewRowComposing || pendingNewRowBusy) return;
    setTimeout(() => {
      if (!pendingNewRow || pendingNewRowBusy) return;
      const activeEl = typeof document !== "undefined" ? document.activeElement : null;
      if (activeEl && pendingNewRowEl?.contains(activeEl)) {
        return;
      }
      if (!storeActivePendingCellDraft()) return;
      if (!pendingNewRow) return;
      const entered = hasPendingUserInput(pendingNewRow.values);
      const missing = getMissingRequiredFields(pendingNewRow.values);
      if (!entered) {
        pendingNewRow = null;
        pendingNewRowDraft = "";
        return;
      }
      if (missing.length === 0) {
        void commitPendingNewRow();
        return;
      }
      pendingNewRow = { ...pendingNewRow, editingFieldUid: null };
    }, 0);
  }

  // Inline Quick-Add Row creation (Excel / Feishu style)
  async function commitQuickAddRow(advanceToNextCol = false): Promise<void> {
    if (!onCreateRecord || !canWrite || busy || localBusy || quickAddBusy) return;
    const values: Record<string, unknown> = {};
    for (const f of visibleFields) {
      if (!isFieldEditableForNewRow(f)) continue;
      if (f.field_type === "checkbox") {
        if (quickAddBoolDraft[f.field_uid] !== undefined) {
          values[f.field_uid] = Boolean(quickAddBoolDraft[f.field_uid]);
        }
        continue;
      }
      const raw = (quickAddDraft[f.field_uid] ?? "").trim();
      if (raw === "") continue;
      const parsed = parseValueForField(raw, f);
      if (!parsed.ok) {
        noticeMsg = ft(parsed.reasonKey);
        return;
      }
      values[f.field_uid] = parsed.value;
    }

    const missing = getMissingRequiredFields(values);
    if (missing.length > 0) {
      const visibleMissing = missing.find((m) => visibleFieldIndexByUid.has(m.field_uid));
      if (visibleMissing) {
        noticeMsg = ft("tables.field.required_named", { field: visibleMissing.name });
        focusQuickAddField(visibleMissing.field_uid);
        return;
      }
      if (onOpenNewRecordForm) {
        quickAddDraft = {};
        quickAddBoolDraft = {};
        await onOpenNewRecordForm(values);
        return;
      }
      noticeMsg = ft("tables.field.required_named", { field: missing[0]!.name });
      return;
    }

    if (Object.keys(values).length === 0) return;

    quickAddBusy = true;
    noticeMsg = null;
    try {
      const created = await onCreateRecord(values);
      if (!created) return;
      quickAddDraft = {};
      quickAddBoolDraft = {};
      await tick();
      if (advanceToNextCol && firstEditableFieldUid) {
        const firstIdx = visibleFields.findIndex((f) => f.field_uid === firstEditableFieldUid);
        const nextField = visibleFields
          .slice(firstIdx + 1)
          .find((f) => isFieldEditableForNewRow(f));
        if (nextField) {
          selectSingleCell(created.record_uid, nextField.field_uid);
          if (nextField.field_type !== "checkbox") {
            await startEditing(created.record_uid, nextField.field_uid);
          }
          return;
        }
      }
      quickAddInputEl?.focus();
    } finally {
      quickAddBusy = false;
    }
  }

  async function handleAddRowAndEdit(): Promise<void> {
    if (!onCreateRecord || !canWrite || busy || localBusy || pendingNewRowBusy) return;
    if (pendingNewRow) {
      await commitPendingNewRow();
      return;
    }
    if (hasQuickAddDraftInput()) {
      await commitQuickAddRow(false);
      return;
    }
    const missingRequired = getMissingRequiredFields({});
    if (missingRequired.length > 0) {
      const hasHiddenRequired = missingRequired.some(
        (f) => !visibleFieldIndexByUid.has(f.field_uid),
      );
      if (hasHiddenRequired && onOpenNewRecordForm) {
        await onOpenNewRecordForm({});
        return;
      }
      const targetField =
        missingRequired.find((f) => visibleFieldIndexByUid.has(f.field_uid)) ??
        missingRequired[0]!;
      noticeMsg = null;
      pendingNewRow = {
        values: buildDefaultNewRowValues(),
        editingFieldUid: null,
      };
      await tick();
      pendingNewRowEl?.scrollIntoView({ block: "nearest" });
      await openPendingNewRowCell(targetField.field_uid);
      return;
    }
    noticeMsg = null;
    const created = await onCreateRecord({});
    await tick();
    if (created && firstEditableFieldUid) {
      selectSingleCell(created.record_uid, firstEditableFieldUid);
      const rIdx = visibleRecordIndexByUid.get(created.record_uid);
      const cIdx = visibleFieldIndexByUid.get(firstEditableFieldUid);
      if (rIdx !== undefined && cIdx !== undefined) {
        scrollToCell(rIdx, cIdx);
      }
      await startEditing(created.record_uid, firstEditableFieldUid);
    }
  }

  function handleClearQuickAddDraft(): void {
    quickAddDraft = {};
    quickAddBoolDraft = {};
    noticeMsg = null;
  }

  function handleQuickAddKeyDown(ev: KeyboardEvent, fieldUid: string): void {
    if (ev.isComposing || quickAddComposing || ev.key === "Process" || ev.keyCode === 229) return;
    if (ev.key === "Enter" && !ev.shiftKey) {
      ev.preventDefault();
      void commitQuickAddRow(false);
    } else if (ev.key === "Tab" && !ev.shiftKey && fieldUid === firstEditableFieldUid) {
      const hasVal = (quickAddDraft[fieldUid] ?? "").trim().length > 0;
      if (hasVal) {
        ev.preventDefault();
        void commitQuickAddRow(true);
      }
    } else if (ev.key === "Escape") {
      quickAddDraft = {};
      quickAddBoolDraft = {};
      (ev.currentTarget as HTMLElement).blur();
    }
  }

  // Quick Add Column inline popover state
  let quickAddColOpen = $state(false);
  let quickColName = $state("");
  let quickColType = $state("text");

  $effect(() => {
    if (quickAddColOpen) {
      void tick().then(() => quickColInputEl?.focus());
    }
  });

  async function handleQuickAddColSubmit(ev: SubmitEvent, close: () => void): Promise<void> {
    ev.preventDefault();
    const trimmed = quickColName.trim();
    if (!trimmed || !onAddField || busy) return;
    let config: Record<string, unknown> | undefined;
    const isEn = typeof document !== "undefined" && document.documentElement.lang.toLowerCase().startsWith("en");
    if (quickColType === "status") {
      config = {
        options: isEn
          ? [
              { id: "", label: "To Do", color: "#64748b", order: 0 },
              { id: "", label: "In Progress", color: "#2563eb", order: 1 },
              { id: "", label: "Done", color: "#16a34a", order: 2 },
            ]
          : [
              { id: "", label: "待开始", color: "#64748b", order: 0 },
              { id: "", label: "进行中", color: "#2563eb", order: 1 },
              { id: "", label: "已完成", color: "#16a34a", order: 2 },
            ],
      };
    } else if (quickColType === "single_select") {
      config = {
        options: isEn
          ? [
              { id: "", label: "Option 1", color: "#2563eb", order: 0 },
              { id: "", label: "Option 2", color: "#7c3aed", order: 1 },
              { id: "", label: "Option 3", color: "#16a34a", order: 2 },
            ]
          : [
              { id: "", label: "选项 1", color: "#2563eb", order: 0 },
              { id: "", label: "选项 2", color: "#7c3aed", order: 1 },
              { id: "", label: "选项 3", color: "#16a34a", order: 2 },
            ],
      };
    }
    await onAddField(trimmed, quickColType, config);
    quickColName = "";
    quickColType = "text";
    close();
  }

  // Exported control helpers for parent Row 2 "Tools" menu
  export function toggleFindPanel(): void {
    findPanelOpen = !findPanelOpen;
  }
  export function toggleColumnsMenu(): void {
    columnsMenuOpen = !columnsMenuOpen;
    if (columnsMenuOpen) condPanelOpen = false;
  }
  export function toggleCondPanel(): void {
    condPanelOpen = !condPanelOpen;
    if (condPanelOpen) columnsMenuOpen = false;
  }
  export function triggerFullscreen(): void {
    toggleFullscreen();
  }
  export function toggleSummaryFooter(): void {
    summaryFooterPref = effectiveSummaryVisible ? "hide" : "show";
  }
  export function focusQuickAdd(): void {
    if (quickAddInputEl) {
      quickAddInputEl.focus();
      return;
    }
    const fallback = quickAddRowEl?.querySelector<HTMLElement>(
      'input:not(:disabled), select:not(:disabled)',
    );
    fallback?.focus();
  }
  export function createAndEditRow(): void {
    void handleAddRowAndEdit();
  }
  export function triggerUndo(): void {
    void handleUndo();
  }
  export function triggerRedo(): void {
    void handleRedo();
  }
  export function triggerCopy(): void {
    void handleCopy(false);
  }
  export function triggerCut(): void {
    void handleCopy(true);
  }
  export function triggerPaste(): void {
    void openPasteFromClipboard();
  }
  export function triggerClear(): void {
    void handleBatchClear();
  }
  export function setFrozenColumnCount(n: number): void {
    frozenCount = n;
    emitLayout();
  }
  export function setGridRowHeight(h: number): void {
    rowHeight = h;
    emitLayout();
  }
  export function toggleGridWrap(): void {
    wrapText = !wrapText;
    emitLayout();
  }
  export function triggerAddRow(): void {
    void handleAddRowAndEdit();
  }

  $effect(() => {
    onControlsStateChange?.({
      canUndo: undoStack.length > 0,
      canRedo: redoStack.length > 0,
      frozenCount: clampedFrozenCount,
      maxFreezeCount: Math.min(5, visibleFields.length),
      rowHeight,
      wrapText,
      fullscreen,
      findPanelOpen,
      columnsMenuOpen,
      condPanelOpen,
      summaryFooterVisible: effectiveSummaryVisible,
      selectedCellCount,
      selectedRowCount: selectedDistinctRowUids.length,
      hiddenRowCount: hiddenRowUids.length,
    });
  });

  onMount(() => {
    measureViewport();
    if (typeof ResizeObserver !== "undefined" && viewportEl) {
      resizeObserver = new ResizeObserver(() => measureViewport());
      resizeObserver.observe(viewportEl);
    }
    window.addEventListener("pointermove", onGlobalPointerMove);
    window.addEventListener("pointerup", onGlobalPointerUp);
    window.addEventListener("pointercancel", onGlobalPointerUp);
  });

  onDestroy(() => {
    resizeObserver?.disconnect();
    window.removeEventListener("pointermove", onGlobalPointerMove);
    window.removeEventListener("pointerup", onGlobalPointerUp);
    window.removeEventListener("pointercancel", onGlobalPointerUp);
    window.removeEventListener("pointerdown", onContextMenuWindowPointerDown, true);
    window.removeEventListener("click", onContextMenuWindowClick, true);
    window.removeEventListener("keydown", onContextMenuWindowKeyDown, true);
  });
</script>

{#snippet renderColHeaderContent(field: GridFieldDef)}
  {#if renamingHeaderFieldUid === field.field_uid}
    <input
      class="nk-input nk-grid-col-rename-inline"
      type="text"
      maxlength="120"
      aria-label={ft("tables.field.rename_col_aria", { name: field.name })}
      data-testid={`grid-col-header-rename-input-${field.field_uid}`}
      bind:this={renamingHeaderInputEl}
      bind:value={renamingHeaderDraft}
      onpointerdown={(ev) => ev.stopPropagation()}
      onmousedown={(ev) => ev.stopPropagation()}
      onclick={(ev) => ev.stopPropagation()}
      ondblclick={(ev) => ev.stopPropagation()}
      oncompositionstart={() => (renamingHeaderComposing = true)}
      oncompositionend={() => (renamingHeaderComposing = false)}
      onkeydown={(ev) => handleHeaderRenameKeyDown(ev, field)}
      onblur={() => {
        if (!renamingHeaderComposing) void commitHeaderRename(field);
      }}
    />
  {:else}
    <span
      class={`nk-grid-col-title ${field.is_required ? "is-required" : ""}`}
      title={field.description || field.name}
    >
      {field.name}
    </span>
    {#if isCellReadonly("", field) && canWrite}
      <span class="nk-grid-ro-tag">{ft("tables.grid.readonly_badge")}</span>
    {/if}
    {#if (canWrite && onRenameField) || (canWrite && onDeleteField && !field.is_primary)}
      <span class="nk-grid-col-header-actions">
        {#if canWrite && onRenameField}
          <button
            type="button"
            class="nk-grid-col-rename-btn"
            draggable={false}
            aria-label={ft("tables.field.rename_col_aria", { name: field.name })}
            title={ft("tables.field.rename_col_aria", { name: field.name })}
            data-testid={`grid-col-header-rename-btn-${field.field_uid}`}
            ondragstart={preventResizerDrag}
            onpointerdown={(ev) => ev.stopPropagation()}
            onclick={(ev) => {
              ev.stopPropagation();
              void startHeaderRename(field);
            }}
          >
            <Icon name="edit" size={12} />
          </button>
        {/if}
        {#if canWrite && onDeleteField && !field.is_primary}
          <button
            type="button"
            class="nk-grid-col-delete-btn"
            draggable={false}
            aria-label={ft("tables.field.delete_col_aria", { name: field.name })}
            title={ft("tables.field.delete_col_aria", { name: field.name })}
            data-testid={`grid-col-header-delete-btn-${field.field_uid}`}
            ondragstart={preventResizerDrag}
            onpointerdown={(ev) => ev.stopPropagation()}
            onclick={(ev) => {
              ev.stopPropagation();
              void handleDeleteColumn(field);
            }}
          >
            <Icon name="trash" size={12} />
          </button>
        {/if}
      </span>
    {/if}
  {/if}
{/snippet}

{#snippet renderPendingNewRowCell(field: GridFieldDef)}
  {@const isEditingPending = pendingNewRow?.editingFieldUid === field.field_uid}
  {@const cellVal = pendingNewRow?.values[field.field_uid]}
  {#if !isFieldEditableForNewRow(field)}
    <span class="nk-grid-qa-ro">—</span>
  {:else if field.field_type === "checkbox"}
    <label class="nk-grid-checkbox-wrap" onpointerdown={(ev) => ev.stopPropagation()}>
      <input
        type="checkbox"
        class="nk-grid-checkbox"
        aria-label={field.name}
        checked={cellVal === true}
        disabled={busy || localBusy || pendingNewRowBusy}
        onchange={(ev) => {
          if (!pendingNewRow) return;
          pendingNewRow = {
            ...pendingNewRow,
            values: { ...pendingNewRow.values, [field.field_uid]: ev.currentTarget.checked },
          };
        }}
      />
    </label>
  {:else if isEditingPending}
    {#if (field.field_type === "status" || field.field_type === "single_select") && getSelectOptions(field).length > 0}
      <select
        class="nk-grid-cell-editor nk-grid-cell-select"
        data-grid-cell-editor="true"
        data-testid={`grid-pending-editor-${field.field_uid}`}
        aria-label={ft("tables.grid.edit_cell_label", { field: field.name })}
        bind:this={pendingNewRowSelectEl}
        value={pendingNewRowDraft}
        onpointerdown={(ev) => ev.stopPropagation()}
        onmousedown={(ev) => ev.stopPropagation()}
        onclick={(ev) => ev.stopPropagation()}
        ondblclick={(ev) => ev.stopPropagation()}
        onchange={(ev) => {
          pendingNewRowDraft = ev.currentTarget.value;
          storeActivePendingCellDraft();
        }}
        onkeydown={handlePendingNewRowKeyDown}
        onblur={handlePendingNewRowBlur}
      >
        <option value="">{ft("tables.select.none")}</option>
        {#each getSelectOptions(field) as opt (opt.id)}
          <option value={opt.id}>{opt.label}</option>
        {/each}
      </select>
    {:else if isSingleRefField(field) && getRefCandidates(field).length > 0}
      <select
        class="nk-grid-cell-editor nk-grid-cell-select"
        data-grid-cell-editor="true"
        data-testid={`grid-pending-editor-${field.field_uid}`}
        aria-label={ft("tables.grid.edit_cell_label", { field: field.name })}
        bind:this={pendingNewRowSelectEl}
        value={pendingNewRowDraft}
        onpointerdown={(ev) => ev.stopPropagation()}
        onmousedown={(ev) => ev.stopPropagation()}
        onclick={(ev) => ev.stopPropagation()}
        ondblclick={(ev) => ev.stopPropagation()}
        onchange={(ev) => {
          pendingNewRowDraft = ev.currentTarget.value;
          storeActivePendingCellDraft();
        }}
        onkeydown={handlePendingNewRowKeyDown}
        onblur={handlePendingNewRowBlur}
      >
        <option value="">{ft("tables.ref.none")}</option>
        {#each getRefCandidates(field) as cand (cand.uid)}
          <option value={cand.uid}>{cand.label}</option>
        {/each}
      </select>
    {:else if field.field_type === "date"}
      <input
        class="nk-grid-cell-editor"
        type="date"
        data-grid-cell-editor="true"
        data-testid={`grid-pending-editor-${field.field_uid}`}
        aria-label={ft("tables.grid.edit_cell_label", { field: field.name })}
        bind:this={pendingNewRowInputEl}
        bind:value={pendingNewRowDraft}
        onpointerdown={(ev) => ev.stopPropagation()}
        onmousedown={(ev) => ev.stopPropagation()}
        onclick={(ev) => ev.stopPropagation()}
        ondblclick={(ev) => ev.stopPropagation()}
        onchange={() => storeActivePendingCellDraft()}
        onkeydown={handlePendingNewRowKeyDown}
        onblur={handlePendingNewRowBlur}
      />
    {:else}
      <input
        class="nk-grid-cell-editor"
        type="text"
        data-grid-cell-editor="true"
        data-testid={`grid-pending-editor-${field.field_uid}`}
        aria-label={ft("tables.grid.edit_cell_label", { field: field.name })}
        placeholder={field.is_required
          ? ft("tables.grid.quick_add_required_placeholder", { field: field.name })
          : field.name}
        bind:this={pendingNewRowInputEl}
        bind:value={pendingNewRowDraft}
        onpointerdown={(ev) => ev.stopPropagation()}
        onmousedown={(ev) => ev.stopPropagation()}
        onclick={(ev) => ev.stopPropagation()}
        ondblclick={(ev) => ev.stopPropagation()}
        oncompositionstart={() => (pendingNewRowComposing = true)}
        oncompositionend={() => (pendingNewRowComposing = false)}
        onkeydown={handlePendingNewRowKeyDown}
        onblur={handlePendingNewRowBlur}
      />
    {/if}
  {:else if cellVal !== undefined && cellVal !== null && cellVal !== ""}
    <span class="nk-grid-cell-text">{formatCellDisplay(cellVal, field)}</span>
  {:else}
    <span class="nk-grid-pending-placeholder">
      {field.is_required
        ? ft("tables.grid.quick_add_required_placeholder", { field: field.name })
        : field.name}
    </span>
  {/if}
{/snippet}

{#snippet renderQuickAddCell(field: GridFieldDef)}
  {#if !isFieldEditableForNewRow(field)}
    <span class="nk-grid-qa-ro">—</span>
  {:else if field.field_type === "checkbox"}
    <label class="nk-grid-checkbox-wrap">
      <input
        type="checkbox"
        class="nk-grid-checkbox"
        aria-label={field.name}
        data-quick-add-field={field.field_uid}
        checked={Boolean(quickAddBoolDraft[field.field_uid])}
        disabled={busy || localBusy || quickAddBusy}
        onchange={(ev) => {
          quickAddBoolDraft = { ...quickAddBoolDraft, [field.field_uid]: ev.currentTarget.checked };
        }}
      />
    </label>
  {:else if (field.field_type === "status" || field.field_type === "single_select") && getSelectOptions(field).length > 0}
    <select
      class="nk-grid-qa-select"
      aria-label={field.name}
      data-quick-add-field={field.field_uid}
      data-testid={`grid-quick-add-field-${field.field_uid}`}
      disabled={busy || localBusy || quickAddBusy}
      value={quickAddDraft[field.field_uid] ?? ""}
      onchange={(ev) => {
        quickAddDraft = { ...quickAddDraft, [field.field_uid]: ev.currentTarget.value };
      }}
      onkeydown={(ev) => handleQuickAddKeyDown(ev, field.field_uid)}
    >
      <option value="">{ft("tables.grid.quick_add_select_placeholder")}</option>
      {#each getSelectOptions(field) as opt (opt.id)}
        <option value={opt.id}>{opt.label}</option>
      {/each}
    </select>
  {:else if isSingleRefField(field) && getRefCandidates(field).length > 0}
    <select
      class="nk-grid-qa-select"
      aria-label={field.name}
      data-quick-add-field={field.field_uid}
      data-testid={`grid-quick-add-field-${field.field_uid}`}
      disabled={busy || localBusy || quickAddBusy}
      value={quickAddDraft[field.field_uid] ?? ""}
      onchange={(ev) => {
        quickAddDraft = { ...quickAddDraft, [field.field_uid]: ev.currentTarget.value };
      }}
      onkeydown={(ev) => handleQuickAddKeyDown(ev, field.field_uid)}
    >
      <option value="">{ft("tables.grid.quick_add_select_placeholder")}</option>
      {#each getRefCandidates(field) as cand (cand.uid)}
        <option value={cand.uid}>{cand.label}</option>
      {/each}
    </select>
  {:else if field.field_type === "date"}
    <input
      class="nk-grid-qa-input"
      type="date"
      aria-label={field.name}
      data-quick-add-field={field.field_uid}
      data-testid={`grid-quick-add-field-${field.field_uid}`}
      disabled={busy || localBusy || quickAddBusy}
      value={quickAddDraft[field.field_uid] ?? ""}
      oninput={(ev) => {
        quickAddDraft = { ...quickAddDraft, [field.field_uid]: ev.currentTarget.value };
      }}
      onkeydown={(ev) => handleQuickAddKeyDown(ev, field.field_uid)}
    />
  {:else if field.field_uid === firstEditableFieldUid}
    <input
      class="nk-grid-qa-input is-primary"
      type="text"
      aria-label={field.name}
      placeholder={ft("tables.grid.quick_add_placeholder")}
      data-quick-add-field={field.field_uid}
      data-testid="grid-quick-add-input"
      disabled={busy || localBusy || quickAddBusy}
      bind:this={quickAddInputEl}
      value={quickAddDraft[field.field_uid] ?? ""}
      oncompositionstart={() => (quickAddComposing = true)}
      oncompositionend={() => (quickAddComposing = false)}
      oninput={(ev) => {
        quickAddDraft = { ...quickAddDraft, [field.field_uid]: ev.currentTarget.value };
      }}
      onkeydown={(ev) => handleQuickAddKeyDown(ev, field.field_uid)}
    />
  {:else}
    <input
      class="nk-grid-qa-input"
      type="text"
      aria-label={field.name}
      placeholder={field.is_required
        ? ft("tables.grid.quick_add_required_placeholder", { field: field.name })
        : field.name}
      data-quick-add-field={field.field_uid}
      data-testid={`grid-quick-add-field-${field.field_uid}`}
      disabled={busy || localBusy || quickAddBusy}
      value={quickAddDraft[field.field_uid] ?? ""}
      oncompositionstart={() => (quickAddComposing = true)}
      oncompositionend={() => (quickAddComposing = false)}
      oninput={(ev) => {
        quickAddDraft = { ...quickAddDraft, [field.field_uid]: ev.currentTarget.value };
      }}
      onkeydown={(ev) => handleQuickAddKeyDown(ev, field.field_uid)}
    />
  {/if}
{/snippet}

{#snippet renderCellBody(
  rec: GridRecordItem,
  field: GridFieldDef,
  isEditing: boolean,
  isReadonly: boolean,
)}
  {@const cellVal = rec.values[field.field_uid]}
  {@const cellMeta = rec.computed_meta?.[field.field_uid]}
  {@const computedStatus = getComputedStatus(cellVal, cellMeta)}
  {@const cellRedacted = computedStatus === "redacted" || isRedactedValue(cellVal)}
  {@const cellErr = cellRedacted ? null : getComputedError(cellVal, cellMeta)}
  {@const showLastValid =
    !cellRedacted && computedStatus === "error" && hasLastValidValue(cellMeta)}
  {#if isEditing}
    {#if (field.field_type === "status" || field.field_type === "single_select") && getSelectOptions(field).length > 0}
      <select
        class="nk-grid-cell-editor nk-grid-cell-select"
        data-grid-cell-editor="true"
        data-testid={`grid-editor-${rec.record_uid}-${field.field_uid}`}
        aria-label={ft("tables.grid.edit_cell_label", { field: field.name })}
        bind:this={editorSelectEl}
        value={editDraft}
        onpointerdown={(ev) => ev.stopPropagation()}
        onmousedown={(ev) => ev.stopPropagation()}
        onclick={(ev) => ev.stopPropagation()}
        ondblclick={(ev) => ev.stopPropagation()}
        onchange={(ev) => {
          editDraft = ev.currentTarget.value;
          void commitActiveEdit();
        }}
        onkeydown={handleEditorKeyDown}
        onblur={() => void commitActiveEdit()}
      >
        <option value="">{ft("tables.select.none")}</option>
        {#each getSelectOptions(field) as opt (opt.id)}
          <option value={opt.id}>{opt.label}</option>
        {/each}
      </select>
    {:else if isSingleRefField(field) && getRefCandidates(field).length > 0}
      {@const refCands = getRefCandidates(field)}
      <select
        class="nk-grid-cell-editor nk-grid-cell-select"
        data-grid-cell-editor="true"
        data-testid={`grid-editor-${rec.record_uid}-${field.field_uid}`}
        aria-label={ft("tables.grid.edit_cell_label", { field: field.name })}
        bind:this={editorSelectEl}
        value={editDraft}
        onpointerdown={(ev) => ev.stopPropagation()}
        onmousedown={(ev) => ev.stopPropagation()}
        onclick={(ev) => ev.stopPropagation()}
        ondblclick={(ev) => ev.stopPropagation()}
        onchange={(ev) => {
          editDraft = ev.currentTarget.value;
          void commitActiveEdit();
        }}
        onkeydown={handleEditorKeyDown}
        onblur={() => void commitActiveEdit()}
      >
        <option value="">{ft("tables.ref.none")}</option>
        {#if editDraft && !refCands.some((c) => c.uid === editDraft)}
          <option value={editDraft}>{editDraft}</option>
        {/if}
        {#each refCands as cand (cand.uid)}
          <option value={cand.uid}>{cand.label}</option>
        {/each}
      </select>
    {:else if field.field_type === "date"}
      <input
        class="nk-grid-cell-editor"
        type="date"
        data-grid-cell-editor="true"
        data-testid={`grid-editor-${rec.record_uid}-${field.field_uid}`}
        aria-label={ft("tables.grid.edit_cell_label", { field: field.name })}
        bind:this={editorInputEl}
        bind:value={editDraft}
        onpointerdown={(ev) => ev.stopPropagation()}
        onmousedown={(ev) => ev.stopPropagation()}
        onclick={(ev) => ev.stopPropagation()}
        ondblclick={(ev) => ev.stopPropagation()}
        onchange={() => void commitActiveEdit()}
        onkeydown={handleEditorKeyDown}
        onblur={() => void commitActiveEdit()}
      />
    {:else}
      <input
        class="nk-grid-cell-editor"
        type="text"
        data-grid-cell-editor="true"
        data-testid={`grid-editor-${rec.record_uid}-${field.field_uid}`}
        aria-label={ft("tables.grid.edit_cell_label", { field: field.name })}
        bind:this={editorInputEl}
        bind:value={editDraft}
        onpointerdown={(ev) => ev.stopPropagation()}
        onmousedown={(ev) => ev.stopPropagation()}
        onclick={(ev) => ev.stopPropagation()}
        ondblclick={(ev) => ev.stopPropagation()}
        oncompositionstart={() => (isComposing = true)}
        oncompositionend={() => (isComposing = false)}
        onkeydown={handleEditorKeyDown}
        onblur={() => {
          if (!isComposing) void commitActiveEdit();
        }}
      />
    {/if}
  {:else if cellRedacted}
    <span class="nk-grid-cell-badge nk-grid-cell-redacted" data-redacted="true">
      {ft("tables.sensitive.redacted")}
    </span>
  {:else if cellErr}
    <span class="nk-grid-cell-computed">
      <span
        class="nk-grid-cell-badge nk-grid-cell-error"
        data-derived-error={cellErr.code}
        title={cellErr.message ?? cellErr.code}
      >
        {formatDerivedErrorLabel(ft, cellErr)}
      </span>
      {#if showLastValid && cellMeta}
        {@const lvText = formatDerivedCellValue(cellMeta.last_valid_value, ft)}
        {@const lvTime = formatComputedTimestamp(cellMeta.last_valid_at_ms, locale)}
        <span
          class="nk-grid-cell-badge nk-grid-cell-last-valid"
          data-testid={`computed-last-valid-${rec.record_uid}-${field.field_uid}`}
          title={lvTime
            ? ft("tables.computed.last_valid_title_at", { value: lvText, time: lvTime })
            : ft("tables.computed.last_valid_title", { value: lvText })}
        >
          {ft("tables.computed.last_valid_chip", { value: lvText })}
        </span>
      {/if}
    </span>
  {:else if computedStatus === "stale"}
    <span class="nk-grid-cell-computed">
      <span class="nk-grid-cell-text">
        {formatCellDisplay(cellVal, field)}
      </span>
      <span
        class="nk-grid-cell-badge nk-grid-cell-stale"
        data-computed-status="stale"
        data-testid={`computed-stale-${rec.record_uid}-${field.field_uid}`}
        title={cellMeta
          ? ft("tables.computed.stale_title", { seq: cellMeta.recalc_seq })
          : ft("tables.computed.stale")}
      >
        {ft("tables.computed.stale")}
      </span>
    </span>
  {:else if field.field_type === "checkbox"}
    <label
      class="nk-grid-checkbox-wrap"
      onpointerdown={(ev) => ev.stopPropagation()}
    >
      <input
        type="checkbox"
        class="nk-grid-checkbox"
        aria-label={field.name}
        checked={cellVal === true || cellVal === "true" || cellVal === 1}
        disabled={isReadonly || busy || localBusy}
        onchange={(ev) =>
          void applySingleCellChange(rec.record_uid, field.field_uid, ev.currentTarget.checked)}
      />
    </label>
  {:else if (field.field_type === "status" || field.field_type === "single_select") && findSelectOption(field, cellVal)}
    {@const matchedOpt = findSelectOption(field, cellVal)!}
    <span
      class="nk-grid-status-pill"
      style={`--nk-pill-dot: ${matchedOpt.color || "var(--nk-accent)"};`}
    >
      <span class="nk-grid-status-dot" aria-hidden="true"></span>
      <span>{matchedOpt.label}</span>
    </span>
  {:else}
    <span class="nk-grid-cell-text">
      {formatCellDisplay(cellVal, field)}
    </span>
  {/if}
{/snippet}

<div
  class={`nk-grid-shell ${fullscreen ? "is-fullscreen" : ""} ${hideToolbar ? "is-frameless" : ""}`}
  data-testid="virtual-table-grid"
  data-rendered-rows={renderedRows.length}
  data-rendered-cells={renderedCellCount}
  data-total-rows={visibleRecords.length}
  data-cached-pages={cachedPageCount}
  data-max-cached-pages={MAX_CACHED_PAGES}
  data-fullscreen={fullscreen ? "true" : "false"}
>
  {#if !hideToolbar}
  <!-- Full Grid Toolbar (standalone / fullscreen fallback) -->
  <div class="nk-grid-toolbar" role="toolbar" aria-label={ft("tables.grid.aria_label")}>
    <div class="nk-row" style="gap: 0.35rem;">
      {#if canWrite && onCreateRecord}
        <button
          type="button"
          class="nk-button nk-button-primary nk-grid-btn"
          disabled={busy || localBusy || pendingNewRowBusy}
          data-testid="grid-add-row-btn"
          onclick={() => void handleAddRowAndEdit()}
        >
          {ft("tables.grid.add_row")}
        </button>
      {/if}
      {#if onOpenRecordDetail}
        <button
          type="button"
          class="nk-button nk-grid-btn"
          disabled={!activeDetailRecordUid}
          data-testid="grid-open-detail-btn"
          onclick={handleOpenActiveDetail}
        >
          {ft("tables.detail.open_btn")}
        </button>
      {/if}
      {#if canWrite}
        <button
          type="button"
          class="nk-button nk-grid-btn"
          disabled={busy || localBusy || undoStack.length === 0}
          data-testid="grid-undo-btn"
          onclick={() => void handleUndo()}
        >
          {ft("tables.grid.undo")}
        </button>
        <button
          type="button"
          class="nk-button nk-grid-btn"
          disabled={busy || localBusy || redoStack.length === 0}
          data-testid="grid-redo-btn"
          onclick={() => void handleRedo()}
        >
          {ft("tables.grid.redo")}
        </button>
      {/if}
      <button
        type="button"
        class="nk-button nk-grid-btn"
        disabled={selectedCellCount === 0}
        data-testid="grid-copy-btn"
        onclick={() => void handleCopy(false)}
      >
        {ft("tables.grid.copy")}
      </button>
      {#if canWrite}
        <button
          type="button"
          class="nk-button nk-grid-btn"
          disabled={busy || localBusy || selectedCellCount === 0}
          data-testid="grid-cut-btn"
          onclick={() => void handleCopy(true)}
        >
          {ft("tables.grid.cut")}
        </button>
        <button
          type="button"
          class="nk-button nk-grid-btn"
          disabled={busy || localBusy}
          data-testid="grid-paste-btn"
          onclick={() => void openPasteFromClipboard()}
        >
          {ft("tables.grid.paste")}
        </button>
        <button
          type="button"
          class="nk-button nk-grid-btn"
          disabled={busy || localBusy || selectedCellCount === 0}
          data-testid="grid-clear-btn"
          onclick={() => void handleBatchClear()}
        >
          {ft("tables.grid.clear")}
        </button>
      {/if}
      <button
        type="button"
        class="nk-button nk-grid-btn"
        aria-pressed={findPanelOpen}
        data-testid="grid-find-btn"
        onclick={() => (findPanelOpen = !findPanelOpen)}
      >
        {ft("tables.grid.find_replace")}
      </button>
    </div>

    <div class="nk-row" style="gap: 0.35rem;">
      {#if canWrite && selectedDistinctRowUids.length > 0}
        <button
          type="button"
          class="nk-button nk-grid-btn"
          disabled={busy || localBusy}
          data-testid="grid-duplicate-rows-btn"
          onclick={() => void handleDuplicateSelectedRows()}
        >
          {ft("tables.grid.duplicate_rows")}
        </button>
        <button
          type="button"
          class="nk-button nk-button-danger nk-grid-btn"
          disabled={busy || localBusy}
          data-testid="grid-delete-rows-btn"
          onclick={() => void handleDeleteSelectedRows()}
        >
          {ft("tables.grid.delete_rows")}
        </button>
      {/if}
      {#if selectedDistinctRowUids.length > 0}
        <button
          type="button"
          class="nk-button nk-grid-btn"
          data-testid="grid-hide-rows-btn"
          onclick={handleHideSelectedRows}
        >
          {ft("tables.grid.hide_rows")}
        </button>
      {/if}
      {#if hiddenRowUids.length > 0}
        <button
          type="button"
          class="nk-button nk-grid-btn"
          data-testid="grid-unhide-rows-btn"
          onclick={handleUnhideAllRows}
        >
          {ft("tables.grid.unhide_rows", { count: hiddenRowUids.length })}
        </button>
      {/if}

      <button
        type="button"
        class="nk-button nk-grid-btn"
        aria-pressed={columnsMenuOpen}
        data-testid="grid-columns-menu-btn"
        onclick={() => {
          columnsMenuOpen = !columnsMenuOpen;
          if (columnsMenuOpen) condPanelOpen = false;
        }}
      >
        {ft("tables.grid.columns_menu")}
      </button>

      <select
        class="nk-input nk-grid-select"
        aria-label={ft("tables.grid.col_freeze_label")}
        data-testid="grid-freeze-select"
        value={String(clampedFrozenCount)}
        onchange={(ev) => {
          frozenCount = Number((ev.currentTarget as HTMLSelectElement).value);
          emitLayout();
        }}
      >
        <option value="0">{ft("tables.grid.col_freeze_none")}</option>
        {#each [1, 2, 3, 4, 5] as n (n)}
          {#if n <= visibleFields.length}
            <option value={String(n)}>{ft("tables.grid.col_freeze_count", { count: n })}</option>
          {/if}
        {/each}
      </select>

      <select
        class="nk-input nk-grid-select"
        aria-label={ft("tables.grid.row_height_label")}
        data-testid="grid-row-height-select"
        value={String(rowHeight)}
        onchange={(ev) => {
          rowHeight = Number((ev.currentTarget as HTMLSelectElement).value);
          emitLayout();
        }}
      >
        <option value="32">{ft("tables.grid.row_height_compact")}</option>
        <option value="42">{ft("tables.grid.row_height_normal")}</option>
        <option value="64">{ft("tables.grid.row_height_tall")}</option>
      </select>

      <button
        type="button"
        class="nk-button nk-grid-btn"
        aria-pressed={wrapText}
        data-testid="grid-wrap-toggle-btn"
        onclick={() => {
          wrapText = !wrapText;
          emitLayout();
        }}
      >
        {wrapText ? ft("tables.grid.wrap_on") : ft("tables.grid.wrap_off")}
      </button>

      <button
        type="button"
        class="nk-button nk-grid-btn"
        aria-pressed={condPanelOpen}
        data-testid="grid-cond-format-btn"
        onclick={() => {
          condPanelOpen = !condPanelOpen;
          if (condPanelOpen) columnsMenuOpen = false;
        }}
      >
        {ft("tables.grid.cond_format")}
      </button>

      <button
        type="button"
        class="nk-button nk-grid-btn"
        aria-pressed={fullscreen}
        data-testid="grid-fullscreen-btn"
        onclick={toggleFullscreen}
      >
        {fullscreen ? ft("tables.grid.fullscreen_exit") : ft("tables.grid.fullscreen_enter")}
      </button>
    </div>
  </div>
  {/if}

  {#if noticeMsg}
    <div class="nk-grid-notice" role="status" data-testid="grid-notice">
      <span>{noticeMsg}</span>
      <button
        type="button"
        class="nk-button nk-grid-btn"
        onclick={() => (noticeMsg = null)}
      >
        {ft("tables.grid.close")}
      </button>
    </div>
  {/if}

  <!-- Find & Replace Bar (T066) -->
  {#if findPanelOpen}
    <div class="nk-grid-panel" data-testid="grid-find-panel">
      <div class="nk-row" style="gap: 0.4rem;">
        <input
          class="nk-input nk-grid-compact-input"
          type="text"
          aria-label={ft("tables.grid.find_placeholder")}
          placeholder={ft("tables.grid.find_placeholder")}
          data-testid="grid-find-input"
          bind:value={findQuery}
        />
        {#if canWrite}
          <input
            class="nk-input nk-grid-compact-input"
            type="text"
            aria-label={ft("tables.grid.replace_placeholder")}
            placeholder={ft("tables.grid.replace_placeholder")}
            data-testid="grid-replace-input"
            bind:value={replaceText}
          />
        {/if}
        <label class="nk-row" style="gap: 0.25rem; font-size: 0.85rem;">
          <input type="checkbox" bind:checked={findCaseSensitive} data-testid="grid-find-case" />
          <span>{ft("tables.grid.find_case_sensitive")}</span>
        </label>
        <label class="nk-row" style="gap: 0.25rem; font-size: 0.85rem;">
          <input
            type="checkbox"
            bind:checked={findInSelectionOnly}
            data-testid="grid-find-selection"
          />
          <span>{ft("tables.grid.find_in_selection")}</span>
        </label>
        <span class="nk-muted" data-testid="grid-find-status">
          {#if findMatches.length > 0}
            {ft("tables.grid.find_match_status", {
              current: (activeMatchIdx % findMatches.length) + 1,
              total: findMatches.length,
            })}
          {:else}
            {ft("tables.grid.find_no_match")}
          {/if}
        </span>
        <button
          type="button"
          class="nk-button nk-grid-btn"
          disabled={findMatches.length === 0}
          data-testid="grid-find-prev-btn"
          onclick={() => jumpToMatch(activeMatchIdx - 1)}
        >
          {ft("tables.grid.find_prev")}
        </button>
        <button
          type="button"
          class="nk-button nk-grid-btn"
          disabled={findMatches.length === 0}
          data-testid="grid-find-next-btn"
          onclick={() => jumpToMatch(activeMatchIdx + 1)}
        >
          {ft("tables.grid.find_next")}
        </button>
        {#if canWrite}
          <button
            type="button"
            class="nk-button nk-grid-btn"
            disabled={busy || localBusy || findMatches.length === 0}
            data-testid="grid-replace-one-btn"
            onclick={() => void handleReplaceCurrent()}
          >
            {ft("tables.grid.replace_one")}
          </button>
          <button
            type="button"
            class="nk-button nk-button-primary nk-grid-btn"
            disabled={busy || localBusy || findMatches.length === 0}
            data-testid="grid-replace-all-btn"
            onclick={() => void handleReplaceAll()}
          >
            {ft("tables.grid.replace_all")}
          </button>
        {/if}
        <button
          type="button"
          class="nk-button nk-grid-btn"
          onclick={() => (findPanelOpen = false)}
        >
          {ft("tables.grid.close")}
        </button>
      </div>
    </div>
  {/if}

  <!-- Columns Manager Panel (T067: add/rename/duplicate/delete/show-hide + authz notice) -->
  {#if columnsMenuOpen}
    <div class="nk-grid-panel" data-testid="grid-columns-panel">
      <p class="nk-muted" style="margin: 0 0 0.5rem 0;" data-testid="grid-hidden-col-auth-notice">
        {ft("tables.grid.hidden_col_auth_notice")}
      </p>
      {#if canWrite && onAddField}
        <form class="nk-row" style="margin-bottom: 0.5rem;" onsubmit={handleAddColumnSubmit}>
          <input
            class="nk-input nk-grid-compact-input"
            type="text"
            aria-label={ft("tables.grid.col_name_placeholder")}
            placeholder={ft("tables.grid.col_name_placeholder")}
            data-testid="grid-add-col-name"
            bind:value={newColName}
          />
          <select
            class="nk-input nk-grid-select"
            aria-label={ft("tables.fields_heading")}
            data-testid="grid-add-col-type"
            bind:value={newColType}
          >
            <option value="text">{ft("tables.type.text")}</option>
            <option value="integer">{ft("tables.type.integer")}</option>
            <option value="decimal">{ft("tables.type.decimal")}</option>
            <option value="currency">{ft("tables.type.currency")}</option>
            <option value="date">{ft("tables.type.date")}</option>
            <option value="checkbox">{ft("tables.type.checkbox")}</option>
          </select>
          <button
            type="submit"
            class="nk-button nk-button-primary nk-grid-btn"
            disabled={busy || !newColName.trim()}
            data-testid="grid-add-col-submit"
          >
            {ft("tables.grid.add_col")}
          </button>
        </form>
      {/if}
      <div class="nk-grid-col-list">
        {#each fields as f (f.field_uid)}
          {@const isHidden = hiddenFieldSet.has(f.field_uid)}
          <div class="nk-grid-col-item" data-testid={`grid-col-manage-${f.field_uid}`}>
            <div class="nk-row">
              {#if renamingColUid === f.field_uid}
                <input
                  class="nk-input nk-grid-compact-input"
                  type="text"
                  aria-label={ft("tables.grid.col_rename")}
                  data-testid={`grid-col-rename-input-${f.field_uid}`}
                  bind:value={renameColDraft}
                  onkeydown={(ev) => {
                    if (ev.isComposing || ev.key === "Process" || ev.keyCode === 229) return;
                    if (ev.key === "Enter") {
                      ev.preventDefault();
                      void handleSaveRenameCol(f.field_uid);
                    } else if (ev.key === "Escape") {
                      ev.preventDefault();
                      renamingColUid = null;
                    }
                  }}
                />
                <button
                  type="button"
                  class="nk-button nk-button-primary nk-grid-btn"
                  data-testid={`grid-col-rename-save-${f.field_uid}`}
                  onclick={() => void handleSaveRenameCol(f.field_uid)}
                >
                  {ft("tables.field_save_btn")}
                </button>
                <button
                  type="button"
                  class="nk-button nk-grid-btn"
                  onclick={() => (renamingColUid = null)}
                >
                  {ft("tables.field_cancel_btn")}
                </button>
              {:else}
                <strong>{f.name}</strong>
              {/if}
            </div>
            <div class="nk-row">
              <button
                type="button"
                class="nk-button nk-grid-btn"
                data-testid={`grid-col-toggle-${f.field_uid}`}
                onclick={() => toggleFieldVisibility(f.field_uid)}
              >
                {isHidden ? ft("tables.grid.col_show") : ft("tables.grid.col_hide")}
              </button>
              {#if canWrite && onRenameField}
                <button
                  type="button"
                  class="nk-button nk-grid-btn"
                  data-testid={`grid-col-rename-btn-${f.field_uid}`}
                  onclick={() => {
                    renamingColUid = f.field_uid;
                    renameColDraft = f.name;
                  }}
                >
                  {ft("tables.grid.col_rename")}
                </button>
              {/if}
              {#if canWrite && onAddField}
                <button
                  type="button"
                  class="nk-button nk-grid-btn"
                  data-testid={`grid-col-dup-btn-${f.field_uid}`}
                  onclick={() => void handleDuplicateColumn(f)}
                >
                  {ft("tables.grid.col_duplicate")}
                </button>
              {/if}
              {#if canWrite && onDeleteField && !f.is_primary}
                <button
                  type="button"
                  class="nk-button nk-button-danger nk-grid-btn"
                  data-testid={`grid-col-del-btn-${f.field_uid}`}
                  onclick={() => void handleDeleteColumn(f)}
                >
                  {ft("tables.grid.col_delete")}
                </button>
              {/if}
            </div>
          </div>
        {/each}
      </div>
    </div>
  {/if}

  <!-- Conditional Formatting Panel (T067) -->
  {#if condPanelOpen}
    <div class="nk-grid-panel" data-testid="grid-cond-panel">
      <div class="nk-row" style="margin-bottom: 0.5rem;">
        <select
          class="nk-input nk-grid-select"
          aria-label={ft("tables.grid.cond_field")}
          data-testid="grid-cond-field-select"
          bind:value={ruleFieldUid}
        >
          {#each fields as f (f.field_uid)}
            <option value={f.field_uid}>{f.name}</option>
          {/each}
        </select>
        <select
          class="nk-input nk-grid-select"
          aria-label={ft("tables.grid.cond_operator")}
          data-testid="grid-cond-op-select"
          bind:value={ruleOperator}
        >
          <option value="equals">{ft("tables.grid.cond_op.equals")}</option>
          <option value="not_equals">{ft("tables.grid.cond_op.not_equals")}</option>
          <option value="contains">{ft("tables.grid.cond_op.contains")}</option>
          <option value="gt">{ft("tables.grid.cond_op.gt")}</option>
          <option value="lt">{ft("tables.grid.cond_op.lt")}</option>
          <option value="is_empty">{ft("tables.grid.cond_op.is_empty")}</option>
          <option value="not_empty">{ft("tables.grid.cond_op.not_empty")}</option>
        </select>
        {#if ruleOperator !== "is_empty" && ruleOperator !== "not_empty"}
          <input
            class="nk-input nk-grid-compact-input"
            type="text"
            aria-label={ft("tables.grid.cond_value")}
            placeholder={ft("tables.grid.cond_value")}
            data-testid="grid-cond-value-input"
            bind:value={ruleValue}
          />
        {/if}
        <select
          class="nk-input nk-grid-select"
          aria-label={ft("tables.grid.cond_tone")}
          data-testid="grid-cond-tone-select"
          bind:value={ruleTone}
        >
          <option value="success">{ft("tables.grid.cond_tone.success")}</option>
          <option value="warning">{ft("tables.grid.cond_tone.warning")}</option>
          <option value="danger">{ft("tables.grid.cond_tone.danger")}</option>
          <option value="info">{ft("tables.grid.cond_tone.info")}</option>
        </select>
        <button
          type="button"
          class="nk-button nk-button-primary nk-grid-btn"
          data-testid="grid-cond-add-btn"
          onclick={addConditionalRule}
        >
          {ft("tables.grid.cond_add_rule")}
        </button>
      </div>

      {#if conditionalRules.length === 0}
        <p class="nk-muted" style="margin: 0;">{ft("tables.grid.cond_empty")}</p>
      {:else}
        <div class="nk-grid-col-list">
          {#each conditionalRules as rule (rule.id)}
            <div class="nk-grid-col-item" data-testid={`grid-cond-rule-${rule.id}`}>
              <span>
                <strong>{fieldByUid.get(rule.fieldUid)?.name ?? rule.fieldUid}</strong>
                {" "}
                {ft(`tables.grid.cond_op.${rule.operator}`)}
                {#if rule.operator !== "is_empty" && rule.operator !== "not_empty"}
                  {" "}`{rule.value}`
                {/if}
                {" → "}
                <span class={`nk-cf-pill nk-cf-${rule.tone}`}>
                  {ft(`tables.grid.cond_tone.${rule.tone}`)}
                </span>
              </span>
              <button
                type="button"
                class="nk-button nk-grid-btn"
                data-testid={`grid-cond-remove-${rule.id}`}
                onclick={() => removeConditionalRule(rule.id)}
              >
                {ft("tables.grid.cond_remove")}
              </button>
            </div>
          {/each}
        </div>
      {/if}
    </div>
  {/if}

  <!-- Rectangular Paste Precheck Modal (T066) -->
  {#if pasteModalOpen}
    <div
      class="nk-grid-modal-backdrop liquid-glass-scrim"
      role="dialog"
      aria-modal="true"
      aria-label={ft("tables.grid.paste_title")}
      data-testid="grid-paste-modal"
    >
      <div class="nk-grid-modal liquid-glass liquid-glass--modal" use:liquidGlass>
        <div class="nk-row" style="justify-content: space-between; margin-bottom: 0.5rem;">
          <h2 style="margin: 0; font-size: 1rem;">{ft("tables.grid.paste_title")}</h2>
          <button
            type="button"
            class="nk-button nk-grid-btn"
            data-testid="grid-paste-close-btn"
            onclick={cancelPasteModal}
          >
            {ft("tables.grid.close")}
          </button>
        </div>

        <label class="nk-field" style="margin-bottom: 0.5rem;">
          <span>{ft("tables.grid.paste_input_label")}</span>
          <textarea
            class="nk-input"
            rows="3"
            placeholder={ft("tables.grid.paste_input_placeholder")}
            data-testid="grid-paste-textarea"
            value={pasteRawTsv}
            oninput={(ev) => handlePasteTextInput((ev.currentTarget as HTMLTextAreaElement).value)}
          ></textarea>
        </label>

        <p style="margin: 0 0 0.5rem 0; font-size: 0.9rem;" data-testid="grid-paste-summary">
          {ft("tables.grid.paste_summary", {
            rows: pastePrecheck.rowCount,
            cols: pastePrecheck.colCount,
            valid: pastePrecheck.validCells.length,
            issues: pastePrecheck.issues.length,
          })}
        </p>

        {#if pastePrecheck.hiddenRowsInSpan > 0}
          <div class="nk-alert-error" style="margin-bottom: 0.5rem;" data-testid="grid-paste-hidden-warning">
            <div>
              {ft("tables.grid.paste_hidden_warning", { count: pastePrecheck.hiddenRowsInSpan })}
            </div>
            <label class="nk-row" style="margin-top: 0.35rem; gap: 0.35rem;">
              <input
                type="checkbox"
                data-testid="grid-paste-include-hidden-checkbox"
                bind:checked={pasteIncludeHidden}
              />
              <span>
                {ft("tables.grid.paste_include_hidden", { count: pastePrecheck.hiddenRowsInSpan })}
              </span>
            </label>
          </div>
        {/if}

        {#if pasteDisplayRows.length > 0}
          <div class="nk-grid-paste-issues" data-testid="grid-paste-issues-list">
            <table style="width: 100%; border-collapse: collapse; font-size: 0.85rem;">
              <thead>
                <tr>
                  <th style="text-align: left; padding: 0.3rem;">{ft("tables.grid.paste_issue_location")}</th>
                  <th style="text-align: left; padding: 0.3rem;">{ft("tables.grid.paste_issue_value")}</th>
                  <th style="text-align: left; padding: 0.3rem;">{ft("tables.grid.paste_issue_reason")}</th>
                </tr>
              </thead>
              <tbody>
                {#each pasteDisplayRows as row (row.cellKey)}
                  <tr
                    data-testid={row.reasonKey
                      ? `paste-issue-${row.matrixRow}-${row.matrixCol}`
                      : `paste-resolved-${row.matrixRow}-${row.matrixCol}`}
                    data-issue-category={row.category}
                  >
                    <td style="padding: 0.3rem;">{row.locationLabel}</td>
                    <td style="padding: 0.3rem;">
                      {#if row.editable}
                        <input
                          class="nk-input nk-grid-compact-input"
                          type="text"
                          aria-label={row.locationLabel}
                          data-testid={`paste-fix-${row.matrixRow}-${row.matrixCol}`}
                          value={row.rawValue}
                          oninput={(ev) =>
                            updatePasteMatrixCell(
                              row.matrixRow,
                              row.matrixCol,
                              (ev.currentTarget as HTMLInputElement).value,
                            )}
                        />
                      {:else}
                        <code>{row.rawValue}</code>
                      {/if}
                    </td>
                    {#if row.reasonKey}
                      <td style="padding: 0.3rem; color: var(--nk-danger);">{ft(row.reasonKey)}</td>
                    {:else}
                      <td style="padding: 0.3rem; color: var(--nk-success); font-weight: 600;">
                        {ft("tables.grid.paste_issue_resolved")}
                      </td>
                    {/if}
                  </tr>
                {/each}
              </tbody>
            </table>
          </div>
        {/if}

        {#if pastePrecheck.issues.length > 0}
          <label class="nk-row" style="margin: 0.5rem 0; gap: 0.35rem; font-size: 0.88rem;">
            <input
              type="checkbox"
              data-testid="grid-paste-skip-invalid-checkbox"
              bind:checked={pasteSkipInvalid}
            />
            <span>{ft("tables.grid.paste_skip_invalid")}</span>
          </label>
        {/if}

        <div class="nk-row" style="justify-content: flex-end; margin-top: 0.75rem;">
          <button
            type="button"
            class="nk-button"
            data-testid="grid-paste-cancel-btn"
            onclick={cancelPasteModal}
          >
            {ft("tables.grid.paste_cancel_btn")}
          </button>
          <button
            type="button"
            class="nk-button nk-button-primary"
            disabled={busy ||
              localBusy ||
              pastePrecheck.validCells.length === 0 ||
              (pastePrecheck.issues.length > 0 && !pasteSkipInvalid)}
            data-testid="grid-paste-commit-btn"
            onclick={() => void commitPasteModal()}
          >
            {ft("tables.grid.paste_commit_btn", { count: pastePrecheck.validCells.length })}
          </button>
        </div>
      </div>
    </div>
  {/if}

  <!-- 2D Virtualized Grid Canvas (T065 + T066 + T067) -->
  {#if visibleFields.length === 0}
    <p class="nk-muted" style="padding: 1rem;" data-testid="grid-empty-cols">
      {ft("tables.grid.empty_visible_cols")}
    </p>
  {:else}
    <div
      class="nk-grid-viewport"
      bind:this={viewportEl}
      onscroll={handleViewportScroll}
      onkeydown={handleGridKeyDown}
      role="grid"
      tabindex="0"
      aria-label={ft("tables.grid.aria_label")}
      aria-rowcount={visibleRecords.length + (pendingNewRow ? 1 : 0) + (canWrite && onCreateRecord && visibleRecords.length > 0 ? 3 : 2)}
      aria-colcount={visibleFields.length + (canWrite && onAddField ? 2 : 1)}
      data-testid="grid-viewport"
    >
      <div
        class="nk-grid-canvas"
        role="presentation"
        style={`width: ${frozenColOffsets.totalWidth + scrollColMetrics.totalWidth + (canWrite && onAddField ? ADD_COL_WIDTH : 0)}px;`}
      >
        <!-- Sticky Header Row -->
        <div class="nk-grid-header-row" role="rowgroup">
          <div class="nk-grid-row nk-grid-header" role="row" aria-rowindex={1}>
            <div
              class="nk-grid-sticky-left"
              role="presentation"
              style={`width: ${frozenColOffsets.totalWidth}px;`}
            >
              <div
                role="columnheader"
                aria-colindex={1}
                class="nk-grid-corner-wrap"
                style={`width: ${ROW_HEADER_WIDTH}px;`}
              >
                <button
                  type="button"
                  class="nk-grid-corner-cell"
                  aria-label={ft("tables.grid.corner_select_all")}
                  data-testid="grid-corner-select-all"
                  onclick={handleSelectAllVisible}
                >
                  #
                </button>
              </div>
              {#each frozenCols as field, fIdx (field.field_uid)}
                {@const colW = getColWidth(field.field_uid)}
                <div
                  class={`nk-grid-col-header is-frozen ${sel.selectedFieldUids.has(field.field_uid) ? "is-selected" : ""}`}
                  style={`width: ${colW}px;`}
                  role="columnheader"
                  tabindex={-1}
                  aria-colindex={fIdx + 2}
                  aria-selected={sel.selectedFieldUids.has(field.field_uid)}
                  draggable={canWrite && Boolean(onReorderFields) && !resizingFieldUid && hoveringResizerFieldUid !== field.field_uid && renamingHeaderFieldUid !== field.field_uid}
                  data-testid={`grid-col-header-${field.field_uid}`}
                  onclick={(ev) => handleColHeaderClick(ev, field.field_uid)}
                  oncontextmenu={(ev) => handleColHeaderContextMenu(ev, field.field_uid)}
                  ondblclick={(ev) => {
                    if (
                      canWrite &&
                      onRenameField &&
                      !(ev.target as HTMLElement | null)?.closest(
                        ".nk-grid-col-resizer, .nk-grid-col-rename-btn, .nk-grid-col-delete-btn",
                      )
                    ) {
                      ev.stopPropagation();
                      void startHeaderRename(field);
                    }
                  }}
                  onkeydown={(ev) => handleColHeaderKeyDown(ev, field.field_uid)}
                  ondragstart={(ev) => handleColDragStart(ev, field.field_uid)}
                  ondragend={() => (draggingFieldUid = null)}
                  ondragover={(ev) => ev.preventDefault()}
                  ondrop={(ev) => void handleColDrop(ev, field.field_uid)}
                >
                  {@render renderColHeaderContent(field)}
                  <button
                    type="button"
                    class="nk-grid-col-resizer"
                    draggable={false}
                    aria-label={ft("tables.grid.col_resize_label", { name: field.name })}
                    data-testid={`grid-col-resizer-${field.field_uid}`}
                    onclick={(ev) => ev.stopPropagation()}
                    onpointerenter={() => (hoveringResizerFieldUid = field.field_uid)}
                    onpointerleave={() => handleResizerLeave(field.field_uid)}
                    ondragstart={preventResizerDrag}
                    onpointerdown={(ev) => startColResize(ev, field.field_uid)}
                  ></button>
                </div>
              {/each}
            </div>

            <div
              class="nk-grid-scroll-pane"
              role="presentation"
              style={`width: ${scrollColMetrics.totalWidth + (canWrite && onAddField ? ADD_COL_WIDTH : 0)}px;`}
            >
              {#each renderedScrollCols as col (col.field.field_uid)}
                <div
                  class={`nk-grid-col-header is-virtual-col ${sel.selectedFieldUids.has(col.field.field_uid) ? "is-selected" : ""}`}
                  style={`left: ${col.left}px; width: ${col.width}px;`}
                  role="columnheader"
                  tabindex={-1}
                  aria-colindex={col.colIdx + 2}
                  aria-selected={sel.selectedFieldUids.has(col.field.field_uid)}
                  draggable={canWrite && Boolean(onReorderFields) && !resizingFieldUid && hoveringResizerFieldUid !== col.field.field_uid && renamingHeaderFieldUid !== col.field.field_uid}
                  data-testid={`grid-col-header-${col.field.field_uid}`}
                  onclick={(ev) => handleColHeaderClick(ev, col.field.field_uid)}
                  oncontextmenu={(ev) => handleColHeaderContextMenu(ev, col.field.field_uid)}
                  ondblclick={(ev) => {
                    if (
                      canWrite &&
                      onRenameField &&
                      !(ev.target as HTMLElement | null)?.closest(
                        ".nk-grid-col-resizer, .nk-grid-col-rename-btn, .nk-grid-col-delete-btn",
                      )
                    ) {
                      ev.stopPropagation();
                      void startHeaderRename(col.field);
                    }
                  }}
                  onkeydown={(ev) => handleColHeaderKeyDown(ev, col.field.field_uid)}
                  ondragstart={(ev) => handleColDragStart(ev, col.field.field_uid)}
                  ondragend={() => (draggingFieldUid = null)}
                  ondragover={(ev) => ev.preventDefault()}
                  ondrop={(ev) => void handleColDrop(ev, col.field.field_uid)}
                >
                  {@render renderColHeaderContent(col.field)}
                  <button
                    type="button"
                    class="nk-grid-col-resizer"
                    draggable={false}
                    aria-label={ft("tables.grid.col_resize_label", { name: col.field.name })}
                    data-testid={`grid-col-resizer-${col.field.field_uid}`}
                    onclick={(ev) => ev.stopPropagation()}
                    onpointerenter={() => (hoveringResizerFieldUid = col.field.field_uid)}
                    onpointerleave={() => handleResizerLeave(col.field.field_uid)}
                    ondragstart={preventResizerDrag}
                    onpointerdown={(ev) => startColResize(ev, col.field.field_uid)}
                  ></button>
                </div>
              {/each}
              {#if canWrite && onAddField}
                <div
                  class="nk-grid-add-col-header"
                  style={`left: ${scrollColMetrics.totalWidth}px; width: ${ADD_COL_WIDTH}px;`}
                  role="columnheader"
                  aria-colindex={visibleFields.length + 2}
                >
                  <Popover
                    bind:open={quickAddColOpen}
                    align="right"
                    width="17.5rem"
                    label={ft("tables.grid.quick_add_col_title")}
                    testid="grid-quick-add-col-popover"
                  >
                    {#snippet trigger({ toggle, open })}
                      <button
                        type="button"
                        class="nk-grid-add-col-btn"
                        aria-label={ft("tables.grid.add_col_inline")}
                        title={ft("tables.grid.add_col_inline")}
                        aria-expanded={open}
                        data-testid="grid-add-col-header-btn"
                        onclick={(ev) => {
                          ev.stopPropagation();
                          toggle();
                        }}
                      >
                        <Icon name="plus" size={15} />
                      </button>
                    {/snippet}
                    {#snippet children({ close })}
                      <form
                        class="nk-grid-quick-col-form"
                        onsubmit={(ev) => void handleQuickAddColSubmit(ev, close)}
                      >
                        <div class="nk-grid-quick-col-title">{ft("tables.grid.quick_add_col_title")}</div>
                        <input
                          class="nk-input"
                          type="text"
                          aria-label={ft("tables.grid.col_name_placeholder")}
                          placeholder={ft("tables.grid.col_name_placeholder")}
                          data-testid="grid-quick-col-name"
                          bind:this={quickColInputEl}
                          bind:value={quickColName}
                        />
                        <select
                          class="nk-input"
                          aria-label={ft("tables.fields_heading")}
                          data-testid="grid-quick-col-type"
                          bind:value={quickColType}
                        >
                          <option value="text">{ft("tables.type.text")}</option>
                          <option value="integer">{ft("tables.type.integer")}</option>
                          <option value="decimal">{ft("tables.type.decimal")}</option>
                          <option value="currency">{ft("tables.type.currency")}</option>
                          <option value="date">{ft("tables.type.date")}</option>
                          <option value="single_select">{ft("tables.type.single_select")}</option>
                          <option value="status">{ft("tables.type.status")}</option>
                          <option value="checkbox">{ft("tables.type.checkbox")}</option>
                          <option value="member">{ft("tables.type.member")}</option>
                        </select>
                        <div class="nk-grid-quick-col-foot">
                          {#if onOpenFieldsDrawer}
                            <button
                              type="button"
                              class="nk-btn-ghost"
                              onclick={() => {
                                close();
                                onOpenFieldsDrawer?.();
                              }}
                            >
                              {ft("tables.grid.all_fields_drawer_link")}
                            </button>
                          {/if}
                          <button
                            type="submit"
                            class="nk-button nk-button-primary"
                            disabled={busy || !quickColName.trim()}
                            data-testid="grid-quick-col-submit"
                          >
                            {ft("tables.grid.add_col")}
                          </button>
                        </div>
                      </form>
                    {/snippet}
                  </Popover>
                </div>
              {/if}
            </div>
          </div>
        </div>

        <!-- Virtualized Body Spacer -->
        {#if visibleRecords.length > 0}
          <div
            class="nk-grid-body"
            role="rowgroup"
            style={`height: ${visibleRecords.length * effectiveRowHeight}px;`}
          >
            {#each renderedRows as item (item.rec.record_uid)}
              {@const rec = item.rec}
              {@const rIdx = item.rowIdx}
              {@const isRowSel = sel.selectedRowUids.has(rec.record_uid)}
              <div
                class={`nk-grid-row nk-grid-body-row ${isRowSel ? "is-row-selected" : ""}`}
                style={`transform: translateY(${rIdx * effectiveRowHeight}px); height: ${effectiveRowHeight}px;`}
                role="row"
                aria-rowindex={rIdx + 2}
                data-testid={`grid-row-${rec.record_uid}`}
              >
                <!-- Sticky Left Pane: Row Header + Frozen Columns -->
                <div
                  class="nk-grid-sticky-left"
                  role="presentation"
                  style={`width: ${frozenColOffsets.totalWidth}px;`}
                >
                  <div
                    class={`nk-grid-row-header ${isRowSel ? "is-selected" : ""}`}
                    style={`width: ${ROW_HEADER_WIDTH}px;`}
                    role="rowheader"
                    tabindex={-1}
                    aria-colindex={1}
                    aria-label={ft("tables.grid.row_header_label", { row: rIdx + 1 })}
                    aria-selected={isRowSel}
                    draggable={canWrite && Boolean(onReorderRecords)}
                    data-testid={`grid-row-header-${rec.record_uid}`}
                    onclick={(ev) => handleRowHeaderClick(ev, rec.record_uid)}
                    oncontextmenu={(ev) => handleRowContextMenu(ev, rec.record_uid)}
                    ondblclick={(ev) => {
                      if (!canWrite || !firstEditableFieldUid) return;
                      if (
                        (ev.target as HTMLElement | null)?.closest(
                          ".nk-grid-row-detail-btn, .nk-grid-row-delete-btn",
                        )
                      ) {
                        return;
                      }
                      ev.stopPropagation();
                      selectSingleCell(rec.record_uid, firstEditableFieldUid);
                      void startEditing(rec.record_uid, firstEditableFieldUid);
                    }}
                    onkeydown={(ev) => handleRowHeaderKeyDown(ev, rec.record_uid)}
                    ondragstart={(ev) => handleRowDragStart(ev, rec.record_uid)}
                    ondragend={() => (draggingRecordUid = null)}
                    ondragover={(ev) => ev.preventDefault()}
                    ondrop={(ev) => void handleRowDrop(ev, rec.record_uid)}
                  >
                    <span class="nk-grid-row-num">{rIdx + 1}</span>
                    {#if onOpenRecordDetail || canWrite}
                      <span class="nk-grid-row-actions">
                        {#if onOpenRecordDetail}
                          <button
                            type="button"
                            class="nk-grid-row-detail-btn"
                            draggable={false}
                            aria-label={ft("tables.detail.open_row_label", { row: rIdx + 1 })}
                            data-testid={`grid-row-detail-${rec.record_uid}`}
                            ondragstart={preventRowDetailDrag}
                            onclick={(ev) => handleOpenRowDetail(ev, rec.record_uid)}
                          >
                            ↗
                          </button>
                        {/if}
                        {#if canWrite}
                          <button
                            type="button"
                            class="nk-grid-row-delete-btn"
                            draggable={false}
                            disabled={busy || localBusy}
                            aria-label={ft("tables.grid.delete_single_row_aria", { row: rIdx + 1 })}
                            title={ft("tables.grid.delete_single_row_aria", { row: rIdx + 1 })}
                            data-testid={`grid-row-delete-${rec.record_uid}`}
                            ondragstart={preventRowDetailDrag}
                            onpointerdown={(ev) => ev.stopPropagation()}
                            onclick={(ev) => {
                              ev.stopPropagation();
                              void handleDeleteSingleRow(rec);
                            }}
                          >
                            <Icon name="trash" size={12} />
                          </button>
                        {/if}
                      </span>
                    {/if}
                  </div>

                  {#each frozenCols as field, fIdx (field.field_uid)}
                    {@const colW = getColWidth(field.field_uid)}
                    {@const isEditing =
                      editingCell?.recordUid === rec.record_uid &&
                      editingCell?.fieldUid === field.field_uid}
                    {@const isFocused =
                      sel.focusCell?.recordUid === rec.record_uid &&
                      sel.focusCell?.fieldUid === field.field_uid}
                    {@const isSelected = isCellSelected(rec.record_uid, field.field_uid)}
                    {@const isReadonly = isCellReadonly(rec.record_uid, field)}
                    {@const cfTone = getConditionalTone(rec, field.field_uid)}
                    {@const cellVal = rec.values[field.field_uid]}
                    {@const cellMeta = rec.computed_meta?.[field.field_uid]}
                    {@const computedStatus = getComputedStatus(cellVal, cellMeta)}
                    <div
                      class={`nk-grid-cell is-frozen ${isSelected ? "is-selected" : ""} ${isFocused ? "is-focused" : ""} ${isReadonly ? "is-readonly" : ""} ${wrapText ? "is-wrap" : ""} ${cfTone ? `nk-cf-${cfTone}` : ""} ${isCellInFillPreview(rIdx, fIdx) ? "is-fill-preview" : ""}`}
                      style={`width: ${colW}px;`}
                      role="gridcell"
                      tabindex={isFocused ? 0 : -1}
                      aria-colindex={fIdx + 2}
                      aria-selected={isSelected}
                      aria-readonly={isReadonly}
                      data-testid={`grid-cell-${rec.record_uid}-${field.field_uid}`}
                      data-record-uid={rec.record_uid}
                      data-field-uid={field.field_uid}
                      data-cf-tone={cfTone ?? ""}
                      data-computed-status={computedStatus ?? undefined}
                      onpointerdown={(ev) => handleCellPointerDown(ev, rec.record_uid, field.field_uid)}
                      onpointerenter={() => handleCellPointerEnter(rec.record_uid, field.field_uid)}
                      oncontextmenu={(ev) => handleRowContextMenu(ev, rec.record_uid)}
                      ondblclick={() => void startEditing(rec.record_uid, field.field_uid)}
                    >
                      {@render renderCellBody(rec, field, isEditing, isReadonly)}
                      {#if isFillHandleCell(rIdx, fIdx) && !isEditing}
                        <button
                          type="button"
                          class="nk-grid-fill-handle"
                          aria-label={ft("tables.grid.fill_handle_label")}
                          data-testid="grid-fill-handle"
                          onpointerdown={(ev) => startFillHandleDrag(ev, rec.record_uid, field.field_uid)}
                        ></button>
                      {/if}
                    </div>
                  {/each}
                </div>

                <!-- Virtualized Scrollable Columns Pane -->
                <div
                  class="nk-grid-scroll-pane"
                  role="presentation"
                  style={`width: ${scrollColMetrics.totalWidth}px;`}
                >
                  {#each renderedScrollCols as col (col.field.field_uid)}
                    {@const field = col.field}
                    {@const isEditing =
                      editingCell?.recordUid === rec.record_uid &&
                      editingCell?.fieldUid === field.field_uid}
                    {@const isFocused =
                      sel.focusCell?.recordUid === rec.record_uid &&
                      sel.focusCell?.fieldUid === field.field_uid}
                    {@const isSelected = isCellSelected(rec.record_uid, field.field_uid)}
                    {@const isReadonly = isCellReadonly(rec.record_uid, field)}
                    {@const cfTone = getConditionalTone(rec, field.field_uid)}
                    {@const cellVal = rec.values[field.field_uid]}
                    {@const cellMeta = rec.computed_meta?.[field.field_uid]}
                    {@const computedStatus = getComputedStatus(cellVal, cellMeta)}
                    <div
                      class={`nk-grid-cell is-virtual-col ${isSelected ? "is-selected" : ""} ${isFocused ? "is-focused" : ""} ${isReadonly ? "is-readonly" : ""} ${wrapText ? "is-wrap" : ""} ${cfTone ? `nk-cf-${cfTone}` : ""} ${isCellInFillPreview(rIdx, col.colIdx) ? "is-fill-preview" : ""}`}
                      style={`left: ${col.left}px; width: ${col.width}px;`}
                      role="gridcell"
                      tabindex={isFocused ? 0 : -1}
                      aria-colindex={col.colIdx + 2}
                      aria-selected={isSelected}
                      aria-readonly={isReadonly}
                      data-testid={`grid-cell-${rec.record_uid}-${field.field_uid}`}
                      data-record-uid={rec.record_uid}
                      data-field-uid={field.field_uid}
                      data-cf-tone={cfTone ?? ""}
                      data-computed-status={computedStatus ?? undefined}
                      onpointerdown={(ev) => handleCellPointerDown(ev, rec.record_uid, field.field_uid)}
                      onpointerenter={() => handleCellPointerEnter(rec.record_uid, field.field_uid)}
                      oncontextmenu={(ev) => handleRowContextMenu(ev, rec.record_uid)}
                      ondblclick={() => void startEditing(rec.record_uid, field.field_uid)}
                    >
                      {@render renderCellBody(rec, field, isEditing, isReadonly)}
                      {#if isFillHandleCell(rIdx, col.colIdx) && !isEditing}
                        <button
                          type="button"
                          class="nk-grid-fill-handle"
                          aria-label={ft("tables.grid.fill_handle_label")}
                          data-testid="grid-fill-handle"
                          onpointerdown={(ev) => startFillHandleDrag(ev, rec.record_uid, field.field_uid)}
                        ></button>
                      {/if}
                    </div>
                  {/each}
                </div>
              </div>
            {/each}
          </div>
        {/if}

        <!-- Staged Inline New Row (when table has unsatisfied required columns) -->
        {#if pendingNewRow && canWrite && onCreateRecord}
          <div
            class="nk-grid-pending-wrap"
            role="rowgroup"
            data-testid="grid-pending-new-row"
            data-pending-new-row="true"
            bind:this={pendingNewRowEl}
          >
            <div
              class="nk-grid-row nk-grid-pending-row"
              style={`height: ${effectiveRowHeight}px;`}
              role="row"
              aria-rowindex={visibleRecords.length + 2}
            >
              <div
                class="nk-grid-sticky-left"
                role="presentation"
                style={`width: ${frozenColOffsets.totalWidth}px;`}
              >
                <div
                  class="nk-grid-row-header nk-grid-pending-header"
                  style={`width: ${ROW_HEADER_WIDTH}px;`}
                  role="rowheader"
                  aria-colindex={1}
                >
                  <div class="nk-grid-pending-actions">
                    <button
                      type="button"
                      class="nk-grid-pending-action-btn is-save"
                      disabled={busy || localBusy || pendingNewRowBusy}
                      aria-label={ft("tables.grid.pending_row_save")}
                      title={ft("tables.grid.pending_row_save")}
                      data-testid="grid-pending-row-save-btn"
                      onpointerdown={(ev) => ev.preventDefault()}
                      onclick={() => void commitPendingNewRow()}
                    >
                      ✓
                    </button>
                    <button
                      type="button"
                      class="nk-grid-pending-action-btn"
                      disabled={busy || localBusy || pendingNewRowBusy}
                      aria-label={ft("tables.grid.pending_row_cancel")}
                      title={ft("tables.grid.pending_row_cancel")}
                      data-testid="grid-pending-row-cancel-btn"
                      onpointerdown={(ev) => ev.preventDefault()}
                      onclick={cancelPendingNewRow}
                    >
                      ✕
                    </button>
                  </div>
                </div>
                {#each frozenCols as field, fIdx (field.field_uid)}
                  {@const colW = getColWidth(field.field_uid)}
                  {@const isEditingPending = pendingNewRow.editingFieldUid === field.field_uid}
                  <div
                    class={`nk-grid-cell nk-grid-pending-cell is-frozen ${isEditingPending ? "is-focused" : ""}`}
                    style={`width: ${colW}px;`}
                    role="gridcell"
                    tabindex={-1}
                    aria-colindex={fIdx + 2}
                    data-testid={`grid-pending-cell-${field.field_uid}`}
                    onclick={() => {
                      if (!isEditingPending) void openPendingNewRowCell(field.field_uid);
                    }}
                    onkeydown={(ev) => {
                      if ((ev.key === "Enter" || ev.key === " ") && !isEditingPending) {
                        ev.preventDefault();
                        void openPendingNewRowCell(field.field_uid);
                      }
                    }}
                  >
                    {@render renderPendingNewRowCell(field)}
                  </div>
                {/each}
              </div>

              <div
                class="nk-grid-scroll-pane"
                role="presentation"
                style={`width: ${scrollColMetrics.totalWidth}px;`}
              >
                {#each renderedScrollCols as col (col.field.field_uid)}
                  {@const isEditingPending = pendingNewRow.editingFieldUid === col.field.field_uid}
                  <div
                    class={`nk-grid-cell nk-grid-pending-cell is-virtual-col ${isEditingPending ? "is-focused" : ""}`}
                    style={`left: ${col.left}px; width: ${col.width}px;`}
                    role="gridcell"
                    tabindex={-1}
                    aria-colindex={col.colIdx + 2}
                    data-testid={`grid-pending-cell-${col.field.field_uid}`}
                    onclick={() => {
                      if (!isEditingPending) void openPendingNewRowCell(col.field.field_uid);
                    }}
                    onkeydown={(ev) => {
                      if ((ev.key === "Enter" || ev.key === " ") && !isEditingPending) {
                        ev.preventDefault();
                        void openPendingNewRowCell(col.field.field_uid);
                      }
                    }}
                  >
                    {@render renderPendingNewRowCell(col.field)}
                  </div>
                {/each}
              </div>
            </div>
          </div>
        {/if}

        <!-- Always-Ready Inline Quick-Add Row (Excel / Feishu Style — Row 1 when empty!) -->
        {#if canWrite && onCreateRecord}
          <div class="nk-grid-quick-add-wrap" role="rowgroup" data-testid="grid-quick-add-row" bind:this={quickAddRowEl}>
            <div
              class="nk-grid-row nk-grid-quick-add-row"
              role="row"
              aria-rowindex={visibleRecords.length + (pendingNewRow ? 3 : 2)}
            >
              <div
                class="nk-grid-sticky-left"
                role="presentation"
                style={`width: ${frozenColOffsets.totalWidth}px;`}
              >
                <div
                  class="nk-grid-row-header nk-grid-qa-header"
                  style={`width: ${ROW_HEADER_WIDTH}px;`}
                  role="rowheader"
                  aria-colindex={1}
                >
                  <button
                    type="button"
                    class="nk-grid-qa-plus-btn"
                    disabled={busy || localBusy || quickAddBusy || pendingNewRowBusy}
                    aria-label={ft("tables.grid.add_row_inline")}
                    title={ft("tables.grid.add_row_inline")}
                    data-testid={hideToolbar ? "grid-add-row-btn" : "grid-add-row-inline-btn"}
                    onclick={() => void handleAddRowAndEdit()}
                  >
                    <Icon name="plus" size={14} />
                    <span class="nk-sr-only">{ft("tables.grid.add_row_inline")}</span>
                  </button>
                  {#if hasQuickAddDraftInput()}
                    <button
                      type="button"
                      class="nk-grid-qa-clear-btn"
                      disabled={busy || localBusy || quickAddBusy || pendingNewRowBusy}
                      aria-label={ft("tables.grid.quick_add_clear")}
                      title={ft("tables.grid.quick_add_clear")}
                      data-testid="grid-quick-add-clear-btn"
                      onclick={handleClearQuickAddDraft}
                    >
                      ✕
                    </button>
                  {/if}
                </div>
                {#each frozenCols as field, fIdx (field.field_uid)}
                  {@const colW = getColWidth(field.field_uid)}
                  <div
                    class="nk-grid-cell nk-grid-qa-cell is-frozen"
                    style={`width: ${colW}px;`}
                    role="gridcell"
                    aria-colindex={fIdx + 2}
                  >
                    {@render renderQuickAddCell(field)}
                  </div>
                {/each}
              </div>

              <div
                class="nk-grid-scroll-pane"
                role="presentation"
                style={`width: ${scrollColMetrics.totalWidth}px;`}
              >
                {#each renderedScrollCols as col (col.field.field_uid)}
                  <div
                    class="nk-grid-cell nk-grid-qa-cell is-virtual-col"
                    style={`left: ${col.left}px; width: ${col.width}px;`}
                    role="gridcell"
                    aria-colindex={col.colIdx + 2}
                  >
                    {@render renderQuickAddCell(col.field)}
                  </div>
                {/each}
              </div>
            </div>
          </div>
        {:else if visibleRecords.length === 0}
          <div class="nk-grid-readonly-empty" role="rowgroup" data-testid="grid-empty-rows">
            <div role="row" aria-rowindex={2}>
              <div role="gridcell" aria-colindex={1} class="nk-muted" style="padding: 1.5rem 1rem;">
                {ft("tables.record_empty")}
              </div>
            </div>
          </div>
        {/if}

        <!-- Sticky Column Summary Footer Row (hidden by default on empty tables; toggleable in Tools) -->
        {#if effectiveSummaryVisible}
          <div class="nk-grid-footer-row" role="rowgroup" data-testid="grid-summary-footer">
            <div
              class="nk-grid-row nk-grid-footer"
              role="row"
              aria-rowindex={visibleRecords.length + (pendingNewRow ? 1 : 0) + (canWrite && onCreateRecord ? 3 : 2)}
            >
              <div
                class="nk-grid-sticky-left"
                role="presentation"
                style={`width: ${frozenColOffsets.totalWidth}px;`}
              >
                <div
                  class="nk-grid-row-header"
                  style={`width: ${ROW_HEADER_WIDTH}px;`}
                  role="rowheader"
                  aria-colindex={1}
                >
                  {ft("tables.grid.summary_label")}
                </div>
                {#each frozenCols as field, fIdx (field.field_uid)}
                  {@const colW = getColWidth(field.field_uid)}
                  <div
                    class="nk-grid-summary-cell is-frozen"
                    style={`width: ${colW}px;`}
                    role="gridcell"
                    aria-colindex={fIdx + 2}
                    data-testid={`grid-summary-${field.field_uid}`}
                  >
                    <select
                      class="nk-grid-summary-select"
                      aria-label={`${ft("tables.grid.summary_label")} ${field.name}`}
                      data-testid={`grid-summary-mode-${field.field_uid}`}
                      value={summaryModes[field.field_uid] ?? "none"}
                      onchange={(ev) =>
                        setSummaryMode(
                          field.field_uid,
                          (ev.currentTarget as HTMLSelectElement).value as SummaryMode,
                        )}
                    >
                      <option value="none">{ft("tables.grid.summary.none")}</option>
                      <option value="count">{ft("tables.grid.summary.count")}</option>
                      <option value="non_empty">{ft("tables.grid.summary.non_empty")}</option>
                      <option value="sum">{ft("tables.grid.summary.sum")}</option>
                      <option value="avg">{ft("tables.grid.summary.avg")}</option>
                      <option value="min">{ft("tables.grid.summary.min")}</option>
                      <option value="max">{ft("tables.grid.summary.max")}</option>
                    </select>
                    <span
                      class="nk-grid-summary-value"
                      data-testid={`grid-summary-val-${field.field_uid}`}
                    >
                      {summaryTextByFieldUid.get(field.field_uid) ?? ""}
                    </span>
                  </div>
                {/each}
              </div>

              <div
                class="nk-grid-scroll-pane"
                role="presentation"
                style={`width: ${scrollColMetrics.totalWidth}px;`}
              >
                {#each renderedScrollCols as col (col.field.field_uid)}
                  {@const field = col.field}
                  <div
                    class="nk-grid-summary-cell is-virtual-col"
                    style={`left: ${col.left}px; width: ${col.width}px;`}
                    role="gridcell"
                    aria-colindex={col.colIdx + 2}
                    data-testid={`grid-summary-${field.field_uid}`}
                  >
                    <select
                      class="nk-grid-summary-select"
                      aria-label={`${ft("tables.grid.summary_label")} ${field.name}`}
                      data-testid={`grid-summary-mode-${field.field_uid}`}
                      value={summaryModes[field.field_uid] ?? "none"}
                      onchange={(ev) =>
                        setSummaryMode(
                          field.field_uid,
                          (ev.currentTarget as HTMLSelectElement).value as SummaryMode,
                        )}
                    >
                      <option value="none">{ft("tables.grid.summary.none")}</option>
                      <option value="count">{ft("tables.grid.summary.count")}</option>
                      <option value="non_empty">{ft("tables.grid.summary.non_empty")}</option>
                      <option value="sum">{ft("tables.grid.summary.sum")}</option>
                      <option value="avg">{ft("tables.grid.summary.avg")}</option>
                      <option value="min">{ft("tables.grid.summary.min")}</option>
                      <option value="max">{ft("tables.grid.summary.max")}</option>
                    </select>
                    <span
                      class="nk-grid-summary-value"
                      data-testid={`grid-summary-val-${field.field_uid}`}
                    >
                      {summaryTextByFieldUid.get(field.field_uid) ?? ""}
                    </span>
                  </div>
                {/each}
              </div>
            </div>
          </div>
        {/if}
      </div>
    </div>
  {/if}

  {#if hideToolbar && (selectedCellCount > 0 || selectedDistinctRowUids.length > 0 || sel.selectedFieldUids.size > 0 || hiddenRowUids.length > 0 || fullscreen)}
    <!-- Slim Contextual Selection Bar below grid viewport (zero layout shift on double-click!) -->
    <div
      class="nk-grid-context-bar"
      role="toolbar"
      aria-label={ft("tables.grid.aria_label")}
      data-testid="grid-selection-bar"
    >
      <div class="nk-row" style="gap: 0.35rem; flex-wrap: wrap;">
        {#if selectedDistinctRowUids.length > 0}
          <span class="nk-badge nk-badge--accent">
            {ft("tables.grid.selected_rows_count", { count: selectedDistinctRowUids.length })}
          </span>
        {:else if sel.selectedFieldUids.size > 0}
          <span class="nk-badge nk-badge--accent">
            {ft("tables.grid.selected_cols_count", { count: sel.selectedFieldUids.size })}
          </span>
          {#if selectedColField}
            {#if canWrite && onRenameField}
              <button
                type="button"
                class="nk-btn-ghost nk-grid-ctx-btn"
                disabled={busy || localBusy}
                data-testid="grid-rename-selected-col-btn"
                onclick={() => void startHeaderRename(selectedColField)}
              >
                <Icon name="edit" size={14} />
                <span>{ft("tables.grid.rename_col_btn")}</span>
              </button>
            {/if}
            <button
              type="button"
              class="nk-btn-ghost nk-grid-ctx-btn"
              data-testid="grid-hide-selected-col-btn"
              onclick={() => {
                toggleFieldVisibility(selectedColField.field_uid);
                sel.selectedFieldUids = new Set();
              }}
            >
              <Icon name="eye-off" size={14} />
              <span>{ft("tables.grid.hide_col_btn")}</span>
            </button>
            {#if canWrite && onDeleteField && !selectedColField.is_primary}
              <button
                type="button"
                class="nk-btn-ghost nk-grid-ctx-btn nk-grid-ctx-danger"
                disabled={busy || localBusy}
                data-testid="grid-delete-selected-col-btn"
                onclick={() => void handleDeleteColumn(selectedColField)}
              >
                <Icon name="trash" size={14} />
                <span>{ft("tables.grid.delete_col_btn")}</span>
              </button>
            {/if}
            {#if canWrite && selectedColField.is_primary}
              <span class="nk-muted nk-grid-ctx-hint" data-testid="grid-primary-col-delete-hint">
                {ft("tables.field.primary_cannot_delete_hint")}
              </span>
            {/if}
          {/if}
        {:else if selectedCellCount > 0}
          <span class="nk-badge nk-badge--accent">
            {ft("tables.grid.selection_summary", { cells: selectedCellCount })}
          </span>
        {/if}
        {#if onOpenRecordDetail && activeDetailRecordUid}
          <button
            type="button"
            class="nk-btn-ghost nk-grid-ctx-btn"
            data-testid="grid-open-detail-btn"
            onclick={handleOpenActiveDetail}
          >
            <Icon name="panel-right" size={14} />
            <span>{ft("tables.detail.open_btn")}</span>
          </button>
        {/if}
        {#if selectedCellCount > 0}
          <button
            type="button"
            class="nk-btn-ghost nk-grid-ctx-btn"
            data-testid="grid-copy-btn"
            onclick={() => void handleCopy(false)}
          >
            <Icon name="copy" size={14} />
            <span>{ft("tables.grid.copy")}</span>
          </button>
          {#if canWrite}
            <button
              type="button"
              class="nk-btn-ghost nk-grid-ctx-btn"
              disabled={busy || localBusy}
              data-testid="grid-cut-btn"
              onclick={() => void handleCopy(true)}
            >
              <span>{ft("tables.grid.cut")}</span>
            </button>
            <button
              type="button"
              class="nk-btn-ghost nk-grid-ctx-btn"
              disabled={busy || localBusy}
              data-testid="grid-paste-btn"
              onclick={() => void openPasteFromClipboard()}
            >
              <span>{ft("tables.grid.paste")}</span>
            </button>
            <button
              type="button"
              class="nk-btn-ghost nk-grid-ctx-btn"
              disabled={busy || localBusy}
              data-testid="grid-clear-btn"
              onclick={() => void handleBatchClear()}
            >
              <span>{ft("tables.grid.clear")}</span>
            </button>
          {/if}
        {/if}
        {#if canWrite && selectedDistinctRowUids.length === 1 && firstEditableFieldUid}
          <button
            type="button"
            class="nk-btn-ghost nk-grid-ctx-btn"
            disabled={busy || localBusy}
            data-testid="grid-edit-selected-row-btn"
            onclick={() => {
              const targetUid = selectedDistinctRowUids[0];
              if (targetUid && firstEditableFieldUid) {
                selectSingleCell(targetUid, firstEditableFieldUid);
                void startEditing(targetUid, firstEditableFieldUid);
              }
            }}
          >
            <Icon name="edit" size={14} />
            <span>{ft("tables.grid.edit_row_btn")}</span>
          </button>
        {/if}
        {#if canWrite && selectedDistinctRowUids.length > 0}
          <button
            type="button"
            class="nk-btn-ghost nk-grid-ctx-btn"
            disabled={busy || localBusy}
            data-testid="grid-duplicate-rows-btn"
            onclick={() => void handleDuplicateSelectedRows()}
          >
            <span>{ft("tables.grid.duplicate_rows")}</span>
          </button>
          <button
            type="button"
            class="nk-btn-ghost nk-grid-ctx-btn nk-grid-ctx-danger"
            disabled={busy || localBusy}
            data-testid="grid-delete-rows-btn"
            onclick={() => void handleDeleteSelectedRows()}
          >
            <Icon name="trash" size={14} />
            <span>{ft("tables.grid.delete_rows")}</span>
          </button>
        {/if}
        {#if selectedDistinctRowUids.length > 0}
          <button
            type="button"
            class="nk-btn-ghost nk-grid-ctx-btn"
            data-testid="grid-hide-rows-btn"
            onclick={handleHideSelectedRows}
          >
            <Icon name="eye-off" size={14} />
            <span>{ft("tables.grid.hide_rows")}</span>
          </button>
        {/if}
        {#if hiddenRowUids.length > 0}
          <button
            type="button"
            class="nk-btn-ghost nk-grid-ctx-btn"
            data-testid="grid-unhide-rows-btn"
            onclick={handleUnhideAllRows}
          >
            <Icon name="eye" size={14} />
            <span>{ft("tables.grid.unhide_rows", { count: hiddenRowUids.length })}</span>
          </button>
        {/if}
      </div>
      {#if fullscreen}
        <button
          type="button"
          class="nk-btn-ghost nk-grid-ctx-btn"
          data-testid="grid-fullscreen-btn"
          onclick={toggleFullscreen}
        >
          <Icon name="minimize" size={14} />
          <span>{ft("tables.grid.fullscreen_exit")}</span>
        </button>
      {/if}
    </div>
  {/if}

  <!-- Status Footer (hidden on empty tables for clean canvas) -->
  {#if visibleRecords.length > 0}
    <div class="nk-grid-statusbar" data-testid="grid-statusbar">
      <span class="nk-muted" data-testid="grid-selection-status">
        {ft("tables.grid.selection_summary", { cells: selectedCellCount })}
      </span>
      <div class="nk-row">
        <span class="nk-muted" data-testid="grid-render-stats">
          {ft("tables.grid.stats_rendered", {
            rows: renderedRows.length,
            totalRows: totalRecordCount ?? visibleRecords.length,
          })}
        </span>
        {#if hasMore && onLoadMore}
          <button
            type="button"
            class="nk-button nk-grid-btn"
            disabled={busy || localBusy}
            data-testid="grid-load-more-btn"
            onclick={() => void onLoadMore?.()}
          >
            {ft("tables.grid.load_more_pages")}
          </button>
        {/if}
      </div>
    </div>
  {/if}

  <!-- Right-Click Context Menu for Columns & Rows -->
  {#if contextMenu?.kind === "col" && ctxColField}
    <div
      bind:this={contextMenuEl}
      class="nk-grid-ctx-menu liquid-glass-menu nk-popover-card nk-materialize"
      style={`left: ${contextMenu.x}px; top: ${contextMenu.y}px;`}
      role="menu"
      tabindex={-1}
      aria-label={ft("tables.grid.ctx_menu_col_label")}
      data-testid="grid-col-context-menu"
      oncontextmenu={(ev) => ev.preventDefault()}
    >
      {#if canWrite && onRenameField}
        <button
          type="button"
          role="menuitem"
          class="nk-grid-ctx-item"
          disabled={busy || localBusy}
          data-testid="grid-col-ctx-rename"
          onclick={() => {
            const target = ctxColField;
            closeContextMenu(false);
            void startHeaderRename(target);
          }}
        >
          <Icon name="edit" size={14} />
          <span>{ft("tables.grid.rename_col_btn")}</span>
        </button>
      {/if}
      {#if canWrite && onAddField}
        <button
          type="button"
          role="menuitem"
          class="nk-grid-ctx-item"
          disabled={busy || localBusy}
          data-testid="grid-col-ctx-duplicate"
          onclick={() => {
            const target = ctxColField;
            closeContextMenu(false);
            void handleDuplicateColumn(target);
          }}
        >
          <Icon name="copy" size={14} />
          <span>{ft("tables.grid.col_duplicate")}</span>
        </button>
      {/if}
      <button
        type="button"
        role="menuitem"
        class="nk-grid-ctx-item"
        data-testid="grid-col-ctx-hide"
        onclick={() => {
          const uid = ctxColField.field_uid;
          closeContextMenu(false);
          toggleFieldVisibility(uid);
          sel.selectedFieldUids = new Set();
        }}
      >
        <Icon name="eye-off" size={14} />
        <span>{ft("tables.grid.hide_col_btn")}</span>
      </button>
      {#if canWrite && onSetPrimaryField && !ctxColField.is_primary && !READONLY_FIELD_TYPES.has(ctxColField.field_type)}
        <button
          type="button"
          role="menuitem"
          class="nk-grid-ctx-item"
          disabled={busy || localBusy}
          data-testid="grid-col-ctx-set-primary"
          onclick={() => {
            const uid = ctxColField.field_uid;
            closeContextMenu(false);
            void onSetPrimaryField(uid);
          }}
        >
          <Icon name="star" size={14} />
          <span>{ft("tables.field.set_primary_action")}</span>
        </button>
      {/if}
      {#if canWrite && onDeleteField}
        <div class="nk-grid-ctx-divider" role="separator"></div>
        <button
          type="button"
          role="menuitem"
          class="nk-grid-ctx-item is-danger"
          disabled={ctxColField.is_primary || busy || localBusy}
          title={ctxColField.is_primary ? ft("tables.field.primary_cannot_delete_hint") : undefined}
          data-testid="grid-col-ctx-delete"
          onclick={() => {
            if (ctxColField.is_primary) return;
            const target = ctxColField;
            closeContextMenu(false);
            void handleDeleteColumn(target);
          }}
        >
          <Icon name="trash" size={14} />
          <span>{ft("tables.grid.delete_col_btn")}</span>
        </button>
      {/if}
    </div>
  {:else if contextMenu?.kind === "row" && ctxRowRecord}
    <div
      bind:this={contextMenuEl}
      class="nk-grid-ctx-menu liquid-glass-menu nk-popover-card nk-materialize"
      style={`left: ${contextMenu.x}px; top: ${contextMenu.y}px;`}
      role="menu"
      tabindex={-1}
      aria-label={ft("tables.grid.ctx_menu_row_label")}
      data-testid="grid-row-context-menu"
      oncontextmenu={(ev) => ev.preventDefault()}
    >
      {#if canWrite && firstEditableFieldUid}
        <button
          type="button"
          role="menuitem"
          class="nk-grid-ctx-item"
          disabled={busy || localBusy}
          data-testid="grid-row-ctx-edit"
          onclick={() => {
            const rUid = ctxRowRecord.record_uid;
            const fUid = firstEditableFieldUid;
            closeContextMenu(false);
            if (fUid) {
              selectSingleCell(rUid, fUid);
              void startEditing(rUid, fUid);
            }
          }}
        >
          <Icon name="edit" size={14} />
          <span>{ft("tables.grid.edit_row_btn")}</span>
        </button>
      {/if}
      {#if onOpenRecordDetail}
        <button
          type="button"
          role="menuitem"
          class="nk-grid-ctx-item"
          data-testid="grid-row-ctx-detail"
          onclick={() => {
            const rUid = ctxRowRecord.record_uid;
            closeContextMenu(false);
            onOpenRecordDetail(rUid);
          }}
        >
          <Icon name="panel-right" size={14} />
          <span>{ft("tables.detail.open_btn")}</span>
        </button>
      {/if}
      {#if canWrite}
        <button
          type="button"
          role="menuitem"
          class="nk-grid-ctx-item"
          disabled={busy || localBusy}
          data-testid="grid-row-ctx-duplicate"
          onclick={() => {
            closeContextMenu(false);
            void handleDuplicateSelectedRows();
          }}
        >
          <Icon name="copy" size={14} />
          <span>{ft("tables.grid.duplicate_rows")}</span>
        </button>
      {/if}
      <button
        type="button"
        role="menuitem"
        class="nk-grid-ctx-item"
        data-testid="grid-row-ctx-hide"
        onclick={() => {
          closeContextMenu(false);
          handleHideSelectedRows();
        }}
      >
        <Icon name="eye-off" size={14} />
        <span>{ft("tables.grid.hide_rows")}</span>
      </button>
      {#if canWrite}
        <div class="nk-grid-ctx-divider" role="separator"></div>
        <button
          type="button"
          role="menuitem"
          class="nk-grid-ctx-item is-danger"
          disabled={busy || localBusy}
          data-testid="grid-row-ctx-delete"
          onclick={() => {
            closeContextMenu(false);
            void handleDeleteSelectedRows();
          }}
        >
          <Icon name="trash" size={14} />
          <span>{ft("tables.grid.delete_rows")}</span>
        </button>
      {/if}
    </div>
  {/if}
</div>

<style>
  .nk-grid-shell {
    display: flex;
    flex-direction: column;
    flex: 1 1 auto;
    min-width: 0;
    min-height: 0;
    max-width: 100%;
    background: transparent;
    border: 1px solid var(--nk-hairline, var(--nk-border));
    border-radius: var(--nk-radius-lg, 16px);
    padding: 0.5rem;
    gap: 0.4rem;
  }

  .nk-grid-shell.is-frameless {
    border: none;
    border-radius: 0;
    padding: 0;
    gap: 0;
    background: transparent;
  }

  .nk-grid-shell.is-fullscreen {
    position: fixed;
    inset: 0;
    z-index: 120;
    border-radius: 0;
    background: var(--nk-surface-elevated);
    backdrop-filter: blur(22px) saturate(150%);
    -webkit-backdrop-filter: blur(22px) saturate(150%);
    padding: 0.5rem 0.75rem;
    gap: 0.4rem;
  }

  .nk-grid-toolbar {
    display: flex;
    flex-wrap: wrap;
    justify-content: space-between;
    align-items: center;
    gap: 0.4rem;
    padding-bottom: 0.45rem;
    border-bottom: 1px solid var(--nk-hairline, var(--nk-border));
  }

  .nk-grid-context-bar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 0.4rem;
    padding: 0.35rem 0.85rem;
    background: var(--nk-accent-soft, rgba(29, 127, 112, 0.08));
    border-top: 1px solid var(--nk-hairline, var(--nk-border));
  }

  .nk-grid-ctx-btn {
    padding: 0.22rem 0.5rem;
    font-size: 0.8rem;
    gap: 0.25rem;
  }

  .nk-grid-ctx-danger {
    color: var(--nk-danger);
  }

  .nk-grid-ctx-hint {
    font-size: 0.78rem;
    margin-left: 0.2rem;
  }

  .nk-grid-btn {
    padding: 0.28rem 0.55rem;
    font-size: 0.82rem;
  }

  .nk-grid-select {
    width: auto;
    padding: 0.28rem 0.45rem;
    font-size: 0.82rem;
  }

  .nk-grid-compact-input {
    width: 11rem;
    padding: 0.28rem 0.5rem;
    font-size: 0.82rem;
  }

  .nk-grid-notice {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.5rem;
    padding: 0.4rem 0.95rem;
    background: var(--nk-surface-subtle);
    border-bottom: 1px solid var(--nk-hairline, var(--nk-border));
    font-size: 0.84rem;
  }

  .nk-grid-panel {
    padding: 0.65rem 0.95rem;
    border-bottom: 1px solid var(--nk-hairline, var(--nk-border));
    background: var(--nk-surface-subtle);
  }

  .nk-grid-col-list {
    display: flex;
    flex-direction: column;
    gap: 0.35rem;
    max-height: 14rem;
    overflow-y: auto;
  }

  .nk-grid-col-item {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 0.4rem;
    padding: 0.38rem 0.6rem;
    background: var(--nk-surface-subtle);
    border: 1px solid var(--nk-hairline, var(--nk-border));
    border-radius: 8px;
    font-size: 0.84rem;
  }

  .nk-grid-viewport {
    position: relative;
    overflow: auto;
    width: 100%;
    max-width: 100%;
    min-width: 0;
    flex: 1 1 auto;
    height: clamp(360px, calc(100dvh - 325px), 840px);
    background: transparent;
    user-select: none;
  }

  .nk-grid-shell:not(.is-frameless) .nk-grid-viewport {
    border: 1px solid var(--nk-hairline, var(--nk-border));
    border-radius: 10px;
  }

  .nk-grid-shell.is-fullscreen .nk-grid-viewport {
    flex: 1 1 auto;
    height: auto;
    min-height: 300px;
  }

  .nk-grid-canvas {
    position: relative;
    min-width: 100%;
  }

  .nk-grid-header-row {
    position: sticky;
    top: 0;
    z-index: 6;
    background: color-mix(in srgb, var(--nk-surface-elevated) 52%, transparent);
    backdrop-filter: blur(14px) saturate(140%);
    -webkit-backdrop-filter: blur(14px) saturate(140%);
  }

  .nk-grid-footer-row {
    position: sticky;
    bottom: 0;
    z-index: 5;
    background: color-mix(in srgb, var(--nk-surface-elevated) 52%, transparent);
    backdrop-filter: blur(14px) saturate(140%);
    -webkit-backdrop-filter: blur(14px) saturate(140%);
    border-top: 1px solid var(--nk-hairline, var(--nk-border));
  }

  .nk-grid-row {
    display: flex;
    align-items: stretch;
  }

  .nk-grid-header {
    height: 38px;
    border-bottom: 1px solid var(--nk-hairline, var(--nk-border));
  }

  .nk-grid-footer {
    height: 34px;
  }

  .nk-grid-body {
    position: relative;
  }

  .nk-grid-body-row {
    position: absolute;
    top: 0;
    left: 0;
    right: 0;
    border-bottom: 1px solid var(--nk-hairline, var(--nk-border));
    background: transparent;
    transition: background 90ms ease;
  }

  .nk-grid-body-row:hover {
    background: var(--nk-surface-hover);
  }

  .nk-grid-body-row.is-row-selected {
    background: var(--nk-accent-soft);
  }

  .nk-grid-sticky-left {
    position: sticky;
    left: 0;
    z-index: 4;
    display: flex;
    flex-shrink: 0;
    background: color-mix(in srgb, var(--nk-surface-elevated) 44%, transparent);
    backdrop-filter: blur(12px) saturate(135%);
    -webkit-backdrop-filter: blur(12px) saturate(135%);
    box-shadow: 1px 0 0 var(--nk-hairline, var(--nk-border));
  }

  .nk-grid-header-row .nk-grid-sticky-left,
  .nk-grid-footer-row .nk-grid-sticky-left {
    background: transparent;
    backdrop-filter: none;
    -webkit-backdrop-filter: none;
  }

  .nk-grid-scroll-pane {
    position: relative;
    flex-shrink: 0;
  }

  .nk-grid-corner-wrap {
    display: flex;
    flex-shrink: 0;
  }

  .nk-grid-corner-cell,
  .nk-grid-row-header {
    position: relative;
    display: flex;
    align-items: center;
    justify-content: center;
    width: 100%;
    height: 100%;
    flex-shrink: 0;
    border: none;
    border-right: 1px solid var(--nk-hairline, var(--nk-border));
    background: transparent;
    color: var(--nk-text-muted);
    font-size: 0.78rem;
    font-weight: 500;
    cursor: pointer;
  }

  .nk-grid-body-row .nk-grid-row-header {
    background: transparent;
    justify-content: flex-start;
    padding-left: 10px;
    padding-right: 40px;
  }

  .nk-grid-row-num {
    padding-right: 4px;
    font-variant-numeric: tabular-nums;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .nk-grid-row-actions {
    position: absolute;
    right: 2px;
    top: 50%;
    transform: translateY(-50%);
    display: inline-flex;
    align-items: center;
    gap: 1px;
  }

  .nk-grid-row-detail-btn,
  .nk-grid-row-delete-btn {
    width: 18px;
    height: 20px;
    padding: 0;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    border: 1px solid transparent;
    border-radius: 5px;
    background: transparent;
    color: var(--nk-text-muted);
    font-size: 0.75rem;
    line-height: 1;
    cursor: pointer;
    opacity: 0.55;
    transition: opacity 120ms ease, background 120ms ease, color 120ms ease, border-color 120ms ease;
  }

  .nk-grid-body-row:hover .nk-grid-row-detail-btn,
  .nk-grid-body-row:hover .nk-grid-row-delete-btn,
  .nk-grid-row-header.is-selected .nk-grid-row-detail-btn,
  .nk-grid-row-header.is-selected .nk-grid-row-delete-btn,
  .nk-grid-row-detail-btn:focus-visible,
  .nk-grid-row-delete-btn:focus-visible {
    opacity: 1;
    border-color: var(--nk-hairline, var(--nk-border));
    background: var(--nk-surface-subtle);
  }

  .nk-grid-row-detail-btn:hover {
    border-color: var(--nk-accent);
    color: var(--nk-accent);
  }

  .nk-grid-row-delete-btn:hover,
  .nk-grid-row-delete-btn:focus-visible {
    border-color: var(--nk-danger-border, var(--nk-danger));
    background: var(--nk-danger-bg, rgba(239, 68, 68, 0.14));
    color: var(--nk-danger, #dc2626);
  }

  .nk-grid-row-delete-btn:disabled {
    opacity: 0.35;
    cursor: not-allowed;
  }

  .nk-grid-row-header.is-selected {
    background: var(--nk-accent-soft);
    color: var(--nk-accent);
    font-weight: 600;
  }

  .nk-grid-col-header {
    position: relative;
    display: flex;
    align-items: center;
    gap: 0.3rem;
    padding: 0 0.65rem;
    border-right: 1px solid var(--nk-hairline, var(--nk-border));
    background: transparent;
    color: var(--nk-text-muted);
    font-weight: 600;
    font-size: 0.8rem;
    cursor: pointer;
    overflow: hidden;
  }

  .nk-grid-col-header:hover {
    color: var(--nk-text);
  }

  .nk-grid-col-header.is-selected {
    background: var(--nk-accent-soft);
    color: var(--nk-accent);
  }

  .nk-grid-add-col-header {
    position: absolute;
    top: 0;
    bottom: 0;
    display: flex;
    align-items: center;
    justify-content: center;
    background: transparent;
    border-right: 1px solid var(--nk-hairline, var(--nk-border));
  }

  .nk-grid-add-col-btn {
    width: 100%;
    height: 100%;
    border: none;
    background: transparent;
    color: var(--nk-text-muted);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    cursor: pointer;
    transition: background 120ms ease, color 120ms ease;
  }

  .nk-grid-add-col-btn:hover {
    background: var(--nk-accent-soft);
    color: var(--nk-accent);
  }

  .nk-grid-quick-col-form {
    display: flex;
    flex-direction: column;
    gap: 0.55rem;
  }

  .nk-grid-quick-col-title {
    font-size: 0.86rem;
    font-weight: 650;
    color: var(--nk-text);
  }

  .nk-grid-quick-col-foot {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.4rem;
    margin-top: 0.15rem;
  }

  .nk-grid-col-title {
    flex: 1 1 auto;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .nk-grid-ro-tag {
    font-size: 0.68rem;
    padding: 0.04rem 0.28rem;
    border-radius: 4px;
    background: var(--nk-surface-hover);
    color: var(--nk-text-muted);
    flex-shrink: 0;
  }

  .nk-grid-col-resizer {
    position: absolute;
    top: 0;
    right: 0;
    bottom: 0;
    width: 6px;
    z-index: 2;
    padding: 0;
    border: none;
    background: transparent;
    cursor: col-resize;
    touch-action: none;
  }

  .nk-grid-col-resizer:hover {
    background: var(--nk-accent);
  }

  .nk-grid-cell {
    position: relative;
    display: flex;
    align-items: center;
    padding: 0 0.65rem;
    border-right: 1px solid var(--nk-hairline, var(--nk-border));
    font-size: 0.875rem;
    color: var(--nk-text);
    overflow: hidden;
    cursor: cell;
    background: inherit;
  }

  .nk-grid-cell.is-virtual-col,
  .nk-grid-col-header.is-virtual-col,
  .nk-grid-summary-cell.is-virtual-col {
    position: absolute;
    top: 0;
    bottom: 0;
  }

  .nk-grid-cell.is-frozen,
  .nk-grid-col-header.is-frozen,
  .nk-grid-summary-cell.is-frozen {
    flex-shrink: 0;
  }

  .nk-grid-cell.is-readonly {
    background: var(--nk-surface-subtle);
    color: var(--nk-text-muted);
  }

  .nk-grid-cell.is-selected {
    background: var(--nk-accent-soft, rgba(29, 127, 112, 0.1));
  }

  .nk-grid-cell.is-fill-preview {
    outline: 1px dashed var(--nk-accent);
    outline-offset: -1px;
  }

  .nk-grid-cell.is-focused {
    outline: 2px solid var(--nk-accent);
    outline-offset: -2px;
    z-index: 2;
  }

  .nk-grid-cell-text {
    display: block;
    width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .nk-grid-cell-badge {
    display: inline-flex;
    align-items: center;
    padding: 0.08rem 0.42rem;
    border-radius: 4px;
    font-size: 0.78rem;
    font-weight: 600;
    max-width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .nk-grid-cell-redacted {
    background: var(--nk-surface-subtle);
    border: 1px solid var(--nk-hairline, var(--nk-border));
    color: var(--nk-text-muted);
  }

  .nk-grid-cell-error {
    background: var(--nk-danger-bg, #fff0f0);
    border: 1px solid var(--nk-danger-border, #f5c2c2);
    color: var(--nk-danger, #c83232);
  }

  .nk-grid-cell-computed {
    display: inline-flex;
    align-items: center;
    gap: 0.3rem;
    min-width: 0;
    max-width: 100%;
    overflow: hidden;
  }

  .nk-grid-cell-computed .nk-grid-cell-text {
    width: auto;
    min-width: 0;
    flex: 0 1 auto;
  }

  .nk-grid-cell-stale {
    background: var(--nk-warning-bg, #fef3c7);
    border: 1px solid var(--nk-warning-border, #fcd34d);
    color: var(--nk-warning, #92400e);
    flex-shrink: 0;
  }

  .nk-grid-cell-last-valid {
    background: var(--nk-accent-soft);
    border: 1px solid color-mix(in srgb, var(--nk-accent) 40%, transparent);
    color: var(--nk-accent);
    flex-shrink: 0;
  }

  .nk-grid-cell.is-wrap .nk-grid-cell-text {
    white-space: pre-wrap;
    word-break: break-word;
    line-height: 1.35;
  }

  .nk-grid-cell-editor {
    width: 100%;
    height: calc(100% - 4px);
    padding: 0 0.4rem;
    border: 1.5px solid var(--nk-accent);
    border-radius: 5px;
    font: inherit;
    background: var(--nk-surface-elevated);
    color: var(--nk-text);
    user-select: text;
    -webkit-user-select: text;
    cursor: text;
  }

  .nk-grid-cell-select {
    cursor: pointer;
  }

  .nk-grid-fill-handle {
    position: absolute;
    right: -1px;
    bottom: -1px;
    width: 8px;
    height: 8px;
    padding: 0;
    border: 1px solid var(--nk-surface-elevated);
    background: var(--nk-accent);
    cursor: crosshair;
    z-index: 3;
    touch-action: none;
  }

  .nk-grid-checkbox-wrap {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 100%;
    height: 100%;
    cursor: pointer;
  }

  .nk-grid-checkbox {
    width: 16px;
    height: 16px;
    accent-color: var(--nk-accent);
    cursor: pointer;
    margin: 0;
  }

  .nk-grid-status-pill {
    display: inline-flex;
    align-items: center;
    gap: 0.35rem;
    padding: 0.14rem 0.55rem;
    border-radius: 9999px;
    font-size: 0.78rem;
    font-weight: 600;
    background: color-mix(in srgb, var(--nk-pill-dot, var(--nk-accent)) 14%, transparent);
    color: var(--nk-text);
    max-width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .nk-grid-status-dot {
    width: 7px;
    height: 7px;
    border-radius: 9999px;
    background: var(--nk-pill-dot, var(--nk-accent));
    flex-shrink: 0;
  }

  .nk-grid-quick-add-wrap {
    position: relative;
    border-bottom: 1px solid var(--nk-hairline, var(--nk-border));
    background: color-mix(in srgb, var(--nk-surface-subtle) 55%, transparent);
  }

  .nk-grid-quick-add-row {
    position: relative;
    height: 42px;
    display: flex;
    align-items: stretch;
  }

  .nk-grid-qa-header {
    justify-content: center;
    gap: 0.18rem;
    padding: 0 0.2rem;
  }

  .nk-grid-qa-clear-btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 22px;
    height: 22px;
    padding: 0;
    border: 1px solid var(--nk-hairline, var(--nk-border));
    border-radius: 5px;
    background: var(--nk-surface-subtle);
    color: var(--nk-text-muted);
    font-size: 0.72rem;
    line-height: 1;
    cursor: pointer;
    transition: background 120ms ease, color 120ms ease, border-color 120ms ease;
  }

  .nk-grid-qa-clear-btn:hover:not(:disabled),
  .nk-grid-qa-clear-btn:focus-visible:not(:disabled) {
    border-color: var(--nk-danger-border, var(--nk-danger));
    background: var(--nk-danger-bg, rgba(239, 68, 68, 0.14));
    color: var(--nk-danger, #dc2626);
  }

  .nk-grid-qa-clear-btn:disabled {
    opacity: 0.4;
    cursor: not-allowed;
  }

  .nk-grid-qa-plus-btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 26px;
    height: 26px;
    border: none;
    border-radius: 6px;
    background: transparent;
    color: var(--nk-text-muted);
    cursor: pointer;
    transition: background 120ms ease, color 120ms ease;
  }

  .nk-grid-qa-plus-btn:hover:not(:disabled) {
    background: var(--nk-accent-soft);
    color: var(--nk-accent);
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

  .nk-grid-qa-cell {
    padding: 0 0.35rem;
    cursor: text;
  }

  .nk-grid-qa-input,
  .nk-grid-qa-select {
    width: 100%;
    height: 32px;
    padding: 0 0.45rem;
    border: 1px solid transparent;
    border-radius: 6px;
    background: transparent;
    color: var(--nk-text);
    font: inherit;
    font-size: 0.86rem;
    user-select: text;
    -webkit-user-select: text;
    transition: background 120ms ease, border-color 120ms ease;
  }

  .nk-grid-qa-input::placeholder {
    color: var(--nk-text-muted);
    opacity: 0.72;
  }

  .nk-grid-qa-input:hover,
  .nk-grid-qa-select:hover {
    background: var(--nk-surface-hover);
  }

  .nk-grid-qa-input:focus,
  .nk-grid-qa-select:focus {
    outline: none;
    background: var(--nk-surface-elevated);
    border-color: var(--nk-accent);
  }

  .nk-grid-qa-select {
    cursor: pointer;
    color: var(--nk-text-muted);
  }

  .nk-grid-qa-ro {
    color: var(--nk-text-muted);
    opacity: 0.5;
    padding-left: 0.4rem;
    font-size: 0.84rem;
  }

  .nk-grid-summary-cell {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.3rem;
    padding: 0 0.5rem;
    border-right: 1px solid var(--nk-hairline, var(--nk-border));
    font-size: 0.78rem;
    background: transparent;
    color: var(--nk-text-muted);
  }

  .nk-grid-summary-select {
    font: inherit;
    font-size: 0.74rem;
    padding: 0.08rem 0.2rem;
    border: 1px solid transparent;
    border-radius: 4px;
    background: transparent;
    color: var(--nk-text-muted);
    max-width: 5.5rem;
    cursor: pointer;
    opacity: 0.6;
    transition: opacity 120ms ease, border-color 120ms ease, background 120ms ease;
  }

  .nk-grid-summary-cell:hover .nk-grid-summary-select,
  .nk-grid-summary-select:focus-visible {
    opacity: 1;
    border-color: var(--nk-hairline, var(--nk-border));
    background: var(--nk-surface-elevated);
    color: var(--nk-text);
  }

  .nk-grid-summary-value {
    font-weight: 600;
    color: var(--nk-text);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-variant-numeric: tabular-nums;
  }

  /* Accessible translucent conditional formatting tones (dark & light) */
  .nk-cf-success {
    background: var(--nk-success-bg, rgba(34, 197, 94, 0.16));
    color: var(--nk-success, #16a34a);
  }

  .nk-cf-warning {
    background: var(--nk-warning-bg, rgba(245, 158, 11, 0.16));
    color: var(--nk-warning, #d97706);
  }

  .nk-cf-danger {
    background: var(--nk-danger-bg, rgba(239, 68, 68, 0.16));
    color: var(--nk-danger, #dc2626);
  }

  .nk-cf-info {
    background: var(--nk-accent-soft, rgba(56, 189, 248, 0.16));
    color: var(--nk-accent);
  }

  .nk-cf-pill {
    display: inline-block;
    padding: 0.05rem 0.4rem;
    border-radius: 6px;
    font-size: 0.78rem;
  }

  .nk-grid-statusbar {
    display: flex;
    flex-wrap: wrap;
    justify-content: space-between;
    align-items: center;
    gap: 0.5rem;
    font-size: 0.78rem;
    padding: 0.4rem 0.95rem;
    border-top: 1px solid var(--nk-hairline, var(--nk-border));
    background: transparent;
  }

  .nk-grid-modal-backdrop {
    position: fixed;
    inset: 0;
    z-index: 130;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 1rem;
  }

  .nk-grid-modal {
    width: min(46rem, 100%);
    max-height: 85vh;
    overflow-y: auto;
    border-radius: var(--nk-radius-xl, 22px);
    padding: 1.1rem 1.25rem;
  }

  .nk-grid-paste-issues {
    max-height: 14rem;
    overflow-y: auto;
    border: 1px solid var(--nk-hairline, var(--nk-border));
    border-radius: 6px;
    margin-bottom: 0.5rem;
  }

  .nk-grid-col-title.is-required::after {
    content: " *";
    color: var(--nk-danger, #c83232);
    font-weight: 700;
  }

  .nk-grid-col-header-actions {
    margin-left: auto;
    flex-shrink: 0;
    display: inline-flex;
    align-items: center;
    gap: 2px;
    padding-right: 2px;
  }

  .nk-grid-col-rename-btn,
  .nk-grid-col-delete-btn {
    flex-shrink: 0;
    width: 22px;
    height: 22px;
    padding: 0;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    border: 1px solid transparent;
    border-radius: 5px;
    background: transparent;
    color: var(--nk-text-muted);
    cursor: pointer;
    opacity: 0;
    transition: opacity 120ms ease, background 120ms ease, color 120ms ease;
  }

  .nk-grid-col-header:hover .nk-grid-col-rename-btn,
  .nk-grid-col-header:hover .nk-grid-col-delete-btn,
  .nk-grid-col-header:focus-within .nk-grid-col-rename-btn,
  .nk-grid-col-header:focus-within .nk-grid-col-delete-btn,
  .nk-grid-col-header.is-selected .nk-grid-col-rename-btn,
  .nk-grid-col-header.is-selected .nk-grid-col-delete-btn,
  .nk-grid-col-rename-btn:focus-visible,
  .nk-grid-col-delete-btn:focus-visible {
    opacity: 1;
  }

  .nk-grid-col-rename-btn:hover {
    background: var(--nk-accent-soft);
    color: var(--nk-accent);
  }

  .nk-grid-col-delete-btn:hover,
  .nk-grid-col-delete-btn:focus-visible {
    background: var(--nk-danger-bg, rgba(239, 68, 68, 0.14));
    color: var(--nk-danger, #dc2626);
  }

  .nk-grid-ctx-menu {
    position: fixed;
    z-index: 140;
    min-width: 11.5rem;
    max-width: 17.5rem;
    padding: 0.32rem;
    display: flex;
    flex-direction: column;
    gap: 0.08rem;
  }

  .nk-grid-ctx-divider {
    height: 1px;
    background: var(--nk-hairline, var(--nk-divider));
    margin: 0.25rem 0.2rem;
  }

  .nk-grid-ctx-item {
    font: inherit;
    width: 100%;
    display: flex;
    align-items: center;
    gap: 0.5rem;
    padding: 0.44rem 0.6rem;
    border: none;
    border-radius: 0.5rem;
    background: transparent;
    color: var(--nk-text);
    font-size: 0.85rem;
    font-weight: 450;
    line-height: 1.3;
    text-align: left;
    cursor: pointer;
    transition: background 120ms ease, color 120ms ease;
  }

  .nk-grid-ctx-item:hover:not(:disabled),
  .nk-grid-ctx-item:focus-visible:not(:disabled) {
    background: var(--nk-surface-hover);
  }

  .nk-grid-ctx-item:disabled {
    opacity: 0.45;
    cursor: not-allowed;
  }

  .nk-grid-ctx-item.is-danger {
    color: var(--nk-danger);
  }

  .nk-grid-ctx-item.is-danger:hover:not(:disabled),
  .nk-grid-ctx-item.is-danger:focus-visible:not(:disabled) {
    background: var(--nk-danger-bg);
  }

  .nk-grid-col-rename-inline {
    width: 100%;
    min-width: 0;
    height: 28px;
    padding: 0 0.4rem;
    font-size: 0.82rem;
    font-weight: 600;
    user-select: text;
    -webkit-user-select: text;
    cursor: text;
  }

  .nk-grid-pending-wrap {
    position: relative;
    border-bottom: 1px solid var(--nk-accent);
    background: color-mix(in srgb, var(--nk-accent-soft) 55%, transparent);
  }

  .nk-grid-pending-row {
    position: relative;
    display: flex;
    align-items: stretch;
  }

  .nk-grid-pending-header {
    padding: 0 0.25rem;
  }

  .nk-grid-pending-actions {
    display: inline-flex;
    align-items: center;
    gap: 0.2rem;
  }

  .nk-grid-pending-action-btn {
    width: 22px;
    height: 22px;
    padding: 0;
    border: 1px solid var(--nk-hairline, var(--nk-border));
    border-radius: 5px;
    background: var(--nk-surface-elevated);
    color: var(--nk-text-muted);
    font-size: 0.72rem;
    line-height: 1;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    cursor: pointer;
  }

  .nk-grid-pending-action-btn.is-save {
    border-color: var(--nk-accent);
    background: var(--nk-accent);
    color: #fff;
  }

  .nk-grid-pending-cell {
    cursor: text;
  }

  .nk-grid-pending-placeholder {
    color: var(--nk-text-muted);
    opacity: 0.7;
    font-size: 0.84rem;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
</style>

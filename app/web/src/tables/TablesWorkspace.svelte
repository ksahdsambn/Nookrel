<script lang="ts">
  import { onMount, tick, type Component } from "svelte";
  import { apiRequest, getCsrfToken } from "../api/client";
  import type { Locale, MessageCatalog, MessageParams } from "../i18n/index";
  import { formatFeatureMessage, loadFeatureCatalog } from "../i18n/feature";
  import ActionMenu, { type ActionMenuItem } from "../ui/ActionMenu.svelte";
  import Icon from "../ui/Icon.svelte";
  import { liquidGlass, spotlight } from "../ui/liquidGlass";
  import Popover from "../ui/Popover.svelte";
  import SlideDrawer from "../ui/SlideDrawer.svelte";
  import ViewStateBanner from "../ui/ViewStateBanner.svelte";
  import FilterSortGroupBar from "./FilterSortGroupBar.svelte";
  import SavedViewsBar from "./SavedViewsBar.svelte";
  import { formatTableApiError } from "./tableErrorFormat";
  import { TableLeaseController } from "./tableLease.svelte";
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
  import type {
    CreateRelationResponse,
    DerivedFieldKind,
    FieldAggregateSummary,
    FieldDef,
    FilterGroup,
    FormSubmissionReceipt,
    GroupLevelSpec,
    RecordGroupBucket,
    RecordItem,
    RecordItem as SharedRecordItem,
    RecordQueryResult,
    RelationCardinality,
    RollupOp,
    SortSpec,
    TableViewScope,
    TableViewSummary,
    TableViewType,
  } from "./types";
  import VirtualTableGrid, {
    type GridBatchOp,
    type GridControlsState,
    type GridLayoutConfig,
  } from "./VirtualTableGrid.svelte";

  type Translator = (id: string, params?: MessageParams) => string;

  interface TableSummary {
    table_uid: string;
    project_uid: string;
    name: string;
    description: string;
    primary_field_uid: string;
    schema_version: number;
    field_count: number;
    record_count: number;
  }

  interface SensitiveColumnPolicy {
    enabled: boolean;
    classification?: string;
    allow_view_roles?: string[];
    allow_edit_roles?: string[];
    allow_export_roles?: string[];
    view_roles?: string[];
    edit_roles?: string[];
    export_roles?: string[];
    allow_outbound?: boolean;
    allow_model?: boolean;
    allow_agent?: boolean;
  }

  interface ConversionSample {
    record_uid: string;
    old_value: unknown;
    new_value?: unknown;
    status: string;
    reason?: string | null;
  }

  interface TypeConversionPreview {
    field_uid?: string;
    from_type?: string;
    to_type?: string;
    ok_count?: number;
    success_count?: number;
    lossy_count: number;
    failed_count: number;
    total_non_empty?: number;
    non_empty_count?: number;
    samples: ConversionSample[];
  }

  interface FieldDependencyItem {
    dep_uid?: string;
    field_uid?: string;
    consumer_kind: string;
    consumer_uid: string;
    consumer_name?: string;
    consumer_label?: string;
    detail?: string | null;
    created_at_ms?: number;
  }

  interface FieldDeletePreview {
    field_uid: string;
    field_name?: string;
    is_primary?: boolean;
    non_empty_record_count: number;
    dependencies: FieldDependencyItem[];
    replacement_candidates?: string[];
    can_delete_directly?: boolean;
  }

  interface CurrencyValue {
    amount: string;
    currency: string;
  }

  interface SelectOption {
    id: string;
    label: string;
    color?: string;
    order?: number;
  }

  interface OptionImpactPreview {
    field_uid: string;
    option_id: string;
    option_label?: string;
    affected_record_count: number;
    sample_record_uids: string[];
  }

  interface CurrencyAggregateResult {
    sums_by_currency: Record<string, string>;
    grand_total: CurrencyValue | null;
    mixed_currencies: boolean;
    error_code: string | null;
  }

  interface ReferenceCandidate {
    uid: string;
    label: string;
    kind: string;
  }

  interface ResolvedReferenceValue {
    ref_uid: string;
    stale: boolean;
    label?: string;
    kind?: string;
  }

  interface TableDetail {
    table_uid: string;
    project_uid: string;
    name: string;
    description: string;
    primary_field_uid: string;
    schema_version: number;
    record_count: number;
    fields: FieldDef[];
  }

  interface RecordPage {
    table_uid: string;
    schema_version: number;
    records: RecordItem[];
    next_cursor: string | null;
    has_more: boolean;
  }

  let {
    t,
    locale = "zh-CN",
    userUid = "",
    projectUid,
    canWrite = true,
    isProjectAdmin = false,
    initialTableUid = null,
    initialRecordUid = null,
    initialWorkbookUid = null,
    returnPath = null,
    returnKind = null,
    onNavigate,
    onReturnToOrigin,
    onOpenTask,
  }: {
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
  } = $props();

  let featCatalog = $state.raw<MessageCatalog>({});
  const ft = (id: string, params?: MessageParams): string =>
    formatFeatureMessage(locale, featCatalog, t, id, params);

  $effect(() => {
    const loc = locale;
    void loadFeatureCatalog("tables", loc).then((cat) => {
      featCatalog = cat;
    });
  });

  let tables = $state<TableSummary[]>([]);
  // T082 Workbooks list & strict lazy loader (never imported unless a workbook is opened!)
  interface WorkbookListItem {
    workbook_uid: string;
    name: string;
    current_version: number;
    sheet_count: number;
    non_empty_cells: number;
  }
  let workbooksList = $state<WorkbookListItem[]>([]);
  let resourceTypeFilter = $state<"all" | "tables" | "workbooks">("all");
  let newWorkbookName = $state("");
  let activeWorkbookUid = $state<string | null>(null);
  let WorkbookEditorComp = $state<null | typeof import("../workbooks/WorkbookEditor.svelte").default>(null);
  let KanbanViewComp = $state<Component<any> | null>(null);
  let CalendarViewComp = $state<Component<any> | null>(null);
  let GalleryViewComp = $state<Component<any> | null>(null);
  let FormViewComp = $state<Component<any> | null>(null);
  let FormulaEditorModalComp = $state<Component<any> | null>(null);
  let BatchUpdateModalComp = $state<Component<any> | null>(null);
  let RecordDetailDrawerComp = $state<Component<any> | null>(null);
  let aiBlueprintOpen = $state(false);
  let AiBlueprintComp = $state<Component<any> | null>(null);
  let sampleDrawerOpen = $state(false);
  let SampleDrawerComp = $state<Component<any> | null>(null);
  let aiTableOpsOpen = $state(false);
  let AiTableOpsComp = $state<Component<any> | null>(null);
  let aiAutofillOpen = $state(false);
  let AiAutofillComp = $state<Component<any> | null>(null);

  function toggleAiBlueprint(): void {
    aiBlueprintOpen = !aiBlueprintOpen;
    if (aiBlueprintOpen && !AiBlueprintComp) {
      void import("../ai/AiTableBlueprintModal.svelte").then((m) => {
        AiBlueprintComp = m.default;
      });
    }
  }

  function toggleSampleDrawer(): void {
    sampleDrawerOpen = !sampleDrawerOpen;
    if (sampleDrawerOpen && !SampleDrawerComp) {
      void import("../ai/TableSampleRecordsDrawer.svelte").then((m) => {
        SampleDrawerComp = m.default;
      });
    }
  }

  function toggleAiTableOps(): void {
    aiTableOpsOpen = !aiTableOpsOpen;
    if (aiTableOpsOpen && !AiTableOpsComp) {
      void import("../ai/AiTableOpsPanel.svelte").then((m) => {
        AiTableOpsComp = m.default;
      });
    }
  }

  function toggleAiAutofill(): void {
    aiAutofillOpen = !aiAutofillOpen;
    if (aiAutofillOpen && !AiAutofillComp) {
      void import("../ai/AiAutofillPanel.svelte").then((m) => {
        AiAutofillComp = m.default;
      });
    }
  }
  let activeTable = $state<TableDetail | null>(null);
  let lastExportResult = $state<{
    format: string;
    row_count: number;
    conversion_notes: string[];
    workbook_uid: string | null;
  } | null>(null);

  function decodeHexToUint8Array(hex: string): Uint8Array {
    const clean = hex.trim();
    const len = Math.floor(clean.length / 2);
    const out = new Uint8Array(len);
    for (let i = 0; i < len; i += 1) {
      out[i] = Number.parseInt(clean.slice(i * 2, i * 2 + 2), 16) || 0;
    }
    return out;
  }

  function triggerBlobDownload(blob: Blob, filename: string): void {
    if (typeof document === "undefined" || typeof URL.createObjectURL !== "function") return;
    const href = URL.createObjectURL(blob);
    const link = document.createElement("a");
    link.href = href;
    link.download = filename;
    document.body.appendChild(link);
    link.click();
    link.remove();
    URL.revokeObjectURL(href);
  }

  async function runAuthorizedExport(format: "csv" | "xlsx" | "workbook"): Promise<void> {
    if (!activeTable) return;
    errorMsg = null;
    try {
      const exportLocale = document.documentElement.lang === "en" ? "en" : "zh-CN";
      const res = await apiRequest<{
        format: string;
        row_count: number;
        conversion_notes: string[];
        workbook_uid: string | null;
        csv_content?: string | null;
        xlsx_hex?: string | null;
      }>(`/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(activeTable.table_uid)}/export`, {
        method: "POST",
        csrf: true,
        body: {
          format,
          scope: "full_authorized",
          expand_relations: true,
          locale: exportLocale,
        },
      });
      lastExportResult = res;
      const safeName = (activeTable.name || activeTable.table_uid).replace(/[^a-zA-Z0-9_\u4e00-\u9fff-]+/g, "_");
      if (typeof res.csv_content === "string" && res.csv_content.length > 0) {
        triggerBlobDownload(
          new Blob([res.csv_content], { type: "text/csv;charset=utf-8" }),
          `${safeName}.csv`,
        );
      } else if (typeof res.xlsx_hex === "string" && res.xlsx_hex.length > 0) {
        const bytes = decodeHexToUint8Array(res.xlsx_hex);
        triggerBlobDownload(
          new Blob([bytes as BlobPart], {
            type: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
          }),
          `${safeName}.xlsx`,
        );
      }
      if (format === "workbook") {
        await loadWorkbooks();
      }
    } catch (e) {
      errorMsg = e instanceof Error ? e.message : String(e);
    }
  }
  let records = $state.raw<RecordItem[]>([]);
  let nextCursor = $state<string | null>(null);
  let hasMore = $state(false);
  let loading = $state(true);
  let busy = $state(false);
  let loadingMoreRecords = $state(false);
  let recordsViewMode = $state<"grid" | "classic" | "kanban" | "calendar" | "gallery" | "form">("grid");
  let gridLayout = $state<Partial<GridLayoutConfig> | null>(null);
  let layoutSaveTimer: ReturnType<typeof setTimeout> | null = null;
  let pendingLayoutSave: { tableUid: string; layout: GridLayoutConfig } | null = null;
  let errorMsg = $state<string | null>(null);
  let infoMsg = $state<string | null>(null);

  // T069 Filter Condition Groups, Multi-Level Sort & Nested Grouping state
  let activeFilter = $state<FilterGroup>({ logic: "and", nodes: [] });
  let activeSorts = $state<SortSpec[]>([]);
  let activeGroups = $state<GroupLevelSpec[]>([]);
  let queryGroupsResult = $state<RecordGroupBucket[]>([]);
  let queryTotalsResult = $state<FieldAggregateSummary[]>([]);
  let queryTotalMatched = $state<number | null>(null);

  // T071 Personal & Shared Saved Views state
  let savedViews = $state<TableViewSummary[]>([]);
  let activeViewUid = $state<string | null>(null);
  const activeSavedView = $derived(
    savedViews.find((v) => v.view_uid === activeViewUid) ?? null,
  );

  // T072 Kanban View state
  let activeKanbanGroupByFieldUid = $state<string>("");
  let kanbanRefreshSeq = $state(0);

  // T073 Calendar View state
  let activeCalendarStartFieldUid = $state<string>("");
  let activeCalendarEndFieldUid = $state<string>("");
  let activeCalendarMode = $state<"month" | "week">("month");
  let calendarRefreshSeq = $state(0);

  // T074 Gallery & Form View state
  let galleryRefreshSeq = $state(0);

  // T070 Frozen-Snapshot Batch Update state
  let batchModalOpen = $state(false);
  let selectedGridRecordUids = $state<string[]>([]);
  const currentPageRecordUids = $derived(records.map((r) => r.record_uid));

  function handleGridSelectionChange(uids: string[]): void {
    selectedGridRecordUids = uids;
  }

  function openBatchUpdateModal(): void {
    if (!activeTable || !canWrite) return;
    batchModalOpen = true;
  }

  function closeBatchUpdateModal(): void {
    batchModalOpen = false;
  }

  async function handleBatchJobCompleted(): Promise<void> {
    if (!activeTable) return;
    const limit = Math.min(200, Math.max(50, records.length));
    await loadActiveRecords(activeTable.table_uid, null, false, limit);
    void refreshCurrencyAggregates(activeTable);
    kanbanRefreshSeq += 1;
    calendarRefreshSeq += 1;
    galleryRefreshSeq += 1;
  }

  function hasFilterConditions(group: FilterGroup): boolean {
    for (const node of group.nodes) {
      if (node.kind === "condition") return true;
      if (hasFilterConditions(node)) return true;
    }
    return false;
  }

  function hasActiveQuery(): boolean {
    return hasFilterConditions(activeFilter) || activeSorts.length > 0 || activeGroups.length > 0;
  }

  function resetQueryState(): void {
    activeFilter = { logic: "and", nodes: [] };
    activeSorts = [];
    activeGroups = [];
    queryGroupsResult = [];
    queryTotalsResult = [];
    queryTotalMatched = null;
  }

  function cloneFilterGroupSafe(group: FilterGroup | null | undefined): FilterGroup {
    if (!group || !Array.isArray(group.nodes)) {
      return { logic: "and", nodes: [] };
    }
    return {
      logic: group.logic === "or" ? "or" : "and",
      nodes: group.nodes.map((node) => {
        if (node.kind === "condition") {
          return {
            kind: "condition",
            field_uid: node.field_uid,
            operator: node.operator,
            value: node.value ?? null,
            values: Array.isArray(node.values) ? [...node.values] : [],
            relative_date: node.relative_date ?? null,
          };
        }
        const child = cloneFilterGroupSafe(node);
        return { kind: "group", logic: child.logic, nodes: child.nodes };
      }),
    };
  }

  function applySavedViewConfig(view: TableViewSummary | null): void {
    if (!view) {
      resetQueryState();
      activeKanbanGroupByFieldUid = "";
      activeCalendarStartFieldUid = "";
      activeCalendarEndFieldUid = "";
      activeCalendarMode = "month";
      if (
        recordsViewMode === "kanban" ||
        recordsViewMode === "calendar" ||
        recordsViewMode === "gallery" ||
        recordsViewMode === "form"
      ) {
        recordsViewMode = "grid";
      }
      return;
    }
    activeFilter = cloneFilterGroupSafe(view.config?.filter);
    activeSorts = Array.isArray(view.config?.sorts)
      ? view.config.sorts.map((s) => ({ ...s }))
      : [];
    activeGroups = Array.isArray(view.config?.groups)
      ? view.config.groups.map((g) => ({ ...g }))
      : [];
    queryGroupsResult = [];
    queryTotalsResult = [];
    queryTotalMatched = null;
    if (view.view_type === "kanban") {
      activeKanbanGroupByFieldUid = view.config?.kanban?.group_by_field_uid ?? "";
      activeCalendarStartFieldUid = "";
      activeCalendarEndFieldUid = "";
      activeCalendarMode = "month";
      recordsViewMode = "kanban";
    } else if (view.view_type === "calendar") {
      activeKanbanGroupByFieldUid = "";
      activeCalendarStartFieldUid = view.config?.calendar?.start_field_uid ?? "";
      activeCalendarEndFieldUid = view.config?.calendar?.end_field_uid ?? "";
      activeCalendarMode = view.config?.calendar?.default_mode === "week" ? "week" : "month";
      recordsViewMode = "calendar";
    } else if (view.view_type === "gallery") {
      activeKanbanGroupByFieldUid = "";
      activeCalendarStartFieldUid = "";
      activeCalendarEndFieldUid = "";
      activeCalendarMode = "month";
      recordsViewMode = "gallery";
    } else if (view.view_type === "form") {
      activeKanbanGroupByFieldUid = "";
      activeCalendarStartFieldUid = "";
      activeCalendarEndFieldUid = "";
      activeCalendarMode = "month";
      recordsViewMode = "form";
    } else {
      activeKanbanGroupByFieldUid = "";
      activeCalendarStartFieldUid = "";
      activeCalendarEndFieldUid = "";
      activeCalendarMode = "month";
      if (
        recordsViewMode === "kanban" ||
        recordsViewMode === "calendar" ||
        recordsViewMode === "gallery" ||
        recordsViewMode === "form"
      ) {
        recordsViewMode = "grid";
      }
    }
  }

  function handleKanbanGroupByChange(fieldUid: string): void {
    activeKanbanGroupByFieldUid = fieldUid;
  }

  function handleKanbanRecordMoved(updated: SharedRecordItem): void {
    let matched = false;
    records = records.map((r) => {
      if (r.record_uid !== updated.record_uid) return r;
      matched = true;
      return {
        ...r,
        version: updated.version,
        position: updated.position,
        values: { ...updated.values },
        ...(updated.computed_meta ? { computed_meta: { ...updated.computed_meta } } : {}),
      };
    });
    calendarRefreshSeq += 1;
    galleryRefreshSeq += 1;
    if (activeTable) {
      void refreshCurrencyAggregates(activeTable);
      if (!matched || hasActiveQuery()) {
        const limit = Math.min(200, Math.max(50, records.length));
        void loadActiveRecords(activeTable.table_uid, null, false, limit);
      }
    }
  }

  function handleCalendarConfigChange(cfg: {
    start_field_uid: string;
    end_field_uid: string | null;
    default_mode: "month" | "week";
  }): void {
    activeCalendarStartFieldUid = cfg.start_field_uid;
    activeCalendarEndFieldUid = cfg.end_field_uid ?? "";
    activeCalendarMode = cfg.default_mode;
  }

  function handleCalendarRecordRescheduled(updated: SharedRecordItem): void {
    let matched = false;
    records = records.map((r) => {
      if (r.record_uid !== updated.record_uid) return r;
      matched = true;
      return {
        ...r,
        version: updated.version,
        position: updated.position,
        values: { ...updated.values },
        ...(updated.computed_meta ? { computed_meta: { ...updated.computed_meta } } : {}),
      };
    });
    kanbanRefreshSeq += 1;
    galleryRefreshSeq += 1;
    if (activeTable) {
      void refreshCurrencyAggregates(activeTable);
      if (!matched || hasActiveQuery()) {
        const limit = Math.min(200, Math.max(50, records.length));
        void loadActiveRecords(activeTable.table_uid, null, false, limit);
      }
    }
  }

  async function handleFormSubmitted(receipt: FormSubmissionReceipt): Promise<void> {
    if (!activeTable) return;
    const limit = Math.min(200, Math.max(50, records.length + 1));
    await loadActiveRecords(activeTable.table_uid, null, false, limit);
    if (!receipt.deduplicated) {
      const nextCount = activeTable.record_count + 1;
      activeTable = { ...activeTable, record_count: nextCount };
      tables = tables.map((tItem) =>
        tItem.table_uid === activeTable!.table_uid
          ? { ...tItem, record_count: nextCount }
          : tItem,
      );
    }
    void refreshCurrencyAggregates(activeTable);
    kanbanRefreshSeq += 1;
    calendarRefreshSeq += 1;
    galleryRefreshSeq += 1;
  }

  async function fetchTableViews(tableUid: string): Promise<TableViewSummary[]> {
    const res = await apiRequest<{ views: TableViewSummary[] }>(
      `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}/views`,
    );
    return Array.isArray(res.views) ? res.views : [];
  }

  async function handleSelectSavedView(viewUid: string | null): Promise<void> {
    if (!activeTable) return;
    const nextView = viewUid ? (savedViews.find((v) => v.view_uid === viewUid) ?? null) : null;
    activeViewUid = nextView?.view_uid ?? null;
    applySavedViewConfig(nextView);
    busy = true;
    errorMsg = null;
    try {
      await loadActiveRecords(activeTable.table_uid, null, false, 50);
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleCreateSavedView(input: {
    name: string;
    viewType: TableViewType;
    scope: TableViewScope;
  }): Promise<void> {
    if (!activeTable) return;
    const trimmed = input.name.trim();
    if (!trimmed) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      const nextConfig: Record<string, unknown> = {
        filter: hasFilterConditions(activeFilter) ? activeFilter : null,
        sorts: activeSorts,
        groups: activeGroups,
      };
      if (input.viewType === "kanban") {
        const defaultGroupBy =
          activeKanbanGroupByFieldUid ||
          activeTable.fields.find(
            (f) => f.field_type === "status" || f.field_type === "single_select",
          )?.field_uid ||
          "";
        if (defaultGroupBy) {
          nextConfig.kanban = {
            group_by_field_uid: defaultGroupBy,
            summary_field_uids: [],
            hide_empty_columns: false,
          };
        }
      } else if (input.viewType === "calendar") {
        const dateFields = activeTable.fields.filter(
          (f) => f.field_type === "date" || f.field_type === "datetime",
        );
        const defaultStart = activeCalendarStartFieldUid || dateFields[0]?.field_uid || "";
        const defaultEnd =
          activeCalendarEndFieldUid && activeCalendarEndFieldUid !== defaultStart
            ? activeCalendarEndFieldUid
            : null;
        if (defaultStart) {
          nextConfig.calendar = {
            start_field_uid: defaultStart,
            end_field_uid: defaultEnd,
            default_mode: activeCalendarMode,
          };
        }
      }
      const res = await apiRequest<{ view: TableViewSummary }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(activeTable.table_uid)}/views`,
        {
          method: "POST",
          csrf: true,
          body: {
            name: trimmed,
            view_type: input.viewType,
            scope: isProjectAdmin ? input.scope : "personal",
            config: nextConfig,
          },
        },
      );
      const refreshed = await fetchTableViews(activeTable.table_uid);
      savedViews = refreshed;
      const created = refreshed.find((v) => v.view_uid === res.view.view_uid) ?? res.view;
      activeViewUid = created.view_uid;
      applySavedViewConfig(created);
      await loadActiveRecords(activeTable.table_uid, null, false, 50);
      infoMsg = ft("tables.views.created_notice");
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleSaveSavedViewConfig(view: TableViewSummary): Promise<void> {
    if (!activeTable || !view.can_edit) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      const nextConfig: Record<string, unknown> = {
        ...(view.config ?? {}),
        filter: hasFilterConditions(activeFilter) ? activeFilter : null,
        sorts: activeSorts,
        groups: activeGroups,
      };
      if (view.view_type === "kanban") {
        const existingKanban = view.config?.kanban;
        const resolvedGroupBy =
          activeKanbanGroupByFieldUid ||
          existingKanban?.group_by_field_uid ||
          activeTable.fields.find(
            (f) => f.field_type === "status" || f.field_type === "single_select",
          )?.field_uid ||
          "";
        nextConfig.kanban = {
          group_by_field_uid: resolvedGroupBy,
          summary_field_uids: existingKanban?.summary_field_uids ?? [],
          hide_empty_columns: existingKanban?.hide_empty_columns ?? false,
        };
      } else if (view.view_type === "calendar") {
        const existingCalendar = view.config?.calendar;
        const dateFields = activeTable.fields.filter(
          (f) => f.field_type === "date" || f.field_type === "datetime",
        );
        const resolvedStart =
          activeCalendarStartFieldUid ||
          existingCalendar?.start_field_uid ||
          dateFields[0]?.field_uid ||
          "";
        const resolvedEnd =
          activeCalendarEndFieldUid && activeCalendarEndFieldUid !== resolvedStart
            ? activeCalendarEndFieldUid
            : null;
        nextConfig.calendar = {
          start_field_uid: resolvedStart,
          end_field_uid: resolvedEnd,
          title_field_uid: existingCalendar?.title_field_uid ?? null,
          default_mode: activeCalendarMode,
        };
      }
      await apiRequest<{ view: TableViewSummary }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(activeTable.table_uid)}/views/${encodeURIComponent(view.view_uid)}`,
        {
          method: "PATCH",
          csrf: true,
          body: {
            config: nextConfig,
          },
        },
      );
      savedViews = await fetchTableViews(activeTable.table_uid);
      infoMsg = ft("tables.views.saved_notice");
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleRenameSavedView(view: TableViewSummary, nextName: string): Promise<void> {
    if (!activeTable || !view.can_edit) return;
    const trimmed = nextName.trim();
    if (!trimmed) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest<{ view: TableViewSummary }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(activeTable.table_uid)}/views/${encodeURIComponent(view.view_uid)}`,
        {
          method: "PATCH",
          csrf: true,
          body: { name: trimmed },
        },
      );
      savedViews = await fetchTableViews(activeTable.table_uid);
      infoMsg = ft("tables.views.renamed_notice");
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleDuplicateSavedView(view: TableViewSummary): Promise<void> {
    if (!activeTable) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      const copyName = `${view.name}${ft("tables.duplicate_suffix")}`;
      const targetScope: TableViewScope = isProjectAdmin ? view.scope : "personal";
      const res = await apiRequest<{ view: TableViewSummary }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(activeTable.table_uid)}/views/${encodeURIComponent(view.view_uid)}/duplicate`,
        {
          method: "POST",
          csrf: true,
          body: {
            name: copyName,
            scope: targetScope,
          },
        },
      );
      const refreshed = await fetchTableViews(activeTable.table_uid);
      savedViews = refreshed;
      const duplicated = refreshed.find((v) => v.view_uid === res.view.view_uid) ?? res.view;
      activeViewUid = duplicated.view_uid;
      applySavedViewConfig(duplicated);
      await loadActiveRecords(activeTable.table_uid, null, false, 50);
      infoMsg = ft("tables.views.duplicated_notice");
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleToggleFavoriteSavedView(view: TableViewSummary): Promise<void> {
    if (!activeTable) return;
    busy = true;
    errorMsg = null;
    try {
      await apiRequest<{ view: TableViewSummary }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(activeTable.table_uid)}/views/${encodeURIComponent(view.view_uid)}/favorite`,
        {
          method: "POST",
          csrf: true,
          body: {},
        },
      );
      savedViews = await fetchTableViews(activeTable.table_uid);
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleSetDefaultSavedView(view: TableViewSummary): Promise<void> {
    if (!activeTable) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest<{ view: TableViewSummary }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(activeTable.table_uid)}/views/${encodeURIComponent(view.view_uid)}/default`,
        {
          method: "POST",
          csrf: true,
          body: {},
        },
      );
      savedViews = await fetchTableViews(activeTable.table_uid);
      infoMsg = ft("tables.views.default_set_notice");
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleDeleteSavedView(view: TableViewSummary): Promise<void> {
    if (!activeTable || !view.can_edit) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest<{ deleted: boolean }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(activeTable.table_uid)}/views/${encodeURIComponent(view.view_uid)}`,
        {
          method: "DELETE",
          csrf: true,
        },
      );
      const refreshed = await fetchTableViews(activeTable.table_uid);
      savedViews = refreshed;
      if (activeViewUid === view.view_uid) {
        const nextDefault = refreshed.find((v) => v.is_default) ?? null;
        activeViewUid = nextDefault?.view_uid ?? null;
        applySavedViewConfig(nextDefault);
        await loadActiveRecords(activeTable.table_uid, null, false, 50);
      }
      infoMsg = ft("tables.views.deleted_notice");
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  function unwrapQueryResult(
    raw: RecordQueryResult | { result?: RecordQueryResult; query?: RecordQueryResult },
  ): RecordQueryResult {
    if (raw && typeof raw === "object") {
      if ("result" in raw && raw.result && typeof raw.result === "object") {
        return raw.result;
      }
      if ("query" in raw && raw.query && typeof raw.query === "object") {
        return raw.query;
      }
    }
    return raw as RecordQueryResult;
  }

  function formatAggNumber(val: number): string {
    if (!Number.isFinite(val)) return "0";
    if (Number.isInteger(val)) return String(val);
    return String(Number(val.toFixed(4)));
  }

  function getFieldByUid(fieldUid: string): FieldDef | undefined {
    return activeTable?.fields.find((f) => f.field_uid === fieldUid);
  }

  function formatGroupBucketValue(bucket: RecordGroupBucket): string {
    if (
      bucket.group_key === "__empty__" ||
      bucket.group_value === null ||
      bucket.group_value === undefined
    ) {
      return ft("tables.query.group_empty_value");
    }
    const field = getFieldByUid(bucket.field_uid);
    const label = displayCellValue(bucket.group_value, field);
    return label !== "" ? label : bucket.group_key;
  }

  function sortedCurrencyEntries(agg: FieldAggregateSummary): Array<[string, number]> {
    if (!agg.currency_sums) return [];
    return Object.entries(agg.currency_sums).sort(([a], [b]) => a.localeCompare(b));
  }

  function hasRenderableAggregate(agg: FieldAggregateSummary): boolean {
    const field = getFieldByUid(agg.field_uid);
    if (!field) return false;
    if (field.field_type === "currency") {
      return sortedCurrencyEntries(agg).length > 0;
    }
    return agg.sum !== null && agg.sum !== undefined;
  }

  // T068 Record Detail Drawer & deep-link state (syncs tables, records, and workbooks)
  let detailTableUid = $state<string | null>(null);
  let detailRecordUid = $state<string | null>(null);
  let lastSyncedDeepLinkKey = $state<string>("");
  let lastSyncedInitialTableUid = $state<string | null>(null);
  let lastSyncedInitialWorkbookUid = $state<string | null>(null);

  $effect(() => {
    const wbUid = initialWorkbookUid;
    if (wbUid === lastSyncedInitialWorkbookUid) return;
    lastSyncedInitialWorkbookUid = wbUid;
    if (wbUid) {
      if (activeWorkbookUid !== wbUid) {
        void openWorkbook(wbUid, false);
      }
    } else if (activeWorkbookUid !== null) {
      activeWorkbookUid = null;
    }
  });

  $effect(() => {
    const tuid = initialTableUid;
    if (tuid === lastSyncedInitialTableUid) return;
    lastSyncedInitialTableUid = tuid;
    if (tuid && !initialWorkbookUid && !loading && activeTable?.table_uid !== tuid && tables.some((x) => x.table_uid === tuid)) {
      void openTable(tuid, false);
    }
  });

  $effect(() => {
    const tuid = initialTableUid;
    const ruid = initialRecordUid;
    const key = tuid && ruid ? `${tuid}:${ruid}` : "";
    if (key === lastSyncedDeepLinkKey) return;
    lastSyncedDeepLinkKey = key;
    if (tuid && ruid) {
      detailTableUid = tuid;
      detailRecordUid = ruid;
      if (!loading && activeTable?.table_uid !== tuid && tables.some((x) => x.table_uid === tuid)) {
        void openTable(tuid, false);
      }
    } else {
      detailRecordUid = null;
      detailTableUid = null;
    }
  });

  // Dynamic code-splitting loaders for secondary views & heavy modals/drawers
  $effect(() => {
    if (recordsViewMode === "kanban" && !KanbanViewComp) {
      void import("./KanbanView.svelte").then((m) => {
        KanbanViewComp = m.default;
      });
    } else if (recordsViewMode === "calendar" && !CalendarViewComp) {
      void import("./CalendarView.svelte").then((m) => {
        CalendarViewComp = m.default;
      });
    } else if (recordsViewMode === "gallery" && !GalleryViewComp) {
      void import("./GalleryView.svelte").then((m) => {
        GalleryViewComp = m.default;
      });
    } else if (recordsViewMode === "form" && !FormViewComp) {
      void import("./FormView.svelte").then((m) => {
        FormViewComp = m.default;
      });
    }
  });

  $effect(() => {
    if (batchModalOpen && !BatchUpdateModalComp) {
      void import("./BatchUpdateModal.svelte").then((m) => {
        BatchUpdateModalComp = m.default;
      });
    }
  });

  $effect(() => {
    if (detailRecordUid && !RecordDetailDrawerComp) {
      void import("./RecordDetailDrawer.svelte").then((m) => {
        RecordDetailDrawerComp = m.default;
      });
    }
  });

  function openRecordDetail(recordUid: string): void {
    if (!activeTable) return;
    const tuid = activeTable.table_uid;
    detailTableUid = tuid;
    detailRecordUid = recordUid;
    lastSyncedDeepLinkKey = `${tuid}:${recordUid}`;
    onNavigate?.(
      `/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tuid)}/records/${encodeURIComponent(recordUid)}`,
    );
  }

  function closeRecordDetail(): void {
    detailRecordUid = null;
    detailTableUid = null;
    lastSyncedDeepLinkKey = "";
    onNavigate?.(
      activeTable
        ? `/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(activeTable.table_uid)}`
        : `/projects/${encodeURIComponent(projectUid)}/tables`,
    );
  }

  function handleDetailRecordUpdated(updated: SharedRecordItem): void {
    records = records.map((r) =>
      r.record_uid === updated.record_uid
        ? {
            ...r,
            version: updated.version,
            position: updated.position,
            values: { ...updated.values },
            ...(updated.computed_meta ? { computed_meta: { ...updated.computed_meta } } : {}),
          }
        : r,
    );
    if (activeTable) {
      void refreshCurrencyAggregates(activeTable);
      if (hasActiveQuery()) {
        const limit = Math.min(200, Math.max(50, records.length));
        void loadActiveRecords(activeTable.table_uid, null, false, limit);
      }
      kanbanRefreshSeq += 1;
      calendarRefreshSeq += 1;
      galleryRefreshSeq += 1;
    }
  }

  function handleDetailRecordDeleted(recordUid: string): void {
    if (editingRecordUid === recordUid) {
      leaseCtrl.clearEditingRecordState();
      editingRedactedFields = {};
    }
    const targetTableUid = detailTableUid ?? activeTable?.table_uid ?? null;
    const existed = records.some((r) => r.record_uid === recordUid);
    records = records.filter((r) => r.record_uid !== recordUid);
    selectedGridRecordUids = selectedGridRecordUids.filter((uid) => uid !== recordUid);
    if (activeTable && (!targetTableUid || activeTable.table_uid === targetTableUid)) {
      const nextCount = Math.max(0, activeTable.record_count - 1);
      activeTable = { ...activeTable, record_count: nextCount };
      tables = tables.map((tItem) =>
        tItem.table_uid === activeTable!.table_uid
          ? { ...tItem, record_count: nextCount }
          : tItem,
      );
      if (hasActiveQuery() || !existed) {
        const limit = Math.min(200, Math.max(50, records.length));
        void loadActiveRecords(activeTable.table_uid, null, false, limit);
      }
      void refreshCurrencyAggregates(activeTable);
      void refreshLeases(activeTable.table_uid);
      kanbanRefreshSeq += 1;
      calendarRefreshSeq += 1;
      galleryRefreshSeq += 1;
    } else if (targetTableUid) {
      tables = tables.map((tItem) =>
        tItem.table_uid === targetTableUid
          ? { ...tItem, record_count: Math.max(0, tItem.record_count - 1) }
          : tItem,
      );
    }
  }

  function handleDetailRelationsUpdated(): void {
    if (!activeTable) return;
    const limit = Math.min(200, Math.max(50, records.length));
    void loadActiveRecords(activeTable.table_uid, null, false, limit);
    kanbanRefreshSeq += 1;
    calendarRefreshSeq += 1;
    galleryRefreshSeq += 1;
  }

  function handleDrawerOpenTask(taskUid: string): void {
    detailRecordUid = null;
    detailTableUid = null;
    lastSyncedDeepLinkKey = "";
    onOpenTask?.(taskUid);
  }

  // Create / rename / delete table & workbook state
  let newTableName = $state("");
  let renamingTableUid = $state<string | null>(null);
  let renameTableDraft = $state("");
  let renameTableInputEl = $state<HTMLInputElement | null>(null);
  let tableMetaNameDraft = $state("");
  let tableMetaDescDraft = $state("");

  type PendingDeleteResource =
    | { kind: "table"; uid: string; name: string; recordCount: number; fieldCount: number }
    | { kind: "workbook"; uid: string; name: string; sheetCount: number; cellCount: number };
  let pendingDeleteResource = $state<PendingDeleteResource | null>(null);

  type TabCtxMenuState = (
    | { kind: "table"; item: TableSummary }
    | { kind: "workbook"; item: WorkbookListItem }
  ) & { x: number; y: number; left: number; top: number };
  let tabCtxMenu = $state<TabCtxMenuState | null>(null);
  let tabCtxMenuEl = $state<HTMLDivElement | null>(null);
  let tabCtxSeq = 0;

  const CURRENCY_CODES = ["CNY", "USD", "EUR", "JPY"] as const;
  const ROUNDING_MODES = ["half_up", "half_even", "floor", "ceil"] as const;
  const CONVERTIBLE_FIELD_TYPES = [
    "text",
    "url",
    "email",
    "phone",
    "integer",
    "decimal",
    "currency",
    "percent",
    "date",
    "datetime",
    "duration",
    "status",
    "single_select",
    "multi_select",
    "checkbox",
  ] as const;

  // Add / rename field state
  let newFieldName = $state("");
  let newFieldType = $state("text");
  let newFieldMultiline = $state(false);
  let newFieldScale = $state("2");
  let newFieldRounding = $state("half_up");
  let newFieldDefaultCurrency = $state("CNY");
  let newFieldOptionsInput = $state("");
  let newFieldAutoPrefix = $state("");
  let renamingFieldUid = $state<string | null>(null);
  let renameFieldDraft = $state("");

  // Classic view inline column header rename state
  let classicRenamingFieldUid = $state<string | null>(null);
  let classicRenameFieldDraft = $state("");
  let classicRenameComposing = $state(false);
  let classicRenameInputEl = $state<HTMLInputElement | null>(null);

  // Workbook tab inline rename state
  let renamingWorkbookUid = $state<string | null>(null);
  let renameWorkbookDraft = $state("");
  let renameWorkbookInputEl = $state<HTMLInputElement | null>(null);

  // T075 Cross-table relation creator state
  const RELATION_CARDINALITIES: RelationCardinality[] = [
    "one_to_one",
    "one_to_many",
    "many_to_one",
    "many_to_many",
  ];
  let relationFormOpen = $state(false);
  let relationName = $state("");
  let relationTargetTableUid = $state("");
  let relationCardinality = $state<RelationCardinality>("one_to_many");
  let relationBidirectional = $state(false);
  let relationReverseName = $state("");

  // T076 Lookup & Rollup derived field creator state
  const ROLLUP_OPS: RollupOp[] = ["count", "count_unique", "sum", "avg", "min", "max"];
  let derivedFormOpen = $state(false);
  let derivedKind = $state<DerivedFieldKind>("lookup");
  let derivedName = $state("");
  let derivedRelationFieldUid = $state("");
  let derivedTargetFieldUid = $state("");
  let derivedRollupOp = $state<RollupOp>("sum");
  let derivedTargetFields = $state<FieldDef[]>([]);
  let derivedTargetLoading = $state(false);
  let derivedTargetLoadSeq = 0;

  const activeRelationFields = $derived(
    activeTable ? activeTable.fields.filter((f) => f.field_type === "relation") : [],
  );

  // T077 Formula field creator & editor modal state
  let formulaFormOpen = $state(false);
  let formulaNewFieldName = $state("");
  let formulaEditorFieldUid = $state<string | null>(null);
  const formulaEditorField = $derived(
    activeTable && formulaEditorFieldUid
      ? (activeTable.fields.find((f) => f.field_uid === formulaEditorFieldUid) ?? null)
      : null,
  );

  $effect(() => {
    if (formulaEditorField && !FormulaEditorModalComp) {
      void import("./FormulaEditorModal.svelte").then((m) => {
        FormulaEditorModalComp = m.default;
      });
    }
  });

  // Option manager state (status / single_select / multi_select)
  let managingOptionsFieldUid = $state<string | null>(null);
  let newOptionLabel = $state("");
  let renamingOptionKey = $state<string | null>(null);
  let renameOptionDraft = $state("");
  let pendingDeleteOption = $state<OptionImpactPreview | null>(null);
  let mergeTargetOptionId = $state("");

  // Field settings, conversion, deletion & sensitive policy state (T064)
  let settingsFieldUid = $state<string | null>(null);
  let settingsDescDraft = $state("");
  let settingsDefaultDraft = $state("");
  let settingsRequiredDraft = $state(false);
  let settingsUniqueDraft = $state(false);
  let settingsSensitiveEnabled = $state(false);
  let settingsAllowEditorView = $state(false);
  let settingsAllowViewerView = $state(false);
  let settingsAllowEditorEdit = $state(false);
  let settingsAllowOutbound = $state(false);
  let settingsAllowModel = $state(false);
  let settingsAllowAgent = $state(false);
  let convertTargetType = $state("text");
  let convertPreview = $state<TypeConversionPreview | null>(null);
  let convertPreviewFieldUid = $state<string | null>(null);
  let pendingDeleteFieldUid = $state<string | null>(null);
  let pendingDeleteField = $state<FieldDeletePreview | null>(null);
  let deleteFieldPresentation = $state<"drawer" | "modal">("drawer");
  let deleteReplacementFieldUid = $state("");
  let deletePreviewSeq = 0;

  // Create / edit record state & modular lease controller (heartbeat + waiting poll)
  const leaseCtrl = new TableLeaseController({
    getProjectUid: () => projectUid,
    getUserUid: () => userUid,
  });
  let creatingRecord = $state(false);
  const editingRecordUid = $derived(leaseCtrl.editingRecordUid);
  const editingRecordLeaseToken = $derived(leaseCtrl.editingRecordLeaseToken);
  let editingRedactedFields = $state<Record<string, boolean>>({});
  let recordDraft = $state<Record<string, string>>({});
  let recordCurrencyDraft = $state<Record<string, string>>({});
  let recordBoolDraft = $state<Record<string, boolean>>({});
  let recordMultiDraft = $state<Record<string, string[]>>({});

  // Currency field aggregates & reference candidates
  let currencyAggregates = $state<Record<string, CurrencyAggregateResult>>({});
  let refCandidatesByKind = $state<Record<string, ReferenceCandidate[]>>({});
  const currencyFields = $derived(
    activeTable ? activeTable.fields.filter((f) => f.field_type === "currency") : [],
  );

  // Schema & record leases view (delegated to TableLeaseController)
  const schemaLeaseToken = $derived(leaseCtrl.schemaLeaseToken);
  const schemaLeaseTableUid = $derived(leaseCtrl.schemaLeaseTableUid);
  const schemaLeaseSnapshot = $derived(leaseCtrl.schemaLeaseSnapshot);
  const recordLeasesByUid = $derived(leaseCtrl.recordLeasesByUid);
  let takeoverReason = $state("");

  $effect(() => {
    leaseCtrl.setActiveTable(activeTable?.table_uid ?? null);
  });

  function formatErr(err: unknown): string {
    return formatTableApiError(err, ft, activeTable?.fields ?? []);
  }

  async function refreshLeases(tableUid: string): Promise<void> {
    await leaseCtrl.refreshLeases(tableUid);
  }

  async function releaseActiveLeasesQuiet(keepalive = false): Promise<void> {
    await leaseCtrl.releaseAllQuiet(keepalive);
  }

  function isCurrencyValue(val: unknown): val is CurrencyValue {
    if (!val || typeof val !== "object" || Array.isArray(val)) return false;
    const obj = val as Record<string, unknown>;
    return (
      (typeof obj.amount === "string" || typeof obj.amount === "number") &&
      typeof obj.currency === "string"
    );
  }

  function getDefaultCurrency(field: FieldDef): string {
    const raw = field.config?.default_currency;
    return typeof raw === "string" && raw.trim() !== "" ? raw.trim().toUpperCase() : "CNY";
  }

  function isSelectFieldType(fieldType: string): boolean {
    return (
      fieldType === "status" ||
      fieldType === "single_select" ||
      fieldType === "multi_select"
    );
  }

  function isSystemReadonlyField(fieldType: string): boolean {
    return (
      fieldType === "auto_number" ||
      fieldType === "created_at" ||
      fieldType === "created_by" ||
      fieldType === "updated_at" ||
      fieldType === "updated_by"
    );
  }

  function isDerivedField(fieldType: string): boolean {
    return fieldType === "lookup" || fieldType === "rollup" || fieldType === "formula";
  }

  function isReferenceField(fieldType: string): boolean {
    return (
      fieldType === "member" ||
      fieldType === "agent" ||
      fieldType === "task" ||
      fieldType === "document" ||
      fieldType === "attachment"
    );
  }

  function isRedactedValue(val: unknown): boolean {
    return isRedactedCell(val);
  }

  function getSensitivePolicy(field: FieldDef): SensitiveColumnPolicy | null {
    const raw = field.config?.sensitive_policy;
    if (!raw || typeof raw !== "object" || Array.isArray(raw)) return null;
    return raw as SensitiveColumnPolicy;
  }

  function isSensitiveField(field: FieldDef): boolean {
    return getSensitivePolicy(field)?.enabled === true;
  }

  function isResolvedReferenceValue(val: unknown): val is ResolvedReferenceValue {
    if (!val || typeof val !== "object" || Array.isArray(val)) return false;
    const obj = val as Record<string, unknown>;
    return typeof obj.ref_uid === "string" && typeof obj.stale === "boolean";
  }

  function getFieldOptions(field: FieldDef): SelectOption[] {
    const raw = field.config?.options;
    if (!Array.isArray(raw)) return [];
    const out: SelectOption[] = [];
    for (const item of raw) {
      if (item && typeof item === "object" && !Array.isArray(item)) {
        const obj = item as Record<string, unknown>;
        if (typeof obj.id === "string" && typeof obj.label === "string") {
          const opt: SelectOption = {
            id: obj.id,
            label: obj.label,
          };
          if (typeof obj.color === "string") opt.color = obj.color;
          if (typeof obj.order === "number") opt.order = obj.order;
          out.push(opt);
        }
      }
    }
    return out;
  }

  function parseCommaOptions(raw: string): Array<{ id: string; label: string; order: number }> {
    return raw
      .split(/[,，]/)
      .map((s) => s.trim())
      .filter((s) => s.length > 0)
      .map((label, order) => ({ id: "", label, order }));
  }

  function formatDurationHms(val: unknown): string {
    let secs: number | null = null;
    if (typeof val === "number" && Number.isFinite(val)) {
      secs = Math.max(0, Math.trunc(val));
    } else if (typeof val === "string" && /^\d+$/.test(val.trim())) {
      secs = Math.max(0, Number.parseInt(val.trim(), 10));
    }
    if (secs === null) return String(val);
    const h = Math.floor(secs / 3600);
    const m = Math.floor((secs % 3600) / 60);
    const s = secs % 60;
    return `${String(h).padStart(2, "0")}:${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}`;
  }

  function editCellValue(val: unknown): string {
    if (val === null || val === undefined) return "";
    if (typeof val === "object") return JSON.stringify(val);
    return String(val);
  }

  function displayCellValue(val: unknown, field?: FieldDef): string {
    if (val === null || val === undefined) return "";
    if (isRedactedValue(val)) return ft("tables.sensitive.redacted");
    const derivedErr = getDerivedError(val);
    if (derivedErr) return formatDerivedErrorLabel(ft, derivedErr);
    if (
      field?.field_type === "lookup" ||
      field?.field_type === "rollup" ||
      field?.field_type === "formula"
    ) {
      return formatDerivedValue(val, ft);
    }
    if (isCurrencyValue(val)) return `${val.currency} ${val.amount}`;
    if (field?.field_type === "percent") return `${String(val)}%`;
    if (field?.field_type === "date") return String(val);
    if (field?.field_type === "duration") return formatDurationHms(val);
    if (field?.field_type === "checkbox") {
      return val === true ? ft("tables.bool.yes") : ft("tables.bool.no");
    }
    if (field && (field.field_type === "status" || field.field_type === "single_select")) {
      const optId = String(val);
      const match = getFieldOptions(field).find((o) => o.id === optId);
      return match ? match.label : optId;
    }
    if (field?.field_type === "multi_select" && Array.isArray(val)) {
      const opts = getFieldOptions(field);
      const labelMap = new Map(opts.map((o) => [o.id, o.label]));
      return val
        .map((item) => {
          const id = String(item);
          return labelMap.get(id) ?? id;
        })
        .join(", ");
    }
    if (field?.field_type === "created_by" || field?.field_type === "updated_by") {
      if (typeof val === "string") return val;
      if (typeof val === "object" && !Array.isArray(val)) {
        const obj = val as Record<string, unknown>;
        if (typeof obj.label === "string" && obj.label.trim() !== "") return obj.label;
        if (typeof obj.uid === "string" && obj.uid.trim() !== "") return obj.uid;
        if (typeof obj.ref_uid === "string" && obj.ref_uid.trim() !== "") return obj.ref_uid;
      }
      return String(val);
    }
    if (field?.field_type === "relation") {
      const formatRelItem = (item: unknown): string => {
        if (item === null || item === undefined) return "";
        if (typeof item === "string") return item;
        if (typeof item === "object" && !Array.isArray(item)) {
          const obj = item as Record<string, unknown>;
          if (obj.stale === true) return ft("tables.relation.stale_badge");
          if (typeof obj.display_label === "string" && obj.display_label.trim() !== "") {
            return obj.display_label;
          }
          if (typeof obj.label === "string" && obj.label.trim() !== "") {
            return obj.label;
          }
          if (typeof obj.target_record_uid === "string" && obj.target_record_uid.trim() !== "") {
            return obj.target_record_uid;
          }
          if (typeof obj.record_uid === "string" && obj.record_uid.trim() !== "") {
            return obj.record_uid;
          }
        }
        return String(item);
      };
      if (Array.isArray(val)) {
        return val.map(formatRelItem).filter((s) => s.length > 0).join(", ");
      }
      return formatRelItem(val);
    }
    if (field && isReferenceField(field.field_type)) {
      if (isResolvedReferenceValue(val)) {
        if (val.stale) return `${ft("tables.ref.stale")} (${val.ref_uid})`;
        return val.label && val.label.trim() !== "" ? val.label : val.ref_uid;
      }
      if (Array.isArray(val)) {
        return val
          .map((item) => {
            if (isResolvedReferenceValue(item)) {
              if (item.stale) return `${ft("tables.ref.stale")} (${item.ref_uid})`;
              return item.label && item.label.trim() !== "" ? item.label : item.ref_uid;
            }
            return String(item);
          })
          .join(", ");
      }
      return String(val);
    }
    if (typeof val === "object") return JSON.stringify(val);
    return String(val);
  }

  async function refreshReferenceCandidates(table: TableDetail): Promise<void> {
    const kinds = Array.from(
      new Set(table.fields.filter((f) => isReferenceField(f.field_type)).map((f) => f.field_type)),
    );
    if (kinds.length === 0) {
      refCandidatesByKind = {};
      return;
    }
    const next: Record<string, ReferenceCandidate[]> = {};
    await Promise.all(
      kinds.map(async (kind) => {
        try {
          const res = await apiRequest<{ candidates: ReferenceCandidate[] }>(
            `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(table.table_uid)}/reference-candidates?kind=${encodeURIComponent(kind)}`,
          );
          next[kind] = Array.isArray(res.candidates) ? res.candidates : [];
        } catch {
          next[kind] = [];
        }
      }),
    );
    refCandidatesByKind = next;
  }

  async function refreshCurrencyAggregates(table: TableDetail): Promise<void> {
    const cFields = table.fields.filter((f) => f.field_type === "currency");
    if (cFields.length === 0) {
      currencyAggregates = {};
      return;
    }
    const next: Record<string, CurrencyAggregateResult> = {};
    await Promise.all(
      cFields.map(async (f) => {
        try {
          const res = await apiRequest<{ aggregate: CurrencyAggregateResult }>(
            `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(table.table_uid)}/fields/${encodeURIComponent(f.field_uid)}/aggregate`,
          );
          next[f.field_uid] = res.aggregate;
        } catch {
          // non-fatal aggregate refresh
        }
      }),
    );
    currencyAggregates = next;
  }

  function fieldTypeLabel(fieldType: string): string {
    const key = `tables.type.${fieldType}`;
    const label = ft(key);
    return label === key ? fieldType : label;
  }

  async function loadWorkbooks(): Promise<void> {
    try {
      const res = await apiRequest<{ workbooks: WorkbookListItem[] }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/workbooks`,
      );
      workbooksList = res.workbooks ?? [];
    } catch {
      workbooksList = [];
    }
  }

  async function openWorkbook(wbUid: string, emitNavigate = true): Promise<void> {
    activeWorkbookUid = wbUid;
    lastSyncedInitialWorkbookUid = wbUid;
    if (emitNavigate) {
      onNavigate?.(
        `/projects/${encodeURIComponent(projectUid)}/workbooks/${encodeURIComponent(wbUid)}`,
      );
    }
    if (!WorkbookEditorComp) {
      const mod = await import("../workbooks/WorkbookEditor.svelte");
      WorkbookEditorComp = mod.default;
    }
  }

  function closeWorkbook(): void {
    activeWorkbookUid = null;
    lastSyncedInitialWorkbookUid = null;
    void loadWorkbooks();
    onNavigate?.(
      activeTable
        ? `/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(activeTable.table_uid)}`
        : `/projects/${encodeURIComponent(projectUid)}/tables`,
    );
  }

  async function handleCreateWorkbook(e: Event): Promise<void> {
    e.preventDefault();
    const name = newWorkbookName.trim();
    if (!name || !canWrite) return;
    busy = true;
    errorMsg = null;
    try {
      const res = await apiRequest<{ workbook: { workbook_uid: string } }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/workbooks`,
        {
          method: "POST",
          csrf: true,
          body: { name, date_system: "1900" },
        },
      );
      newWorkbookName = "";
      await loadWorkbooks();
      await openWorkbook(res.workbook.workbook_uid, true);
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      busy = false;
    }
  }

  function startRenameWorkbook(wb: WorkbookListItem): void {
    if (!canWrite || busy) return;
    renamingWorkbookUid = wb.workbook_uid;
    renameWorkbookDraft = wb.name;
    void tick().then(() => {
      renameWorkbookInputEl?.focus();
      renameWorkbookInputEl?.select();
    });
  }

  function cancelRenameWorkbook(): void {
    renamingWorkbookUid = null;
    renameWorkbookDraft = "";
  }

  async function saveRenameWorkbook(wbUid: string, nextName: string): Promise<void> {
    if (!canWrite) return;
    const trimmed = nextName.trim();
    if (!trimmed) {
      errorMsg = ft("table.name.invalid");
      return;
    }
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      const res = await apiRequest<{ workbook: { workbook_uid: string; name: string } }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/workbooks/${encodeURIComponent(wbUid)}`,
        {
          method: "PATCH",
          csrf: true,
          body: { name: trimmed },
        },
      );
      const updatedName = res.workbook?.name ?? trimmed;
      workbooksList = workbooksList.map((w) =>
        w.workbook_uid === wbUid ? { ...w, name: updatedName } : w,
      );
      renamingWorkbookUid = null;
      renameWorkbookDraft = "";
      infoMsg = t("workbooks.renamed_notice");
    } catch (err) {
      errorMsg = formatErr(err);
    } finally {
      busy = false;
    }
  }

  function handleRenameWorkbookKeydown(ev: KeyboardEvent): void {
    if (ev.isComposing || ev.key === "Process" || ev.keyCode === 229) return;
    if (ev.key === "Escape") {
      ev.preventDefault();
      cancelRenameWorkbook();
    }
  }

  async function loadTables(selectUid?: string, emitNavigate = false): Promise<void> {
    loading = true;
    errorMsg = null;
    try {
      const res = await apiRequest<{ tables: TableSummary[] }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables`,
      );
      tables = res.tables;
      const targetUid =
        selectUid ??
        (activeTable && tables.some((x) => x.table_uid === activeTable!.table_uid)
          ? activeTable.table_uid
          : tables[0]?.table_uid);
      if (renamingTableUid && !tables.some((x) => x.table_uid === renamingTableUid)) {
        cancelRenameTable();
      }
      if (targetUid) {
        await openTable(targetUid, emitNavigate);
      } else {
        activeTable = null;
        syncTableMetaDraft(null);
        cancelRenameTable();
        gridLayout = null;
        records = [];
        currencyAggregates = {};
        refCandidatesByKind = {};
        nextCursor = null;
        hasMore = false;
        selectedGridRecordUids = [];
        batchModalOpen = false;
        formulaFormOpen = false;
        formulaEditorFieldUid = null;
        savedViews = [];
        activeViewUid = null;
        activeKanbanGroupByFieldUid = "";
        activeCalendarStartFieldUid = "";
        activeCalendarEndFieldUid = "";
        activeCalendarMode = "month";
        if (
          recordsViewMode === "kanban" ||
          recordsViewMode === "calendar" ||
          recordsViewMode === "gallery" ||
          recordsViewMode === "form"
        ) {
          recordsViewMode = "grid";
        }
        resetQueryState();
      }
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      loading = false;
    }
  }

  async function flushGridLayoutSave(keepalive = false): Promise<void> {
    if (layoutSaveTimer !== null) {
      clearTimeout(layoutSaveTimer);
      layoutSaveTimer = null;
    }
    const pending = pendingLayoutSave;
    if (!pending) return;
    pendingLayoutSave = null;
    const url = `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(pending.tableUid)}/grid-layout`;
    if (keepalive) {
      const csrf = getCsrfToken();
      const hdrs: Record<string, string> = { "content-type": "application/json" };
      if (csrf) hdrs["x-csrf-token"] = csrf;
      await fetch(url, {
        method: "PUT",
        headers: hdrs,
        body: JSON.stringify({ layout: pending.layout }),
        keepalive: true,
      }).catch(() => {});
      return;
    }
    try {
      await apiRequest<{ layout: GridLayoutConfig }>(url, {
        method: "PUT",
        csrf: true,
        body: { layout: pending.layout },
      });
    } catch {
      // Non-fatal layout persistence failure
    }
  }

  function handleGridLayoutChange(layout: GridLayoutConfig): void {
    if (!activeTable) return;
    const targetTableUid = activeTable.table_uid;
    gridLayout = layout;
    pendingLayoutSave = { tableUid: targetTableUid, layout };
    if (layoutSaveTimer !== null) {
      clearTimeout(layoutSaveTimer);
    }
    layoutSaveTimer = setTimeout(() => {
      layoutSaveTimer = null;
      void flushGridLayoutSave(false);
    }, 250);
  }

  async function openTable(tableUid: string, emitNavigate = false): Promise<void> {
    errorMsg = null;
    const sameTableRefresh = Boolean(activeTable && activeTable.table_uid === tableUid);
    const switchedTable = Boolean(activeTable && activeTable.table_uid !== tableUid);
    if (emitNavigate && !activeWorkbookUid) {
      lastSyncedInitialTableUid = tableUid;
      if (switchedTable && detailRecordUid) {
        detailRecordUid = null;
        detailTableUid = null;
        lastSyncedDeepLinkKey = "";
      }
      if (!detailRecordUid) {
        onNavigate?.(
          `/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}`,
        );
      }
    }
    if (switchedTable) {
      if (renamingTableUid && renamingTableUid !== tableUid) {
        cancelRenameTable();
      }
      await flushGridLayoutSave(false);
      await releaseActiveLeasesQuiet(false);
      gridLayout = null;
      selectedGridRecordUids = [];
      batchModalOpen = false;
      savedViews = [];
      activeViewUid = null;
      activeKanbanGroupByFieldUid = "";
      activeCalendarStartFieldUid = "";
      activeCalendarEndFieldUid = "";
      activeCalendarMode = "month";
      if (
        recordsViewMode === "kanban" ||
        recordsViewMode === "calendar" ||
        recordsViewMode === "gallery" ||
        recordsViewMode === "form"
      ) {
        recordsViewMode = "grid";
      }
      resetQueryState();
    } else if (pendingLayoutSave && pendingLayoutSave.tableUid === tableUid) {
      await flushGridLayoutSave(false);
    }
    try {
      const [detailRes, layoutRes, viewsList] = await Promise.all([
        apiRequest<{ table: TableDetail }>(
          `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}`,
        ),
        apiRequest<{ layout: Partial<GridLayoutConfig> | null }>(
          `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}/grid-layout`,
        ).catch(() => ({ layout: null })),
        fetchTableViews(tableUid).catch(() => [] as TableViewSummary[]),
      ]);
      gridLayout = layoutRes.layout ?? null;
      activeTable = detailRes.table;
      syncTableMetaDraft(detailRes.table);
      savedViews = viewsList;
      if (!sameTableRefresh) {
        const defaultView = viewsList.find((v) => v.is_default) ?? null;
        if (defaultView) {
          activeViewUid = defaultView.view_uid;
          applySavedViewConfig(defaultView);
        } else {
          activeViewUid = null;
          resetQueryState();
        }
      } else if (activeViewUid && !viewsList.some((v) => v.view_uid === activeViewUid)) {
        const defaultView = viewsList.find((v) => v.is_default) ?? null;
        activeViewUid = defaultView?.view_uid ?? null;
        applySavedViewConfig(defaultView);
      }
      creatingRecord = false;
      leaseCtrl.clearEditingRecordState();
      renamingFieldUid = null;
      if (switchedTable) {
        relationFormOpen = false;
        derivedFormOpen = false;
        derivedRelationFieldUid = "";
        derivedTargetFieldUid = "";
        derivedTargetFields = [];
        formulaFormOpen = false;
        formulaEditorFieldUid = null;
      } else if (
        formulaEditorFieldUid &&
        !detailRes.table.fields.some((f) => f.field_uid === formulaEditorFieldUid)
      ) {
        formulaEditorFieldUid = null;
      }
      if (
        switchedTable ||
        (managingOptionsFieldUid &&
          !detailRes.table.fields.some((f) => f.field_uid === managingOptionsFieldUid))
      ) {
        managingOptionsFieldUid = null;
        renamingOptionKey = null;
        pendingDeleteOption = null;
        mergeTargetOptionId = "";
        newOptionLabel = "";
      }
      if (
        switchedTable ||
        (settingsFieldUid &&
          !detailRes.table.fields.some((f) => f.field_uid === settingsFieldUid)) ||
        (pendingDeleteFieldUid &&
          !detailRes.table.fields.some((f) => f.field_uid === pendingDeleteFieldUid))
      ) {
        settingsFieldUid = null;
        convertPreview = null;
        convertPreviewFieldUid = null;
        pendingDeleteFieldUid = null;
        pendingDeleteField = null;
        deleteReplacementFieldUid = "";
      }
      await Promise.all([
        loadActiveRecords(tableUid, null, false),
        refreshLeases(tableUid),
        refreshCurrencyAggregates(detailRes.table),
        refreshReferenceCandidates(detailRes.table),
      ]);
    } catch (e) {
      errorMsg = formatErr(e);
    }
  }

  async function acquireSchemaLease(): Promise<void> {
    if (!activeTable || !canWrite) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await leaseCtrl.acquireSchemaLease(activeTable.table_uid);
    } catch (e) {
      errorMsg = formatErr(e);
      await refreshLeases(activeTable.table_uid);
    } finally {
      busy = false;
    }
  }

  async function releaseSchemaLease(): Promise<void> {
    if (!activeTable || !schemaLeaseToken) return;
    busy = true;
    errorMsg = null;
    try {
      await leaseCtrl.releaseSchemaLease(activeTable.table_uid);
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleTakeoverSchemaLease(): Promise<void> {
    if (!activeTable || !isProjectAdmin) return;
    const reason = takeoverReason.trim();
    if (!reason) {
      errorMsg = ft("tables.lease.takeover_reason_required");
      return;
    }
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await leaseCtrl.takeoverSchemaLease(activeTable.table_uid, reason);
      takeoverReason = "";
      infoMsg = ft("tables.lease.takeover_success");
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleTakeoverRecordLease(recordUid: string): Promise<void> {
    if (!activeTable || !isProjectAdmin) return;
    const reason = takeoverReason.trim();
    if (!reason) {
      errorMsg = ft("tables.lease.takeover_reason_required");
      return;
    }
    busy = true;
    errorMsg = null;
    try {
      await leaseCtrl.takeoverRecordLease(activeTable.table_uid, recordUid, reason);
      takeoverReason = "";
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  interface BatchRecordsResponse {
    batch: {
      table_uid: string;
      schema_version: number;
      created: RecordItem[];
      updated: RecordItem[];
      deleted_record_uids: string[];
    };
  }

  async function loadRecordsPage(
    tableUid: string,
    cursor: string | null,
    append: boolean,
    limit = 50,
  ): Promise<void> {
    if (append && loadingMoreRecords) return;
    if (append) loadingMoreRecords = true;
    try {
      const params = new URLSearchParams({ limit: String(limit) });
      if (cursor) params.set("cursor", cursor);
      const page = await apiRequest<RecordPage>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}/records?${params.toString()}`,
      );
      if (append) {
        const existingUids = new Set(records.map((r) => r.record_uid));
        const fresh = page.records.filter((r) => !existingUids.has(r.record_uid));
        records = [...records, ...fresh];
      } else {
        records = page.records;
      }
      nextCursor = page.next_cursor;
      hasMore = page.has_more;
    } finally {
      if (append) loadingMoreRecords = false;
    }
  }

  async function queryRecordsPage(
    tableUid: string,
    cursor: string | null,
    append: boolean,
    limit = 50,
  ): Promise<void> {
    if (append && loadingMoreRecords) return;
    if (append) loadingMoreRecords = true;
    try {
      const body: Record<string, unknown> = {
        filter: hasFilterConditions(activeFilter) ? activeFilter : null,
        sorts: activeSorts,
        groups: activeGroups,
        limit,
      };
      if (cursor) body.cursor = cursor;
      const raw = await apiRequest<
        RecordQueryResult | { result?: RecordQueryResult; query?: RecordQueryResult }
      >(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}/records/query`,
        {
          method: "POST",
          csrf: true,
          body,
        },
      );
      const res = unwrapQueryResult(raw);
      const incoming = Array.isArray(res.records) ? res.records : [];
      if (append) {
        const existingUids = new Set(records.map((r) => r.record_uid));
        const fresh = incoming.filter((r) => !existingUids.has(r.record_uid));
        records = [...records, ...fresh];
      } else {
        records = incoming;
      }
      nextCursor = res.next_cursor ?? null;
      hasMore = Boolean(res.has_more);
      queryTotalMatched = typeof res.total_matched === "number" ? res.total_matched : incoming.length;
      queryGroupsResult = Array.isArray(res.groups) ? res.groups : [];
      queryTotalsResult = Array.isArray(res.totals) ? res.totals : [];
    } finally {
      if (append) loadingMoreRecords = false;
    }
  }

  async function loadActiveRecords(
    tableUid: string,
    cursor: string | null,
    append: boolean,
    limit = 50,
  ): Promise<void> {
    if (hasActiveQuery() || activeViewUid !== null) {
      await queryRecordsPage(tableUid, cursor, append, limit);
    } else {
      queryGroupsResult = [];
      queryTotalsResult = [];
      queryTotalMatched = null;
      await loadRecordsPage(tableUid, cursor, append, limit);
    }
  }

  async function handleQueryParamsChanged(params: {
    filter: FilterGroup;
    sorts: SortSpec[];
    groups: GroupLevelSpec[];
  }): Promise<void> {
    activeFilter = params.filter;
    activeSorts = params.sorts;
    activeGroups = params.groups;
    if (!activeTable) return;
    busy = true;
    errorMsg = null;
    try {
      await loadActiveRecords(activeTable.table_uid, null, false, 50);
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleGridBatch(ops: GridBatchOp[]): Promise<boolean> {
    if (!activeTable || !canWrite || ops.length === 0) return false;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      const enrichedOps = ops.map((op) => {
        if (
          (op.op === "update" || op.op === "delete") &&
          !op.lease_token &&
          editingRecordUid &&
          editingRecordLeaseToken &&
          op.record_uid === editingRecordUid
        ) {
          return { ...op, lease_token: editingRecordLeaseToken };
        }
        return op;
      });
      const res = await apiRequest<BatchRecordsResponse>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(activeTable.table_uid)}/records/batch`,
        {
          method: "POST",
          csrf: true,
          body: {
            expected_schema_version: activeTable.schema_version,
            items: enrichedOps,
          },
        },
      );
      const batch = res.batch;
      const deletedSet = new Set(batch.deleted_record_uids ?? []);
      const updatedByUid = new Map<string, RecordItem>();
      for (const u of batch.updated ?? []) {
        updatedByUid.set(u.record_uid, u);
      }
      const nextRecords: RecordItem[] = [];
      for (const r of records) {
        if (deletedSet.has(r.record_uid)) continue;
        const upd = updatedByUid.get(r.record_uid);
        nextRecords.push(upd ?? r);
      }
      for (const c of batch.created ?? []) {
        nextRecords.push(c);
      }
      records = nextRecords;
      const delta = (batch.created?.length ?? 0) - deletedSet.size;
      if (delta !== 0) {
        const nextCount = Math.max(0, activeTable.record_count + delta);
        activeTable = { ...activeTable, record_count: nextCount };
        tables = tables.map((tItem) =>
          tItem.table_uid === activeTable!.table_uid
            ? { ...tItem, record_count: nextCount }
            : tItem,
        );
      }
      if (hasActiveQuery()) {
        const limit = Math.min(200, Math.max(50, nextRecords.length));
        await loadActiveRecords(activeTable.table_uid, null, false, limit);
      }
      void refreshCurrencyAggregates(activeTable);
      kanbanRefreshSeq += 1;
      calendarRefreshSeq += 1;
      galleryRefreshSeq += 1;
      return true;
    } catch (e) {
      errorMsg = formatErr(e);
      return false;
    } finally {
      busy = false;
    }
  }

  async function handleGridCreateRecord(values?: Record<string, unknown>): Promise<RecordItem | null> {
    const prevUids = new Set(records.map((r) => r.record_uid));
    const ok = await handleGridBatch([{ op: "create", values: values ?? {} }]);
    if (!ok) return null;
    for (let i = records.length - 1; i >= 0; i -= 1) {
      const rec = records[i];
      if (rec && !prevUids.has(rec.record_uid)) return rec;
    }
    return null;
  }

  async function handleGridLoadMore(): Promise<void> {
    if (!activeTable || !hasMore || !nextCursor || loadingMoreRecords) return;
    try {
      await loadActiveRecords(activeTable.table_uid, nextCursor, true, 50);
    } catch (e) {
      errorMsg = formatErr(e);
    }
  }

  async function handleGridAddField(
    name: string,
    fieldType: string,
    config?: Record<string, unknown>,
  ): Promise<void> {
    if (!activeTable || !canWrite) return;
    const trimmed = name.trim();
    if (!trimmed) return;
    busy = true;
    errorMsg = null;
    try {
      await apiRequest(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(activeTable.table_uid)}/fields`,
        {
          method: "POST",
          csrf: true,
          body: {
            name: trimmed,
            field_type: fieldType,
            config,
            schema_lease_token: schemaLeaseToken ?? undefined,
            expected_schema_version: activeTable.schema_version,
          },
        },
      );
      await openTable(activeTable.table_uid);
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleGridRenameField(fieldUid: string, nextName: string): Promise<void> {
    if (!activeTable || !canWrite) return;
    const trimmed = nextName.trim();
    if (!trimmed) return;
    busy = true;
    errorMsg = null;
    try {
      await apiRequest(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(activeTable.table_uid)}/fields/${encodeURIComponent(fieldUid)}`,
        {
          method: "PATCH",
          csrf: true,
          body: {
            name: trimmed,
            schema_lease_token: schemaLeaseToken ?? undefined,
            expected_schema_version: activeTable.schema_version,
          },
        },
      );
      await openTable(activeTable.table_uid);
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleGridReorderFields(fieldUids: string[]): Promise<void> {
    if (!activeTable || !canWrite) return;
    busy = true;
    errorMsg = null;
    try {
      await apiRequest(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(activeTable.table_uid)}/fields/reorder`,
        {
          method: "POST",
          csrf: true,
          body: {
            field_uids: fieldUids,
            schema_lease_token: schemaLeaseToken ?? undefined,
            expected_schema_version: activeTable.schema_version,
          },
        },
      );
      await openTable(activeTable.table_uid);
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleGridDeleteField(fieldUid: string): Promise<void> {
    if (!activeTable || !canWrite) return;
    const field = activeTable.fields.find((f) => f.field_uid === fieldUid);
    if (!field || field.is_primary) return;
    if (fieldsDrawerOpen) {
      settingsFieldUid = field.field_uid;
      syncSettingsDraftFromField(field);
      await handleStartDeleteField(field, "drawer");
    } else {
      settingsFieldUid = null;
      await handleStartDeleteField(field, "modal");
    }
  }

  async function handleGridReorderRecords(recordUids: string[]): Promise<void> {
    if (!activeTable || !canWrite || recordUids.length === 0) return;
    busy = true;
    errorMsg = null;
    try {
      await apiRequest(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(activeTable.table_uid)}/records/reorder`,
        {
          method: "POST",
          csrf: true,
          body: {
            record_uids: recordUids,
            expected_schema_version: activeTable.schema_version,
          },
        },
      );
      const byUid = new Map(records.map((r) => [r.record_uid, r]));
      const reordered: RecordItem[] = [];
      const seen = new Set<string>();
      for (let i = 0; i < recordUids.length; i += 1) {
        const uid = recordUids[i];
        if (!uid) continue;
        const rec = byUid.get(uid);
        if (rec) {
          reordered.push({ ...rec, position: i });
          seen.add(uid);
        }
      }
      for (const rec of records) {
        if (!seen.has(rec.record_uid)) {
          reordered.push(rec);
        }
      }
      records = reordered;
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleCreateTable(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    const trimmed = newTableName.trim();
    if (!trimmed || !canWrite) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      const res = await apiRequest<{ table: TableDetail }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables`,
        {
          method: "POST",
          csrf: true,
          body: { name: trimmed },
        },
      );
      newTableName = "";
      await loadTables(res.table.table_uid, true);
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  function syncTableMetaDraft(table: TableDetail | null): void {
    tableMetaNameDraft = table?.name ?? "";
    tableMetaDescDraft = table?.description ?? "";
  }

  function startRenameTable(target: { table_uid: string; name: string }): void {
    if (!canWrite || busy) return;
    if (gridControls.fullscreen) {
      gridRef?.triggerFullscreen();
    }
    fieldsDrawerOpen = false;
    errorMsg = null;
    infoMsg = null;
    renamingTableUid = target.table_uid;
    renameTableDraft = target.name;
    void tick().then(() => {
      if (renamingTableUid === target.table_uid && renameTableInputEl) {
        renameTableInputEl.scrollIntoView({ block: "nearest", inline: "nearest" });
        renameTableInputEl.focus();
        renameTableInputEl.select();
      }
    });
  }

  function cancelRenameTable(): void {
    renamingTableUid = null;
    renameTableDraft = "";
  }

  function handleRenameTableKeydown(ev: KeyboardEvent): void {
    if (ev.key === "Escape") {
      ev.preventDefault();
      ev.stopPropagation();
      cancelRenameTable();
    }
  }

  async function saveRenameTable(
    targetUid: string,
    nextNameRaw: string,
    nextDescRaw?: string,
  ): Promise<boolean> {
    if (!canWrite || busy) return false;
    const trimmed = nextNameRaw.trim();
    const nameLen = [...trimmed].length;
    if (nameLen === 0 || nameLen > 120) {
      errorMsg = ft("table.name.invalid");
      return false;
    }
    const descClean = nextDescRaw !== undefined ? nextDescRaw.trim() : undefined;
    if (descClean !== undefined && [...descClean].length > 2000) {
      errorMsg = ft("table.description.invalid");
      return false;
    }
    const currentDetail = activeTable?.table_uid === targetUid ? activeTable : null;
    const currentSummary = tables.find((x) => x.table_uid === targetUid) ?? null;
    const curName = currentDetail?.name ?? currentSummary?.name ?? "";
    const curDesc = currentDetail?.description ?? currentSummary?.description ?? "";
    if (trimmed === curName && (descClean === undefined || descClean === curDesc)) {
      cancelRenameTable();
      return true;
    }
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      const expectedSchemaVer = currentDetail?.schema_version ?? currentSummary?.schema_version;
      const leaseTok =
        schemaLeaseToken && schemaLeaseTableUid === targetUid ? schemaLeaseToken : undefined;
      const body: Record<string, unknown> = {
        name: trimmed,
        schema_lease_token: leaseTok,
        expected_schema_version: expectedSchemaVer,
      };
      if (descClean !== undefined) {
        body.description = descClean;
      }
      const res = await apiRequest<{ table: TableDetail }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(targetUid)}`,
        {
          method: "PATCH",
          csrf: true,
          body,
        },
      );
      const updated = res.table;
      tables = tables.map((tItem) =>
        tItem.table_uid === updated.table_uid
          ? {
              ...tItem,
              name: updated.name,
              description: updated.description,
              primary_field_uid: updated.primary_field_uid,
              schema_version: updated.schema_version,
              field_count: updated.fields.length,
              record_count: updated.record_count,
            }
          : tItem,
      );
      if (activeTable?.table_uid === updated.table_uid) {
        activeTable = updated;
        syncTableMetaDraft(updated);
      }
      cancelRenameTable();
      infoMsg =
        descClean !== undefined ? ft("tables.meta_saved_notice") : ft("tables.renamed_notice");
      return true;
    } catch (e) {
      errorMsg = formatErr(e);
      if (activeTable?.table_uid === targetUid) {
        void refreshLeases(targetUid);
      }
      return false;
    } finally {
      busy = false;
    }
  }

  async function handleDuplicateStructure(
    target?: { table_uid: string; name: string },
  ): Promise<void> {
    const src = target ?? activeTable;
    if (!src || !canWrite || busy) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      const copyName = `${src.name}${ft("tables.duplicate_suffix")}`;
      const res = await apiRequest<{ table: TableDetail }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(src.table_uid)}/duplicate-structure`,
        {
          method: "POST",
          csrf: true,
          body: { name: copyName },
        },
      );
      infoMsg = ft("tables.duplicated_notice");
      await loadTables(res.table.table_uid, true);
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  function closeTabCtxMenu(): void {
    if (!tabCtxMenu) return;
    tabCtxSeq += 1;
    tabCtxMenu = null;
  }

  async function refineTabCtxMenuPosition(seq: number): Promise<void> {
    await tick();
    if (seq !== tabCtxSeq || !tabCtxMenu || !tabCtxMenuEl || typeof window === "undefined") return;
    const cur = tabCtxMenu;
    const rect = tabCtxMenuEl.getBoundingClientRect();
    const cbLeft = rect.left - cur.left;
    const cbTop = rect.top - cur.top;
    const pad = 8;
    const clampedX = Math.max(
      pad,
      Math.min(cur.x, Math.max(pad, window.innerWidth - rect.width - pad)),
    );
    const clampedY = Math.max(
      pad,
      Math.min(cur.y, Math.max(pad, window.innerHeight - rect.height - pad)),
    );
    const nextLeft = Math.round(clampedX - cbLeft);
    const nextTop = Math.round(clampedY - cbTop);
    if (nextLeft !== cur.left || nextTop !== cur.top) {
      tabCtxMenu = { ...cur, left: nextLeft, top: nextTop };
    }
  }

  function openTabCtxMenu(
    ev: MouseEvent,
    target: { kind: "table"; item: TableSummary } | { kind: "workbook"; item: WorkbookListItem },
  ): void {
    if (!canWrite || busy) return;
    if (
      (target.kind === "table" && renamingTableUid === target.item.table_uid) ||
      (target.kind === "workbook" && renamingWorkbookUid === target.item.workbook_uid)
    ) {
      return;
    }
    ev.preventDefault();
    ev.stopPropagation();
    const seq = ++tabCtxSeq;
    tabCtxMenu = {
      ...target,
      x: ev.clientX,
      y: ev.clientY,
      left: ev.clientX,
      top: ev.clientY,
    };
    void refineTabCtxMenuPosition(seq);
  }

  function openDeleteResourceModal(target: PendingDeleteResource): void {
    if (!canWrite || busy) return;
    closeTabCtxMenu();
    errorMsg = null;
    infoMsg = null;
    pendingDeleteResource = target;
  }

  function closeDeleteResourceModal(): void {
    if (busy) return;
    pendingDeleteResource = null;
  }

  async function handleConfirmDeleteResource(): Promise<void> {
    if (!canWrite || busy || !pendingDeleteResource) return;
    const target = pendingDeleteResource;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      if (target.kind === "table") {
        if (pendingLayoutSave?.tableUid === target.uid) {
          if (layoutSaveTimer !== null) {
            clearTimeout(layoutSaveTimer);
            layoutSaveTimer = null;
          }
          pendingLayoutSave = null;
        }
        await apiRequest<{ ok: boolean }>(
          `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(target.uid)}`,
          {
            method: "DELETE",
            csrf: true,
          },
        );
        pendingDeleteResource = null;
        if (renamingTableUid === target.uid) {
          cancelRenameTable();
        }
        if (relationTargetTableUid === target.uid) {
          relationTargetTableUid = "";
        }
        if (detailTableUid === target.uid || (activeTable?.table_uid === target.uid && detailRecordUid)) {
          detailRecordUid = null;
          detailTableUid = null;
          lastSyncedDeepLinkKey = "";
        }
        if (leaseCtrl.schemaLeaseTableUid === target.uid) {
          leaseCtrl.schemaLeaseToken = null;
          leaseCtrl.schemaLeaseTableUid = null;
        }
        if (activeTable?.table_uid === target.uid) {
          fieldsDrawerOpen = false;
          lockDrawerOpen = false;
          batchModalOpen = false;
          creatingRecord = false;
          aiTableOpsOpen = false;
          aiAutofillOpen = false;
          sampleDrawerOpen = false;
          pendingDeleteFieldUid = null;
          pendingDeleteField = null;
          formulaEditorFieldUid = null;
          editingRedactedFields = {};
          leaseCtrl.clearEditingRecordState();
          leaseCtrl.setActiveTable(null);
          const remaining = tables.filter((x) => x.table_uid !== target.uid);
          const nextUid = remaining[0]?.table_uid;
          activeTable = null;
          await loadTables(nextUid, true);
          if (!nextUid && !activeTable) {
            lastSyncedInitialTableUid = null;
            onNavigate?.(`/projects/${encodeURIComponent(projectUid)}/tables`);
          }
        } else {
          tables = tables.filter((x) => x.table_uid !== target.uid);
        }
        infoMsg = ft("tables.deleted_recycle_notice", { name: target.name });
      } else {
        await apiRequest<{ ok: boolean; deleted?: boolean }>(
          `/api/v1/projects/${encodeURIComponent(projectUid)}/workbooks/${encodeURIComponent(target.uid)}`,
          {
            method: "DELETE",
            csrf: true,
          },
        );
        pendingDeleteResource = null;
        if (renamingWorkbookUid === target.uid) {
          cancelRenameWorkbook();
        }
        workbooksList = workbooksList.filter((w) => w.workbook_uid !== target.uid);
        if (workbooksList.length === 0 && resourceTypeFilter === "workbooks") {
          resourceTypeFilter = "all";
        }
        await loadWorkbooks();
        if (workbooksList.length === 0 && resourceTypeFilter === "workbooks") {
          resourceTypeFilter = "all";
        }
        infoMsg = ft("tables.workbook.deleted_recycle_notice", { name: target.name });
      }
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleAddField(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    if (!activeTable || !canWrite) return;
    const trimmed = newFieldName.trim();
    if (!trimmed) return;
    busy = true;
    errorMsg = null;
    try {
      let config: Record<string, unknown> | undefined;
      if (newFieldType === "text" && newFieldMultiline) {
        config = { multiline: true };
      } else if (
        newFieldType === "decimal" ||
        newFieldType === "percent" ||
        newFieldType === "currency"
      ) {
        const cfg: Record<string, unknown> = {
          rounding: newFieldRounding,
        };
        const parsedScale = Number.parseInt(newFieldScale, 10);
        if (!Number.isNaN(parsedScale) && parsedScale >= 0) {
          cfg.scale = parsedScale;
        }
        if (newFieldType === "currency") {
          cfg.default_currency = newFieldDefaultCurrency;
        }
        config = cfg;
      } else if (isSelectFieldType(newFieldType)) {
        config = {
          options: parseCommaOptions(newFieldOptionsInput),
        };
      } else if (newFieldType === "auto_number") {
        const trimmedPrefix = newFieldAutoPrefix.trim();
        if (trimmedPrefix !== "") {
          config = { prefix: trimmedPrefix };
        }
      }
      await apiRequest(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(activeTable.table_uid)}/fields`,
        {
          method: "POST",
          csrf: true,
          body: {
            name: trimmed,
            field_type: newFieldType,
            config,
            schema_lease_token: schemaLeaseToken ?? undefined,
            expected_schema_version: activeTable.schema_version,
          },
        },
      );
      newFieldName = "";
      newFieldMultiline = false;
      newFieldScale = "2";
      newFieldRounding = "half_up";
      newFieldDefaultCurrency = "CNY";
      newFieldOptionsInput = "";
      newFieldAutoPrefix = "";
      await openTable(activeTable.table_uid);
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  function startClassicFieldRename(field: FieldDef): void {
    if (!canWrite || busy) return;
    classicRenamingFieldUid = field.field_uid;
    classicRenameFieldDraft = field.name;
    classicRenameComposing = false;
    void tick().then(() => {
      classicRenameInputEl?.focus();
      classicRenameInputEl?.select();
    });
  }

  function cancelClassicFieldRename(): void {
    classicRenamingFieldUid = null;
    classicRenameFieldDraft = "";
    classicRenameComposing = false;
  }

  async function saveClassicFieldRename(field: FieldDef): Promise<void> {
    if (classicRenamingFieldUid !== field.field_uid) return;
    const trimmed = classicRenameFieldDraft.trim();
    if (!trimmed || trimmed === field.name) {
      cancelClassicFieldRename();
      return;
    }
    classicRenamingFieldUid = null;
    await handleGridRenameField(field.field_uid, trimmed);
  }

  function handleClassicFieldRenameKeyDown(ev: KeyboardEvent, field: FieldDef): void {
    if (ev.isComposing || classicRenameComposing || ev.key === "Process" || ev.keyCode === 229) {
      return;
    }
    if (ev.key === "Enter") {
      ev.preventDefault();
      void saveClassicFieldRename(field);
    } else if (ev.key === "Escape") {
      ev.preventDefault();
      cancelClassicFieldRename();
    }
  }

  function startRenameField(field: FieldDef): void {
    renamingFieldUid = field.field_uid;
    renameFieldDraft = field.name;
  }

  async function saveRenameField(fieldUid: string): Promise<void> {
    if (!activeTable || !canWrite) return;
    const trimmed = renameFieldDraft.trim();
    if (!trimmed) return;
    busy = true;
    errorMsg = null;
    try {
      await apiRequest(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(activeTable.table_uid)}/fields/${encodeURIComponent(fieldUid)}`,
        {
          method: "PATCH",
          csrf: true,
          body: {
            name: trimmed,
            schema_lease_token: schemaLeaseToken ?? undefined,
            expected_schema_version: activeTable.schema_version,
          },
        },
      );
      renamingFieldUid = null;
      await openTable(activeTable.table_uid);
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function toggleFieldIndex(field: FieldDef): Promise<void> {
    if (!activeTable || !canWrite) return;
    busy = true;
    errorMsg = null;
    try {
      await apiRequest(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(activeTable.table_uid)}/fields/${encodeURIComponent(field.field_uid)}`,
        {
          method: "PATCH",
          csrf: true,
          body: {
            is_indexed: !field.is_indexed,
            schema_lease_token: schemaLeaseToken ?? undefined,
            expected_schema_version: activeTable.schema_version,
          },
        },
      );
      await openTable(activeTable.table_uid);
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function moveField(index: number, delta: number): Promise<void> {
    if (!activeTable || !canWrite) return;
    const nextIdx = index + delta;
    if (nextIdx < 0 || nextIdx >= activeTable.fields.length) return;
    const uids = activeTable.fields.map((f) => f.field_uid);
    const [moved] = uids.splice(index, 1);
    if (!moved) return;
    uids.splice(nextIdx, 0, moved);
    busy = true;
    errorMsg = null;
    try {
      await apiRequest(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(activeTable.table_uid)}/fields/reorder`,
        {
          method: "POST",
          csrf: true,
          body: {
            field_uids: uids,
            schema_lease_token: schemaLeaseToken ?? undefined,
            expected_schema_version: activeTable.schema_version,
          },
        },
      );
      await openTable(activeTable.table_uid);
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  function toggleOptionManager(fieldUid: string): void {
    errorMsg = null;
    if (managingOptionsFieldUid === fieldUid) {
      managingOptionsFieldUid = null;
      renamingOptionKey = null;
      pendingDeleteOption = null;
      mergeTargetOptionId = "";
      newOptionLabel = "";
    } else {
      managingOptionsFieldUid = fieldUid;
      renamingOptionKey = null;
      pendingDeleteOption = null;
      mergeTargetOptionId = "";
      newOptionLabel = "";
    }
  }

  function startRenameOption(fieldUid: string, opt: SelectOption): void {
    renamingOptionKey = `${fieldUid}:${opt.id}`;
    renameOptionDraft = opt.label;
    pendingDeleteOption = null;
  }

  async function saveRenameOption(fieldUid: string, optionId: string): Promise<void> {
    if (!activeTable || !canWrite) return;
    const trimmed = renameOptionDraft.trim();
    if (!trimmed) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(activeTable.table_uid)}/fields/${encodeURIComponent(fieldUid)}/options/${encodeURIComponent(optionId)}`,
        {
          method: "PATCH",
          csrf: true,
          body: {
            label: trimmed,
            schema_lease_token: schemaLeaseToken ?? undefined,
            expected_schema_version: activeTable.schema_version,
          },
        },
      );
      renamingOptionKey = null;
      renameOptionDraft = "";
      infoMsg = ft("tables.options.rename_success");
      await openTable(activeTable.table_uid);
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleAddOption(field: FieldDef): Promise<void> {
    if (!activeTable || !canWrite) return;
    const trimmed = newOptionLabel.trim();
    if (!trimmed) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      const existing = getFieldOptions(field);
      const nextOptions = [
        ...existing,
        { id: "", label: trimmed, order: existing.length },
      ];
      await apiRequest(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(activeTable.table_uid)}/fields/${encodeURIComponent(field.field_uid)}`,
        {
          method: "PATCH",
          csrf: true,
          body: {
            config: {
              ...(field.config ?? {}),
              options: nextOptions,
            },
            schema_lease_token: schemaLeaseToken ?? undefined,
            expected_schema_version: activeTable.schema_version,
          },
        },
      );
      newOptionLabel = "";
      await openTable(activeTable.table_uid);
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function startDeleteOptionImpact(fieldUid: string, opt: SelectOption): Promise<void> {
    if (!activeTable || !canWrite) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    renamingOptionKey = null;
    try {
      const res = await apiRequest<{ impact: OptionImpactPreview }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(activeTable.table_uid)}/fields/${encodeURIComponent(fieldUid)}/options/${encodeURIComponent(opt.id)}/impact`,
      );
      pendingDeleteOption = {
        field_uid: fieldUid,
        option_id: res.impact.option_id,
        option_label: res.impact.option_label ?? opt.label,
        affected_record_count: res.impact.affected_record_count,
        sample_record_uids: res.impact.sample_record_uids ?? [],
      };
      mergeTargetOptionId = "";
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function confirmDeleteOrMergeOption(): Promise<void> {
    if (!activeTable || !canWrite || !pendingDeleteOption) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    const target = pendingDeleteOption;
    try {
      const res = await apiRequest<{
        result?: { affected_record_count?: number };
        affected_record_count?: number;
      }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(activeTable.table_uid)}/fields/${encodeURIComponent(target.field_uid)}/options/${encodeURIComponent(target.option_id)}/delete`,
        {
          method: "POST",
          csrf: true,
          body: {
            merge_into_option_id: mergeTargetOptionId || undefined,
            schema_lease_token: schemaLeaseToken ?? undefined,
            expected_schema_version: activeTable.schema_version,
          },
        },
      );
      const affected =
        res.result?.affected_record_count ??
        res.affected_record_count ??
        target.affected_record_count;
      pendingDeleteOption = null;
      mergeTargetOptionId = "";
      infoMsg = ft("tables.options.delete_success", { count: affected });
      await openTable(activeTable.table_uid);
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  function syncSettingsDraftFromField(field: FieldDef): void {
    settingsDescDraft = field.description ?? "";
    settingsDefaultDraft = editCellValue(field.default_value);
    settingsRequiredDraft = Boolean(field.is_required);
    settingsUniqueDraft = Boolean(field.is_unique);
    const sp = getSensitivePolicy(field);
    settingsSensitiveEnabled = Boolean(sp?.enabled);
    const vRoles = sp?.allow_view_roles ?? sp?.view_roles ?? [];
    const eRoles = sp?.allow_edit_roles ?? sp?.edit_roles ?? [];
    settingsAllowEditorView = vRoles.includes("editor");
    settingsAllowViewerView = vRoles.includes("viewer");
    settingsAllowEditorEdit = eRoles.includes("editor");
    settingsAllowOutbound = Boolean(sp?.allow_outbound);
    settingsAllowModel = Boolean(sp?.allow_model);
    settingsAllowAgent = Boolean(sp?.allow_agent);
    convertTargetType = field.field_type;
  }

  function toggleFieldSettings(field: FieldDef): void {
    errorMsg = null;
    infoMsg = null;
    if (settingsFieldUid === field.field_uid) {
      settingsFieldUid = null;
      convertPreview = null;
      convertPreviewFieldUid = null;
      pendingDeleteFieldUid = null;
      pendingDeleteField = null;
      deleteReplacementFieldUid = "";
      return;
    }
    settingsFieldUid = field.field_uid;
    syncSettingsDraftFromField(field);
    convertPreview = null;
    convertPreviewFieldUid = null;
    pendingDeleteFieldUid = null;
    pendingDeleteField = null;
    deleteReplacementFieldUid = "";
  }

  async function saveFieldSettings(field: FieldDef): Promise<void> {
    if (!activeTable || !canWrite) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      const body: Record<string, unknown> = {
        description: settingsDescDraft.trim(),
        is_required: settingsRequiredDraft,
        is_unique: settingsUniqueDraft,
        schema_lease_token: schemaLeaseToken ?? undefined,
        expected_schema_version: activeTable.schema_version,
      };
      const trimmedDef = settingsDefaultDraft.trim();
      if (trimmedDef !== "") {
        if (field.field_type === "integer") {
          const parsed = Number.parseInt(trimmedDef, 10);
          body.default_value = Number.isNaN(parsed) ? trimmedDef : parsed;
        } else if (field.field_type === "checkbox") {
          body.default_value = trimmedDef === "true" || trimmedDef === "1";
        } else {
          body.default_value = field.field_type === "text" ? settingsDefaultDraft : trimmedDef;
        }
      } else if (field.default_value !== null && field.default_value !== undefined) {
        body.default_value = null;
      }
      if (isProjectAdmin) {
        const viewRoles = ["root_admin", "team_owner", "team_admin", "project_admin"];
        if (settingsAllowEditorView) viewRoles.push("editor");
        if (settingsAllowViewerView) viewRoles.push("viewer");
        const editRoles = ["root_admin", "team_owner", "team_admin", "project_admin"];
        if (settingsAllowEditorEdit) editRoles.push("editor");
        const exportRoles = ["root_admin", "team_owner", "team_admin", "project_admin"];
        body.config = {
          ...(field.config ?? {}),
          sensitive_policy: {
            enabled: settingsSensitiveEnabled,
            classification: settingsSensitiveEnabled ? "confidential" : "",
            allow_view_roles: viewRoles,
            allow_edit_roles: editRoles,
            allow_export_roles: exportRoles,
            allow_outbound: settingsAllowOutbound,
            allow_model: settingsAllowModel,
            allow_agent: settingsAllowAgent,
          },
        };
      }
      await apiRequest(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(activeTable.table_uid)}/fields/${encodeURIComponent(field.field_uid)}`,
        {
          method: "PATCH",
          csrf: true,
          body,
        },
      );
      infoMsg = ft("tables.field.save_settings_success");
      await openTable(activeTable.table_uid);
      const updated = activeTable?.fields.find((f) => f.field_uid === field.field_uid);
      if (updated) {
        syncSettingsDraftFromField(updated);
      }
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleSetPrimaryField(fieldUid: string): Promise<void> {
    if (!activeTable || !canWrite) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      await apiRequest(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(activeTable.table_uid)}/fields/${encodeURIComponent(fieldUid)}/set-primary`,
        {
          method: "POST",
          csrf: true,
          body: {
            schema_lease_token: schemaLeaseToken ?? undefined,
            expected_schema_version: activeTable.schema_version,
          },
        },
      );
      infoMsg = ft("tables.field.set_primary_success");
      await openTable(activeTable.table_uid);
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handlePreviewConvertField(field: FieldDef): Promise<void> {
    if (!activeTable || !canWrite) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      const res = await apiRequest<{ preview: TypeConversionPreview }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(activeTable.table_uid)}/fields/${encodeURIComponent(field.field_uid)}/convert-preview`,
        {
          method: "POST",
          csrf: true,
          body: {
            to_type: convertTargetType,
          },
        },
      );
      convertPreview = res.preview;
      convertPreviewFieldUid = field.field_uid;
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleConfirmConvertField(field: FieldDef): Promise<void> {
    if (!activeTable || !canWrite) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      const res = await apiRequest<{
        result?: { converted_count?: number; preserved_failed_count?: number };
      }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(activeTable.table_uid)}/fields/${encodeURIComponent(field.field_uid)}/convert`,
        {
          method: "POST",
          csrf: true,
          body: {
            to_type: convertTargetType,
            failure_mode: "preserve_failed_cells",
            schema_lease_token: schemaLeaseToken ?? undefined,
            expected_schema_version: activeTable.schema_version,
          },
        },
      );
      convertPreview = null;
      convertPreviewFieldUid = null;
      infoMsg = ft("tables.field.convert_success", {
        converted: res.result?.converted_count ?? 0,
        preserved: res.result?.preserved_failed_count ?? 0,
      });
      await openTable(activeTable.table_uid);
      const updated = activeTable?.fields.find((f) => f.field_uid === field.field_uid);
      if (updated) {
        syncSettingsDraftFromField(updated);
      }
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  function toggleRelationForm(): void {
    relationFormOpen = !relationFormOpen;
    if (relationFormOpen) {
      derivedFormOpen = false;
      formulaFormOpen = false;
      const validExisting = tables.some((tItem) => tItem.table_uid === relationTargetTableUid);
      if (!validExisting) {
        const other = tables.find((tItem) => tItem.table_uid !== activeTable?.table_uid);
        relationTargetTableUid = other?.table_uid ?? tables[0]?.table_uid ?? "";
      }
    }
  }

  async function handleCreateRelation(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    if (!activeTable || !canWrite) return;
    const trimmedName = relationName.trim();
    const targetUid = relationTargetTableUid.trim();
    if (!trimmedName || !targetUid) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      const body: Record<string, unknown> = {
        name: trimmedName,
        target_table_uid: targetUid,
        cardinality: relationCardinality,
        is_bidirectional: relationBidirectional,
      };
      const trimmedReverse = relationReverseName.trim();
      if (relationBidirectional && trimmedReverse) {
        body.reverse_field_name = trimmedReverse;
      }
      await apiRequest<CreateRelationResponse>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(activeTable.table_uid)}/relations`,
        {
          method: "POST",
          csrf: true,
          body,
        },
      );
      relationName = "";
      relationReverseName = "";
      relationFormOpen = false;
      const listRes = await apiRequest<{ tables: TableSummary[] }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables`,
      );
      tables = listRes.tables;
      await openTable(activeTable.table_uid);
      infoMsg = ft("tables.relation.created_notice");
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  function getRelationTargetTableUid(field: FieldDef): string {
    const raw = field.config?.target_table_uid;
    return typeof raw === "string" ? raw.trim() : "";
  }

  async function loadDerivedTargetFields(relationFieldUid: string): Promise<void> {
    const seq = ++derivedTargetLoadSeq;
    const relField = activeRelationFields.find((f) => f.field_uid === relationFieldUid);
    const targetTableUid = relField ? getRelationTargetTableUid(relField) : "";
    if (!targetTableUid) {
      derivedTargetFields = [];
      derivedTargetFieldUid = "";
      derivedTargetLoading = false;
      return;
    }
    derivedTargetLoading = true;
    try {
      const res = await apiRequest<{ table: TableDetail }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(targetTableUid)}`,
      );
      if (seq !== derivedTargetLoadSeq) return;
      const fields = Array.isArray(res.table?.fields) ? res.table.fields : [];
      derivedTargetFields = fields;
      if (!fields.some((f) => f.field_uid === derivedTargetFieldUid)) {
        derivedTargetFieldUid = "";
      }
    } catch (e) {
      if (seq !== derivedTargetLoadSeq) return;
      derivedTargetFields = [];
      derivedTargetFieldUid = "";
      errorMsg = formatErr(e);
    } finally {
      if (seq === derivedTargetLoadSeq) {
        derivedTargetLoading = false;
      }
    }
  }

  function toggleDerivedForm(): void {
    derivedFormOpen = !derivedFormOpen;
    if (derivedFormOpen) {
      relationFormOpen = false;
      formulaFormOpen = false;
      if (activeRelationFields.length > 0) {
        const hasValid = activeRelationFields.some(
          (f) => f.field_uid === derivedRelationFieldUid,
        );
        if (!hasValid) {
          derivedRelationFieldUid = activeRelationFields[0]!.field_uid;
          derivedTargetFieldUid = "";
          void loadDerivedTargetFields(derivedRelationFieldUid);
        } else if (derivedTargetFields.length === 0) {
          void loadDerivedTargetFields(derivedRelationFieldUid);
        }
      } else {
        derivedRelationFieldUid = "";
        derivedTargetFieldUid = "";
        derivedTargetFields = [];
      }
    }
  }

  function handleDerivedRelationChange(ev: Event): void {
    const target = ev.currentTarget as HTMLSelectElement;
    derivedRelationFieldUid = target.value;
    derivedTargetFieldUid = "";
    void loadDerivedTargetFields(derivedRelationFieldUid);
  }

  async function handleCreateDerivedField(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    if (!activeTable || !canWrite) return;
    const trimmedName = derivedName.trim();
    const relUid = derivedRelationFieldUid.trim();
    const tgtUid = derivedTargetFieldUid.trim();
    if (!trimmedName || !relUid || !tgtUid) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      const config: Record<string, unknown> =
        derivedKind === "rollup"
          ? {
              relation_field_uid: relUid,
              target_field_uid: tgtUid,
              op: derivedRollupOp,
            }
          : {
              relation_field_uid: relUid,
              target_field_uid: tgtUid,
            };
      await apiRequest(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(activeTable.table_uid)}/fields`,
        {
          method: "POST",
          csrf: true,
          body: {
            name: trimmedName,
            field_type: derivedKind,
            config,
            schema_lease_token: schemaLeaseToken ?? undefined,
            expected_schema_version: activeTable.schema_version,
          },
        },
      );
      derivedName = "";
      derivedTargetFieldUid = "";
      derivedFormOpen = false;
      const listRes = await apiRequest<{ tables: TableSummary[] }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables`,
      );
      tables = listRes.tables;
      await openTable(activeTable.table_uid);
      infoMsg = ft("tables.derived.created_notice");
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  function toggleFormulaForm(): void {
    formulaFormOpen = !formulaFormOpen;
    if (formulaFormOpen) {
      relationFormOpen = false;
      derivedFormOpen = false;
    }
  }

  function openFormulaEditor(field: FieldDef): void {
    errorMsg = null;
    infoMsg = null;
    formulaFormOpen = false;
    fieldsDrawerOpen = false;
    formulaEditorFieldUid = field.field_uid;
  }

  function closeFormulaEditor(): void {
    formulaEditorFieldUid = null;
  }

  async function handleCreateFormulaField(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    if (!activeTable || !canWrite) return;
    const trimmed = formulaNewFieldName.trim();
    if (!trimmed) return;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    const targetTableUid = activeTable.table_uid;
    try {
      const res = await apiRequest<{ field?: FieldDef }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(targetTableUid)}/fields`,
        {
          method: "POST",
          csrf: true,
          body: {
            name: trimmed,
            field_type: "formula",
            schema_lease_token: schemaLeaseToken ?? undefined,
            expected_schema_version: activeTable.schema_version,
          },
        },
      );
      formulaNewFieldName = "";
      formulaFormOpen = false;
      const listRes = await apiRequest<{ tables: TableSummary[] }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables`,
      );
      tables = listRes.tables;
      await openTable(targetTableUid);
      const createdUid =
        res?.field?.field_uid ??
        activeTable?.fields.find((f) => f.field_type === "formula" && f.name === trimmed)
          ?.field_uid ??
        null;
      if (createdUid) {
        formulaEditorFieldUid = createdUid;
      }
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleFormulaSaved(): Promise<void> {
    if (!activeTable) return;
    await openTable(activeTable.table_uid);
    kanbanRefreshSeq += 1;
    calendarRefreshSeq += 1;
    galleryRefreshSeq += 1;
    infoMsg = ft("tables.formula.saved_notice");
  }

  function formatDepConsumerKind(kind: string): string {
    const normalized = kind.trim().toLowerCase();
    const key = `tables.deps.kind_${normalized}`;
    const translated = ft(key);
    return translated === key ? kind : translated;
  }

  function getDeleteReplacementCandidates(
    preview: FieldDeletePreview,
    allFields: FieldDef[],
  ): FieldDef[] {
    const byUid = new Map(allFields.map((f) => [f.field_uid, f]));
    if (
      Array.isArray(preview.replacement_candidates) &&
      preview.replacement_candidates.length > 0
    ) {
      const matched: FieldDef[] = [];
      for (const uid of preview.replacement_candidates) {
        if (uid === preview.field_uid) continue;
        const found = byUid.get(uid);
        if (found) matched.push(found);
      }
      if (matched.length > 0) return matched;
    }
    return allFields.filter((other) => other.field_uid !== preview.field_uid);
  }

  function cancelDeleteField(): void {
    pendingDeleteFieldUid = null;
    pendingDeleteField = null;
    deleteReplacementFieldUid = "";
    if (!fieldsDrawerOpen) {
      settingsFieldUid = null;
    }
  }

  async function handleStartDeleteField(
    field: FieldDef,
    presentation: "drawer" | "modal" = fieldsDrawerOpen ? "drawer" : "modal",
  ): Promise<void> {
    if (!activeTable || !canWrite) return;
    const seq = ++deletePreviewSeq;
    deleteFieldPresentation = presentation;
    pendingDeleteFieldUid = field.field_uid;
    pendingDeleteField = null;
    deleteReplacementFieldUid = "";
    busy = true;
    errorMsg = null;
    infoMsg = null;
    try {
      const res = await apiRequest<{ preview: FieldDeletePreview }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(activeTable.table_uid)}/fields/${encodeURIComponent(field.field_uid)}/delete-preview`,
      );
      if (seq !== deletePreviewSeq || pendingDeleteFieldUid !== field.field_uid) return;
      pendingDeleteField = res.preview;
      deleteReplacementFieldUid = "";
    } catch (e) {
      if (seq !== deletePreviewSeq) return;
      pendingDeleteFieldUid = null;
      pendingDeleteField = null;
      errorMsg = formatErr(e);
    } finally {
      if (seq === deletePreviewSeq) {
        busy = false;
      }
    }
  }

  async function handleConfirmDeleteField(): Promise<void> {
    if (!activeTable || !canWrite || !pendingDeleteField) return;
    const currentTableUid = activeTable.table_uid;
    busy = true;
    errorMsg = null;
    infoMsg = null;
    const targetUid = pendingDeleteField.field_uid;
    try {
      await apiRequest(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(currentTableUid)}/fields/${encodeURIComponent(targetUid)}`,
        {
          method: "DELETE",
          csrf: true,
          body: {
            confirm: true,
            replacement_field_uid: deleteReplacementFieldUid || undefined,
            schema_lease_token: schemaLeaseToken ?? undefined,
            expected_schema_version: activeTable.schema_version,
          },
        },
      );
      pendingDeleteFieldUid = null;
      pendingDeleteField = null;
      deleteReplacementFieldUid = "";
      settingsFieldUid = null;
      infoMsg = ft("tables.field.delete_success");
      kanbanRefreshSeq += 1;
      calendarRefreshSeq += 1;
      galleryRefreshSeq += 1;
      await loadTables(currentTableUid);
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  function convertSampleStatusLabel(status: string): string {
    if (status === "ok") return ft("tables.field.convert_sample_status_ok");
    if (status === "lossy") return ft("tables.field.convert_sample_status_lossy");
    return ft("tables.field.convert_sample_status_failed");
  }

  function toggleMultiSelectOption(fieldUid: string, optionId: string, checked: boolean): void {
    const current = recordMultiDraft[fieldUid] ?? [];
    const next = checked
      ? current.includes(optionId)
        ? current
        : [...current, optionId]
      : current.filter((id) => id !== optionId);
    recordMultiDraft = { ...recordMultiDraft, [fieldUid]: next };
  }

  function canonicalExistingFieldValue(cellVal: unknown, field: FieldDef): unknown {
    if (cellVal === null || cellVal === undefined) return null;
    if (isReferenceField(field.field_type)) {
      if (isResolvedReferenceValue(cellVal)) {
        return cellVal.stale ? null : cellVal.ref_uid;
      }
      if (typeof cellVal === "string") return cellVal.trim() === "" ? null : cellVal.trim();
      return cellVal;
    }
    if (field.field_type === "currency") {
      if (isCurrencyValue(cellVal)) {
        return { amount: String(cellVal.amount).trim(), currency: cellVal.currency.trim() };
      }
      return cellVal;
    }
    if (field.field_type === "checkbox") {
      return cellVal === true;
    }
    if (field.field_type === "multi_select") {
      const arr = Array.isArray(cellVal)
        ? cellVal.filter((x): x is string => typeof x === "string")
        : [];
      return arr.length === 0 ? null : arr;
    }
    if (field.field_type === "duration") {
      return formatDurationHms(cellVal);
    }
    if (field.field_type === "text") {
      const s = editCellValue(cellVal);
      return s === "" ? null : s;
    }
    const s = editCellValue(cellVal).trim();
    return s === "" ? null : s;
  }

  async function startNewRecord(prefill?: Record<string, unknown>): Promise<void> {
    if (!activeTable) return;
    if (editingRecordUid && editingRecordLeaseToken) {
      await releaseActiveRecordLease();
    }
    await refreshReferenceCandidates(activeTable);
    const draft: Record<string, string> = {};
    const ccyDraft: Record<string, string> = {};
    const boolDraft: Record<string, boolean> = {};
    const multiDraft: Record<string, string[]> = {};
    for (const f of activeTable.fields) {
      const initialVal =
        prefill && Object.prototype.hasOwnProperty.call(prefill, f.field_uid)
          ? prefill[f.field_uid]
          : f.default_value;
      if (f.field_type === "currency") {
        if (isCurrencyValue(initialVal)) {
          draft[f.field_uid] = String(initialVal.amount);
          ccyDraft[f.field_uid] = initialVal.currency;
        } else {
          draft[f.field_uid] =
            initialVal !== null && initialVal !== undefined ? String(initialVal) : "";
          ccyDraft[f.field_uid] = getDefaultCurrency(f);
        }
      } else if (f.field_type === "checkbox") {
        boolDraft[f.field_uid] = initialVal === true;
        draft[f.field_uid] = "";
      } else if (f.field_type === "multi_select") {
        multiDraft[f.field_uid] = Array.isArray(initialVal)
          ? initialVal.filter((x): x is string => typeof x === "string")
          : [];
        draft[f.field_uid] = "";
      } else if (isReferenceField(f.field_type)) {
        if (isResolvedReferenceValue(initialVal)) {
          draft[f.field_uid] = initialVal.stale ? "" : initialVal.ref_uid;
        } else if (typeof initialVal === "string") {
          draft[f.field_uid] = initialVal;
        } else {
          draft[f.field_uid] = "";
        }
      } else if (f.field_type === "duration") {
        draft[f.field_uid] =
          initialVal === null || initialVal === undefined ? "" : formatDurationHms(initialVal);
      } else {
        draft[f.field_uid] = editCellValue(initialVal);
      }
    }
    recordDraft = draft;
    recordCurrencyDraft = ccyDraft;
    recordBoolDraft = boolDraft;
    recordMultiDraft = multiDraft;
    editingRedactedFields = {};
    leaseCtrl.clearEditingRecordState();
    creatingRecord = true;
  }

  async function releaseActiveRecordLease(): Promise<void> {
    await leaseCtrl.releaseRecordLease();
  }

  async function startEditRecord(rec: RecordItem): Promise<void> {
    if (!activeTable || !canWrite) return;
    errorMsg = null;
    busy = true;
    try {
      await Promise.all([
        leaseCtrl.acquireRecordLease(activeTable.table_uid, rec.record_uid),
        refreshReferenceCandidates(activeTable),
      ]);
      const draft: Record<string, string> = {};
      const ccyDraft: Record<string, string> = {};
      const boolDraft: Record<string, boolean> = {};
      const multiDraft: Record<string, string[]> = {};
      const redactedMap: Record<string, boolean> = {};
      for (const f of activeTable.fields) {
        const cellVal = rec.values[f.field_uid];
        if (isRedactedValue(cellVal)) {
          redactedMap[f.field_uid] = true;
          draft[f.field_uid] = "";
        } else if (isSystemReadonlyField(f.field_type) || isDerivedField(f.field_type)) {
          draft[f.field_uid] = displayCellValue(cellVal, f);
        } else if (isReferenceField(f.field_type)) {
          if (isResolvedReferenceValue(cellVal)) {
            draft[f.field_uid] = cellVal.stale ? "" : cellVal.ref_uid;
          } else if (typeof cellVal === "string") {
            draft[f.field_uid] = cellVal;
          } else {
            draft[f.field_uid] = "";
          }
        } else if (f.field_type === "currency") {
          if (isCurrencyValue(cellVal)) {
            draft[f.field_uid] = String(cellVal.amount);
            ccyDraft[f.field_uid] = cellVal.currency;
          } else {
            draft[f.field_uid] = editCellValue(cellVal);
            ccyDraft[f.field_uid] = getDefaultCurrency(f);
          }
        } else if (f.field_type === "checkbox") {
          boolDraft[f.field_uid] = cellVal === true;
          draft[f.field_uid] = "";
        } else if (f.field_type === "multi_select") {
          multiDraft[f.field_uid] = Array.isArray(cellVal)
            ? cellVal.filter((x): x is string => typeof x === "string")
            : [];
          draft[f.field_uid] = "";
        } else if (f.field_type === "duration") {
          draft[f.field_uid] =
            cellVal === null || cellVal === undefined ? "" : formatDurationHms(cellVal);
        } else if (f.field_type === "date") {
          draft[f.field_uid] = typeof cellVal === "string" ? cellVal : "";
        } else {
          draft[f.field_uid] = editCellValue(cellVal);
        }
      }
      recordDraft = draft;
      recordCurrencyDraft = ccyDraft;
      recordBoolDraft = boolDraft;
      recordMultiDraft = multiDraft;
      editingRedactedFields = redactedMap;
      creatingRecord = false;
      await refreshLeases(activeTable.table_uid);
    } catch (e) {
      errorMsg = formatErr(e);
      await refreshLeases(activeTable.table_uid);
    } finally {
      busy = false;
    }
  }

  async function cancelRecordEditor(): Promise<void> {
    await releaseActiveRecordLease();
    leaseCtrl.clearEditingRecordState();
    creatingRecord = false;
    editingRedactedFields = {};
    if (activeTable) await refreshLeases(activeTable.table_uid);
  }

  async function saveRecordEditor(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    if (!activeTable || !canWrite) return;
    busy = true;
    errorMsg = null;
    try {
      const current = editingRecordUid
        ? records.find((r) => r.record_uid === editingRecordUid)
        : undefined;
      const payload: Record<string, unknown> = {};
      for (const f of activeTable.fields) {
        if (
          isSystemReadonlyField(f.field_type) ||
          f.field_type === "relation" ||
          isDerivedField(f.field_type)
        ) {
          continue;
        }
        if (editingRecordUid && editingRedactedFields[f.field_uid]) {
          continue;
        }
        const raw = recordDraft[f.field_uid] ?? "";
        let nextVal: unknown;
        let includeOnCreate = true;
        if (f.field_type === "currency") {
          const trimmedAmt = raw.trim();
          if (trimmedAmt === "") {
            nextVal = null;
            includeOnCreate = false;
          } else {
            const ccy = (recordCurrencyDraft[f.field_uid] ?? getDefaultCurrency(f)).trim() || "CNY";
            nextVal = { amount: trimmedAmt, currency: ccy };
          }
        } else if (f.field_type === "checkbox") {
          const val = Boolean(recordBoolDraft[f.field_uid]);
          nextVal = val;
          includeOnCreate = val || !isSensitiveField(f);
        } else if (f.field_type === "multi_select") {
          const selected = recordMultiDraft[f.field_uid] ?? [];
          if (selected.length === 0) {
            nextVal = null;
            includeOnCreate = false;
          } else {
            nextVal = selected;
          }
        } else if (f.field_type === "date") {
          const trimmed = raw.trim();
          if (trimmed === "") {
            nextVal = null;
            includeOnCreate = false;
          } else {
            nextVal = trimmed;
          }
        } else if (f.field_type === "text") {
          if (raw === "") {
            nextVal = null;
            includeOnCreate = false;
          } else {
            nextVal = raw;
          }
        } else {
          const trimmed = raw.trim();
          if (trimmed === "") {
            nextVal = null;
            includeOnCreate = false;
          } else {
            nextVal = trimmed;
          }
        }

        if (creatingRecord) {
          if (includeOnCreate) {
            payload[f.field_uid] = nextVal;
          }
        } else if (editingRecordUid) {
          const prevCanon = canonicalExistingFieldValue(current?.values[f.field_uid], f);
          if (JSON.stringify(prevCanon) !== JSON.stringify(nextVal)) {
            payload[f.field_uid] = nextVal;
          }
        }
      }

      if (creatingRecord) {
        for (const f of activeTable.fields) {
          if (
            !f.is_required ||
            isSystemReadonlyField(f.field_type) ||
            f.field_type === "relation" ||
            isDerivedField(f.field_type)
          ) {
            continue;
          }
          const hasDefault =
            f.default_value !== null &&
            f.default_value !== undefined &&
            !(typeof f.default_value === "string" && f.default_value.trim() === "") &&
            !(Array.isArray(f.default_value) && f.default_value.length === 0);
          if (hasDefault) continue;
          const v = payload[f.field_uid];
          const present =
            v !== null &&
            v !== undefined &&
            !(typeof v === "string" && v.trim() === "") &&
            !(Array.isArray(v) && v.length === 0);
          if (!present) {
            errorMsg = ft("tables.field.required_named", { field: f.name });
            return;
          }
        }
      }

      const wasCreating = creatingRecord;
      if (creatingRecord) {
        await apiRequest(
          `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(activeTable.table_uid)}/records`,
          {
            method: "POST",
            csrf: true,
            body: {
              values: payload,
              expected_schema_version: activeTable.schema_version,
            },
          },
        );
      } else if (editingRecordUid) {
        if (Object.keys(payload).length > 0) {
          await apiRequest(
            `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(activeTable.table_uid)}/records/${encodeURIComponent(editingRecordUid)}`,
            {
              method: "PATCH",
              csrf: true,
              body: {
                values: payload,
                expected_version: current?.version,
                expected_schema_version: activeTable.schema_version,
                lease_token: editingRecordLeaseToken ?? undefined,
              },
            },
          );
        }
        await releaseActiveRecordLease();
      }
      creatingRecord = false;
      leaseCtrl.clearEditingRecordState();
      editingRedactedFields = {};
      if (wasCreating) {
        const nextCount = activeTable.record_count + 1;
        activeTable = { ...activeTable, record_count: nextCount };
        tables = tables.map((tItem) =>
          tItem.table_uid === activeTable!.table_uid
            ? { ...tItem, record_count: nextCount }
            : tItem,
        );
      }
      const limit = Math.min(200, Math.max(50, records.length + (wasCreating ? 1 : 0)));
      await loadActiveRecords(activeTable.table_uid, null, false, limit);
      void refreshCurrencyAggregates(activeTable);
      void refreshLeases(activeTable.table_uid);
      kanbanRefreshSeq += 1;
      calendarRefreshSeq += 1;
      galleryRefreshSeq += 1;
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  async function handleDeleteRecord(recordUid: string): Promise<void> {
    if (!activeTable || !canWrite) return;
    busy = true;
    errorMsg = null;
    try {
      const current = records.find((r) => r.record_uid === recordUid);
      await apiRequest(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(activeTable.table_uid)}/records/${encodeURIComponent(recordUid)}`,
        {
          method: "DELETE",
          csrf: true,
          body: {
            expected_version: current?.version,
            expected_schema_version: activeTable.schema_version,
            lease_token: editingRecordUid === recordUid ? (editingRecordLeaseToken ?? undefined) : undefined,
          },
        },
      );
      if (editingRecordUid === recordUid) {
        leaseCtrl.clearEditingRecordState();
        editingRedactedFields = {};
      }
      if (detailRecordUid === recordUid) {
        closeRecordDetail();
      }
      records = records.filter((r) => r.record_uid !== recordUid);
      selectedGridRecordUids = selectedGridRecordUids.filter((uid) => uid !== recordUid);
      const nextCount = Math.max(0, activeTable.record_count - 1);
      activeTable = { ...activeTable, record_count: nextCount };
      tables = tables.map((tItem) =>
        tItem.table_uid === activeTable!.table_uid
          ? { ...tItem, record_count: nextCount }
          : tItem,
      );
      if (hasActiveQuery()) {
        const limit = Math.min(200, Math.max(50, records.length));
        await loadActiveRecords(activeTable.table_uid, null, false, limit);
      }
      void refreshCurrencyAggregates(activeTable);
      void refreshLeases(activeTable.table_uid);
      kanbanRefreshSeq += 1;
      calendarRefreshSeq += 1;
      galleryRefreshSeq += 1;
    } catch (e) {
      errorMsg = formatErr(e);
    } finally {
      busy = false;
    }
  }

  // Progressive disclosure UI state
  let createPopoverOpen = $state(false);
  let createMode = $state<"table" | "workbook">("table");
  let viewPopoverOpen = $state(false);
  let fieldsDrawerOpen = $state(false);
  let toolsPopoverOpen = $state(false);
  let lockDrawerOpen = $state(false);

  $effect(() => {
    if (fieldsDrawerOpen && activeTable) {
      syncTableMetaDraft(activeTable);
    }
  });

  $effect(() => {
    if (typeof window === "undefined") return;
    if (
      !activeTable ||
      !canWrite ||
      deleteFieldPresentation !== "modal" ||
      !pendingDeleteFieldUid ||
      fieldsDrawerOpen
    ) {
      return;
    }
    const onKeyDown = (ev: KeyboardEvent) => {
      if (ev.key === "Escape" && !busy) {
        ev.preventDefault();
        ev.stopPropagation();
        cancelDeleteField();
      }
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => {
      window.removeEventListener("keydown", onKeyDown, true);
    };
  });

  $effect(() => {
    if (typeof window === "undefined" || !tabCtxMenu) return;
    const onPointerDown = (ev: PointerEvent) => {
      const target = ev.target as Node | null;
      if (tabCtxMenuEl && target && tabCtxMenuEl.contains(target)) return;
      closeTabCtxMenu();
    };
    const onKeyDown = (ev: KeyboardEvent) => {
      if (!tabCtxMenu) return;
      if (ev.key === "Escape") {
        ev.preventDefault();
        ev.stopPropagation();
        closeTabCtxMenu();
        return;
      }
      if (ev.key === "Tab") {
        closeTabCtxMenu();
        return;
      }
      if (
        ev.key === "ArrowDown" ||
        ev.key === "ArrowUp" ||
        ev.key === "Home" ||
        ev.key === "End"
      ) {
        if (!tabCtxMenuEl) return;
        const items = Array.from(
          tabCtxMenuEl.querySelectorAll<HTMLButtonElement>('[role="menuitem"]:not(:disabled)'),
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
    };
    const onScroll = () => {
      closeTabCtxMenu();
    };
    const onBlur = () => {
      closeTabCtxMenu();
    };
    window.addEventListener("pointerdown", onPointerDown, true);
    window.addEventListener("keydown", onKeyDown, true);
    window.addEventListener("scroll", onScroll, true);
    window.addEventListener("blur", onBlur);
    return () => {
      window.removeEventListener("pointerdown", onPointerDown, true);
      window.removeEventListener("keydown", onKeyDown, true);
      window.removeEventListener("scroll", onScroll, true);
      window.removeEventListener("blur", onBlur);
    };
  });

  $effect(() => {
    if (typeof window === "undefined") return;
    if (!canWrite || !pendingDeleteResource) return;
    const onKeyDown = (ev: KeyboardEvent) => {
      if (ev.key === "Escape" && !busy) {
        ev.preventDefault();
        ev.stopPropagation();
        closeDeleteResourceModal();
      }
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => {
      window.removeEventListener("keydown", onKeyDown, true);
    };
  });
  let filterBarRef = $state<FilterSortGroupBar | null>(null);
  let gridRef = $state<VirtualTableGrid | null>(null);
  let gridControls = $state<GridControlsState>({
    canUndo: false,
    canRedo: false,
    frozenCount: 1,
    maxFreezeCount: 5,
    rowHeight: 42,
    wrapText: false,
    fullscreen: false,
    findPanelOpen: false,
    columnsMenuOpen: false,
    condPanelOpen: false,
    summaryFooterVisible: false,
    selectedCellCount: 0,
    selectedRowCount: 0,
    hiddenRowCount: 0,
  });

  function handlePrimaryNewRecord(): void {
    if (recordsViewMode === "grid" && gridRef) {
      void gridRef.createAndEditRow();
      return;
    }
    void startNewRecord();
  }

  const activeViewDisplayLabel = $derived.by(() => {
    if (activeSavedView) return activeSavedView.name;
    if (recordsViewMode === "kanban") return ft("tables.view.kanban_short");
    if (recordsViewMode === "calendar") return ft("tables.view.calendar_short");
    if (recordsViewMode === "gallery") return ft("tables.view.gallery_short");
    if (recordsViewMode === "form") return ft("tables.view.form_short");
    if (recordsViewMode === "classic") return ft("tables.view.classic_short");
    return ft("tables.view.table_short");
  });

  const activeViewDisplayIcon = $derived.by((): "table" | "kanban" | "calendar" | "grid" | "list" => {
    if (recordsViewMode === "kanban") return "kanban";
    if (recordsViewMode === "calendar") return "calendar";
    if (recordsViewMode === "gallery") return "grid";
    if (recordsViewMode === "classic" || recordsViewMode === "form") return "list";
    return "table";
  });

  const tableMoreMenuItems = $derived.by((): ActionMenuItem[] => {
    if (!activeTable) return [];
    const tbl = activeTable;
    const isSelfLocked = Boolean(schemaLeaseToken && schemaLeaseTableUid === tbl.table_uid);
    const items: ActionMenuItem[] = [];
    if (canWrite) {
      items.push({
        id: "new-record-form",
        label: ft("tables.record_new_form_btn"),
        icon: "plus",
        disabled: busy,
        testid: "more-new-record-form-btn",
        onSelect: () => void startNewRecord(),
      });
    }
    items.push({
      id: "fields",
      label: ft("tables.fields_heading"),
      icon: "columns",
      testid: "more-open-fields-btn",
      onSelect: () => (fieldsDrawerOpen = true),
    });
    if (canWrite) {
      items.push({
        id: "batch-update",
        label: ft("tables.batch.open_btn"),
        icon: "sliders",
        disabled: busy,
        testid: "table-batch-update-btn",
        onSelect: () => openBatchUpdateModal(),
      });
    }
    items.push(
      {
        id: "ai-ops",
        label: t("ai.table_ops.open_btn"),
        icon: "sparkles",
        dividerBefore: true,
        active: aiTableOpsOpen,
        testid: "ai-table-ops-open-btn",
        onSelect: () => toggleAiTableOps(),
      },
      {
        id: "ai-autofill",
        label: t("ai.autofill.open_btn"),
        icon: "sparkles",
        active: aiAutofillOpen,
        testid: "ai-autofill-open-btn",
        onSelect: () => toggleAiAutofill(),
      },
      {
        id: "ai-samples",
        label: t("ai.samples.open_btn"),
        icon: "table",
        active: sampleDrawerOpen,
        testid: "table-samples-open-btn",
        onSelect: () => toggleSampleDrawer(),
      },
    );
    items.push(
      {
        id: "export-csv",
        label: ft("tables.export.csv_btn"),
        icon: "download",
        dividerBefore: true,
        testid: "table-export-csv-btn",
        onSelect: () => void runAuthorizedExport("csv"),
      },
      {
        id: "export-xlsx",
        label: ft("tables.export.xlsx_btn"),
        icon: "download",
        testid: "table-export-xlsx-btn",
        onSelect: () => void runAuthorizedExport("xlsx"),
      },
      {
        id: "export-wb",
        label: ft("tables.export.to_workbook_btn"),
        icon: "table",
        testid: "table-export-wb-btn",
        onSelect: () => void runAuthorizedExport("workbook"),
      },
    );
    if (canWrite) {
      items.push(
        {
          id: "rename-table",
          label: ft("tables.rename_btn"),
          icon: "edit",
          disabled: busy,
          dividerBefore: true,
          testid: "more-rename-table-btn",
          onSelect: () => startRenameTable(tbl),
        },
        {
          id: "duplicate-structure",
          label: ft("tables.duplicate_btn"),
          icon: "copy",
          disabled: busy,
          testid: "duplicate-structure-btn",
          onSelect: () => void handleDuplicateStructure(),
        },
      );
    }
    items.push(
      {
        id: "refresh",
        label: ft("tables.refresh_btn"),
        icon: "refresh",
        disabled: busy,
        dividerBefore: !canWrite,
        testid: "refresh-table-btn",
        onSelect: () => void openTable(tbl.table_uid),
      },
      {
        id: "classic-view",
        label: ft("tables.view.classic_short"),
        icon: "list",
        active: recordsViewMode === "classic",
        testid: "records-view-classic-btn",
        onSelect: () => {
          recordsViewMode = recordsViewMode === "classic" ? "grid" : "classic";
        },
      },
    );
    if (canWrite) {
      items.push({
        id: "schema-lock",
        label: isSelfLocked ? ft("tables.lease.schema_release_btn") : ft("tables.lock_status_title"),
        icon: isSelfLocked ? "unlock" : "lock",
        dividerBefore: true,
        testid: "more-schema-lock-btn",
        onSelect: () => {
          lockDrawerOpen = true;
        },
      });
      items.push({
        id: "delete-table",
        label: ft("tables.delete_table_btn"),
        icon: "trash",
        danger: true,
        disabled: busy,
        dividerBefore: true,
        testid: "more-delete-table-btn",
        onSelect: () =>
          openDeleteResourceModal({
            kind: "table",
            uid: tbl.table_uid,
            name: tbl.name,
            recordCount: tbl.record_count,
            fieldCount: tbl.fields.length,
          }),
      });
    }
    return items;
  });

  onMount(() => {
    lastSyncedInitialTableUid = initialTableUid;
    void loadTables(initialTableUid ?? undefined, false);
    void loadWorkbooks();
    if (initialWorkbookUid) {
      void openWorkbook(initialWorkbookUid, false);
    }
    const onPageHide = () => {
      void flushGridLayoutSave(true);
      void releaseActiveLeasesQuiet(true);
    };
    window.addEventListener("pagehide", onPageHide);
    return () => {
      window.removeEventListener("pagehide", onPageHide);
      void flushGridLayoutSave(true);
      void releaseActiveLeasesQuiet(false);
      leaseCtrl.dispose();
    };
  });
</script>

{#snippet renderGroupBucket(bucket: RecordGroupBucket, depth: number, keyPrefix: string)}
  {@const field = getFieldByUid(bucket.field_uid)}
  {@const bucketId = `${keyPrefix}${bucket.group_key}`}
  {@const renderableAggs = bucket.aggregates.filter((a) => hasRenderableAggregate(a))}
  <div
    class={depth > 0 ? "nk-tbl-bucket nk-tbl-bucket--nested" : "nk-tbl-bucket"}
    data-testid={`group-bucket-${bucketId}`}
    data-group-level={depth + 1}
    data-group-field={bucket.field_uid}
    data-group-key={bucket.group_key}
  >
    <div class="nk-row" style="flex-wrap: wrap; justify-content: space-between; gap: 0.5rem;">
      <div class="nk-row" style="flex-wrap: wrap; gap: 0.45rem; align-items: center;">
        <strong>{field ? `${field.name}: ` : ""}{formatGroupBucketValue(bucket)}</strong>
        <span class="nk-badge nk-badge--muted" data-testid={`group-count-${bucketId}`}>
          {ft("tables.query.group_bucket_count", { count: bucket.count })}
        </span>
      </div>
      {#if renderableAggs.length > 0}
        <div class="nk-row" style="flex-wrap: wrap; gap: 0.35rem; font-variant-numeric: tabular-nums;">
          {#each renderableAggs as agg (agg.field_uid)}
            {@const aggField = getFieldByUid(agg.field_uid)}
            {#if aggField && aggField.field_type === "currency"}
              {#each sortedCurrencyEntries(agg) as [ccy, amt] (ccy)}
                <span class="nk-badge nk-badge--muted" data-testid={`group-agg-${bucketId}-${agg.field_uid}-${ccy}`}>
                  {`${aggField.name} (${ccy}): ${formatAggNumber(amt)}`}
                </span>
              {/each}
            {:else if aggField && agg.sum !== null && agg.sum !== undefined}
              <span class="nk-badge nk-badge--muted" data-testid={`group-agg-${bucketId}-${agg.field_uid}`}>
                {`${aggField.name}: ${ft("tables.query.agg_sum", { value: formatAggNumber(agg.sum) })}`}
              </span>
            {/if}
          {/each}
        </div>
      {/if}
    </div>
    {#if bucket.subgroups && bucket.subgroups.length > 0}
      <div style="display: flex; flex-direction: column; gap: 0.35rem; margin-top: 0.35rem;">
        {#each bucket.subgroups as sub (sub.group_key)}
          {@render renderGroupBucket(sub, depth + 1, `${bucketId}__`)}
        {/each}
      </div>
    {/if}
  </div>
{/snippet}

{#if activeWorkbookUid}
  {#if WorkbookEditorComp}
    <WorkbookEditorComp
      {t}
      {locale}
      {projectUid}
      workbookUid={activeWorkbookUid}
      currentUserUid={userUid}
      {canWrite}
      onBack={closeWorkbook}
      onSwitchWorkbook={(nextWbUid: string) => {
        void loadWorkbooks();
        void openWorkbook(nextWbUid, true);
      }}
      onRenamed={(wbUid: string, nextName: string) => {
        workbooksList = workbooksList.map((w) =>
          w.workbook_uid === wbUid ? { ...w, name: nextName } : w,
        );
      }}
      onDeleted={(wbUid: string, wbName: string) => {
        activeWorkbookUid = null;
        lastSyncedInitialWorkbookUid = null;
        if (renamingWorkbookUid === wbUid) {
          cancelRenameWorkbook();
        }
        workbooksList = workbooksList.filter((w) => w.workbook_uid !== wbUid);
        if (workbooksList.length === 0 && resourceTypeFilter === "workbooks") {
          resourceTypeFilter = "all";
        }
        void loadWorkbooks().then(() => {
          if (workbooksList.length === 0 && resourceTypeFilter === "workbooks") {
            resourceTypeFilter = "all";
          }
        });
        infoMsg = ft("tables.workbook.deleted_recycle_notice", { name: wbName });
        onNavigate?.(
          activeTable
            ? `/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(activeTable.table_uid)}`
            : `/projects/${encodeURIComponent(projectUid)}/tables`,
        );
      }}
    />
  {:else}
    <section class="nk-sheet liquid-glass nk-tbl-loading-sheet" use:liquidGlass data-testid="workbook-lazy-loading">
      <ViewStateBanner {t} state="loading" detail={ft("tables.workbook.loading")} />
    </section>
  {/if}
{:else}
<section
  class="nk-sheet liquid-glass nk-spotlight nk-tbl-workspace"
  class:is-grid-fullscreen={gridControls.fullscreen}
  use:liquidGlass
  use:spotlight
  data-testid="tables-workspace"
>
  <!-- ROW 1: Clean Sheet/Workbook Switcher Bar -->
  <header class="nk-toolbar nk-tbl-topbar">
    <div class="nk-toolbar-left nk-tbl-switcher-wrap">
      {#if workbooksList.length > 0}
        <div class="nk-pill-tabs nk-tbl-type-pills" role="group" aria-label={ft("tables.title")} data-testid="tables-type-filter">
          <button
            type="button"
            class="nk-pill-tab"
            class:is-active={resourceTypeFilter === "all"}
            data-testid="filter-type-all"
            onclick={() => (resourceTypeFilter = "all")}
          >{ft("tables.filter.all")}</button>
          <button
            type="button"
            class="nk-pill-tab"
            class:is-active={resourceTypeFilter === "tables"}
            data-testid="filter-type-tables"
            onclick={() => (resourceTypeFilter = "tables")}
          >{ft("tables.filter.tables")}</button>
          <button
            type="button"
            class="nk-pill-tab"
            class:is-active={resourceTypeFilter === "workbooks"}
            data-testid="filter-type-workbooks"
            onclick={() => (resourceTypeFilter = "workbooks")}
          >{ft("tables.filter.workbooks")}</button>
        </div>
      {/if}

      <div class="nk-tbl-tabs-rail" data-testid="table-list-tabs">
        {#if resourceTypeFilter !== "workbooks"}
          {#each tables as item (item.table_uid)}
            {@const isActiveTab = activeTable?.table_uid === item.table_uid}
            {#if canWrite && renamingTableUid === item.table_uid}
              <form
                class="nk-tbl-rename-inline liquid-glass-chip"
                aria-label={ft("tables.rename_form_label")}
                data-testid="table-rename-form"
                onsubmit={(ev) => {
                  ev.preventDefault();
                  void saveRenameTable(item.table_uid, renameTableDraft);
                }}
              >
                <Icon name="table" size={14} />
                <input
                  bind:this={renameTableInputEl}
                  class="nk-input nk-tbl-rename-input"
                  type="text"
                  maxlength="120"
                  aria-label={ft("tables.rename_input_label")}
                  placeholder={ft("tables.rename_placeholder")}
                  data-testid="table-rename-input"
                  bind:value={renameTableDraft}
                  onkeydown={handleRenameTableKeydown}
                />
                <button
                  type="submit"
                  class="nk-button nk-button-primary nk-tbl-sm-btn"
                  disabled={busy || !renameTableDraft.trim()}
                  data-testid="table-rename-save-btn"
                >
                  {ft("tables.field_save_btn")}
                </button>
                <button
                  type="button"
                  class="nk-btn-ghost nk-tbl-sm-btn"
                  disabled={busy}
                  data-testid="table-rename-cancel-btn"
                  onclick={cancelRenameTable}
                >
                  {ft("tables.field_cancel_btn")}
                </button>
              </form>
            {:else}
              <div
                class="nk-tbl-sheet-tab-group"
                class:liquid-glass-chip={canWrite && isActiveTab}
                class:is-active={isActiveTab}
                class:has-edit={canWrite && isActiveTab}
                role="presentation"
                oncontextmenu={(ev) => openTabCtxMenu(ev, { kind: "table", item })}
              >
                <button
                  type="button"
                  class="nk-tbl-sheet-tab"
                  class:liquid-glass-chip={!(canWrite && isActiveTab)}
                  class:is-active={isActiveTab}
                  data-testid={`table-tab-${item.table_uid}`}
                  title={canWrite ? ft("tables.tab_hint_manage", { name: item.name }) : item.name}
                  onclick={() => {
                    if (renamingTableUid !== item.table_uid) {
                      void openTable(item.table_uid, true);
                    }
                  }}
                  ondblclick={() => {
                    if (canWrite && !busy) {
                      startRenameTable(item);
                    }
                  }}
                  oncontextmenu={(ev) => openTabCtxMenu(ev, { kind: "table", item })}
                >
                  <Icon name="table" size={14} />
                  <span class="nk-tbl-sheet-tab-name">{item.name}</span>
                  <span class="nk-tbl-sheet-tab-count">{item.record_count}</span>
                </button>
                {#if canWrite && isActiveTab}
                  <button
                    type="button"
                    class="nk-tbl-tab-edit-btn"
                    disabled={busy}
                    aria-label={ft("tables.rename_btn")}
                    title={ft("tables.rename_btn")}
                    data-testid="active-table-rename-btn"
                    onclick={() => startRenameTable(item)}
                  >
                    <Icon name="edit" size={13} />
                  </button>
                {/if}
              </div>
            {/if}
          {/each}
        {/if}

        {#if resourceTypeFilter !== "tables" && workbooksList.length > 0}
          <div class="nk-tbl-wb-inline" data-testid="workbook-list-tabs">
            {#each workbooksList as wb (wb.workbook_uid)}
              {#if canWrite && renamingWorkbookUid === wb.workbook_uid}
                <form
                  class="nk-tbl-rename-inline liquid-glass-chip"
                  aria-label={t("workbooks.rename_btn")}
                  data-testid={`workbook-rename-form-${wb.workbook_uid}`}
                  onsubmit={(ev) => {
                    ev.preventDefault();
                    void saveRenameWorkbook(wb.workbook_uid, renameWorkbookDraft);
                  }}
                >
                  <Icon name="grid" size={14} />
                  <input
                    bind:this={renameWorkbookInputEl}
                    class="nk-input nk-tbl-rename-input"
                    type="text"
                    maxlength="120"
                    aria-label={t("workbooks.rename_placeholder")}
                    placeholder={t("workbooks.rename_placeholder")}
                    data-testid={`workbook-rename-input-${wb.workbook_uid}`}
                    bind:value={renameWorkbookDraft}
                    onkeydown={handleRenameWorkbookKeydown}
                  />
                  <button
                    type="submit"
                    class="nk-button nk-button-primary nk-tbl-sm-btn"
                    disabled={busy || !renameWorkbookDraft.trim()}
                    data-testid={`workbook-rename-save-${wb.workbook_uid}`}
                  >
                    {ft("tables.field_save_btn")}
                  </button>
                  <button
                    type="button"
                    class="nk-btn-ghost nk-tbl-sm-btn"
                    disabled={busy}
                    onclick={cancelRenameWorkbook}
                  >
                    {ft("tables.field_cancel_btn")}
                  </button>
                </form>
              {:else}
                <button
                  type="button"
                  class="nk-tbl-sheet-tab nk-tbl-sheet-tab--wb liquid-glass-chip"
                  data-testid={`workbook-tab-${wb.workbook_uid}`}
                  title={canWrite ? ft("tables.tab_hint_manage", { name: wb.name }) : wb.name}
                  onclick={() => void openWorkbook(wb.workbook_uid, true)}
                  ondblclick={(ev) => {
                    if (canWrite && !busy) {
                      ev.stopPropagation();
                      startRenameWorkbook(wb);
                    }
                  }}
                  oncontextmenu={(ev) => openTabCtxMenu(ev, { kind: "workbook", item: wb })}
                >
                  <Icon name="grid" size={14} />
                  <span class="nk-tbl-sheet-tab-name">{wb.name}</span>
                  <span class="nk-badge nk-badge--muted">{ft("tables.workbook.badge")}</span>
                </button>
              {/if}
            {/each}
          </div>
        {/if}
      </div>

      {#if canWrite}
        <Popover
          bind:open={createPopoverOpen}
          align="left"
          width="19.5rem"
          label={ft("tables.new_modal_title")}
          testid="create-resource-popover"
        >
          {#snippet trigger({ toggle, open })}
            <button
              type="button"
              class="nk-btn-ghost nk-tbl-new-trigger"
              class:is-active={open}
              aria-expanded={open}
              data-testid="open-create-menu-btn"
              onclick={toggle}
            >
              <Icon name="plus" size={14} />
              <span>{ft("tables.new_menu_btn")}</span>
            </button>
          {/snippet}
          {#snippet children({ close })}
            <div class="nk-tbl-create-pop">
              <div class="nk-pill-tabs" role="tablist" aria-label={ft("tables.new_modal_title")}>
                <button
                  type="button"
                  role="tab"
                  aria-selected={createMode === "table"}
                  class="nk-pill-tab"
                  class:is-active={createMode === "table"}
                  data-testid="create-mode-table-btn"
                  onclick={() => (createMode = "table")}
                >
                  {ft("tables.new_table_tab")}
                </button>
                <button
                  type="button"
                  role="tab"
                  aria-selected={createMode === "workbook"}
                  class="nk-pill-tab"
                  class:is-active={createMode === "workbook"}
                  data-testid="create-mode-workbook-btn"
                  onclick={() => (createMode = "workbook")}
                >
                  {ft("tables.new_workbook_tab")}
                </button>
              </div>

              {#if createMode === "table"}
                <form
                  class="nk-tbl-create-form"
                  onsubmit={async (ev) => {
                    await handleCreateTable(ev);
                    if (!errorMsg) close();
                  }}
                  data-testid="create-table-form"
                >
                  <input
                    class="nk-input"
                    type="text"
                    aria-label={ft("tables.create_placeholder")}
                    placeholder={ft("tables.create_placeholder")}
                    data-testid="new-table-name-input"
                    bind:value={newTableName}
                  />
                  <button
                    type="submit"
                    class="nk-button nk-button-primary"
                    disabled={busy || !newTableName.trim()}
                    data-testid="create-table-btn"
                  >
                    {ft("tables.create_btn")}
                  </button>
                </form>
              {:else}
                <form
                  class="nk-tbl-create-form"
                  onsubmit={async (ev) => {
                    await handleCreateWorkbook(ev);
                    if (!errorMsg) close();
                  }}
                  data-testid="create-workbook-form"
                >
                  <input
                    class="nk-input"
                    type="text"
                    aria-label={ft("tables.workbook.create_placeholder")}
                    placeholder={ft("tables.workbook.create_placeholder")}
                    data-testid="new-workbook-name-input"
                    bind:value={newWorkbookName}
                  />
                  <button
                    type="submit"
                    class="nk-button nk-button-primary"
                    disabled={busy || !newWorkbookName.trim()}
                    data-testid="create-workbook-btn"
                  >
                    {ft("tables.workbook.create_btn")}
                  </button>
                </form>
              {/if}

              <div class="nk-tbl-pop-divider"></div>
              <button
                type="button"
                class="nk-btn-ghost nk-tbl-ai-create-btn"
                data-testid="ai-table-builder-open-btn"
                onclick={() => {
                  close();
                  toggleAiBlueprint();
                }}
              >
                <Icon name="sparkles" size={14} />
                <span>{t("ai.table_bp.open_btn")}</span>
              </button>
            </div>
          {/snippet}
        </Popover>
      {/if}
    </div>

    <div class="nk-toolbar-right nk-tbl-topbar-actions" data-testid="active-table-header">
      {#if activeTable}
        <span class="nk-sr-only" data-testid="active-table-name">{activeTable.name}</span>
        <span class="nk-sr-only" data-testid="active-table-schema-ver">
          {ft("tables.schema_version", { version: activeTable.schema_version })}
        </span>
        <span class="nk-sr-only" data-testid="active-table-record-count">
          {ft("tables.record_count", { count: activeTable.record_count })}
        </span>

        {#if canWrite && ((schemaLeaseToken && schemaLeaseTableUid === activeTable.table_uid) || (schemaLeaseSnapshot && schemaLeaseSnapshot.holder_uid !== userUid))}
          <button
            type="button"
            class={`nk-badge ${schemaLeaseToken && schemaLeaseTableUid === activeTable.table_uid ? "nk-badge--accent" : "nk-badge--warn"} nk-tbl-lock-chip`}
            onclick={() => (lockDrawerOpen = true)}
            data-testid="schema-lock-status-chip"
          >
            <Icon name="lock" size={12} />
            <span>
              {schemaLeaseToken && schemaLeaseTableUid === activeTable.table_uid
                ? ft("tables.lease.schema_held_self")
                : ft("tables.lease.schema_held_other", { holder: schemaLeaseSnapshot?.holder_uid ?? "" })}
            </span>
          </button>
        {/if}

        <ActionMenu
          items={tableMoreMenuItems}
          label={ft("tables.more_menu_btn")}
          triggerIcon="more-horizontal"
          align="right"
          compact={true}
          testid="tables-more-menu-btn"
          menuTestid="table-export-toolbar"
        />
      {/if}
    </div>
  </header>

  <!-- ROW 2: Minimalist Single-Line Action Bar (View Dropdown | Filter / Sort / Tools / + New Record) -->
  {#if activeTable && !loading}
    <div class="nk-subtoolbar nk-tbl-viewbar">
      <div class="nk-toolbar-left nk-tbl-viewbar-left">
        <Popover
          bind:open={viewPopoverOpen}
          align="left"
          width="23rem"
          label={ft("tables.view_switcher_label")}
          testid="tables-view-switcher-popover"
        >
          {#snippet trigger({ toggle, open })}
            <button
              type="button"
              class="nk-btn-ghost nk-tbl-view-trigger"
              class:is-active={open}
              aria-expanded={open}
              data-testid="tables-view-switcher-btn"
              onclick={toggle}
            >
              <Icon name={activeViewDisplayIcon} size={14} />
              <span>{activeViewDisplayLabel}</span>
              <Icon name="chevron-down" size={12} />
            </button>
          {/snippet}
          {#snippet children({ close })}
            <div class="nk-tbl-view-pop">
              <div
                class="nk-pill-tabs nk-tbl-view-pop-pills"
                role="group"
                aria-label={ft("tables.view_switcher_label")}
              >
                <button
                  type="button"
                  class="nk-pill-tab"
                  class:is-active={recordsViewMode === "grid" || recordsViewMode === "classic"}
                  aria-pressed={recordsViewMode === "grid"}
                  data-testid="records-view-grid-btn"
                  onclick={() => {
                    recordsViewMode = "grid";
                    close();
                  }}
                >
                  <Icon name="table" size={13} />
                  <span>{ft("tables.view.table_short")}</span>
                </button>
                <button
                  type="button"
                  class="nk-pill-tab"
                  class:is-active={recordsViewMode === "kanban"}
                  aria-pressed={recordsViewMode === "kanban"}
                  data-testid="records-view-kanban-btn"
                  onclick={() => {
                    recordsViewMode = "kanban";
                    close();
                  }}
                >
                  <Icon name="kanban" size={13} />
                  <span>{ft("tables.view.kanban_short")}</span>
                </button>
                <button
                  type="button"
                  class="nk-pill-tab"
                  class:is-active={recordsViewMode === "calendar"}
                  aria-pressed={recordsViewMode === "calendar"}
                  data-testid="records-view-calendar-btn"
                  onclick={() => {
                    recordsViewMode = "calendar";
                    close();
                  }}
                >
                  <Icon name="calendar" size={13} />
                  <span>{ft("tables.view.calendar_short")}</span>
                </button>
                <button
                  type="button"
                  class="nk-pill-tab"
                  class:is-active={recordsViewMode === "gallery"}
                  aria-pressed={recordsViewMode === "gallery"}
                  data-testid="records-view-gallery-btn"
                  onclick={() => {
                    recordsViewMode = "gallery";
                    close();
                  }}
                >
                  <Icon name="grid" size={13} />
                  <span>{ft("tables.view.gallery_short")}</span>
                </button>
              </div>

              <div class="nk-tbl-pop-divider"></div>

              <SavedViewsBar
                {ft}
                views={savedViews}
                {activeViewUid}
                {isProjectAdmin}
                {busy}
                allowedViewTypes={["grid", "kanban", "calendar", "gallery", "form"]}
                defaultCreateType="grid"
                showViewTypeSelect={true}
                onSelectView={handleSelectSavedView}
                onCreateView={handleCreateSavedView}
                onSaveViewConfig={handleSaveSavedViewConfig}
                onRenameView={handleRenameSavedView}
                onDuplicateView={handleDuplicateSavedView}
                onToggleFavoriteView={handleToggleFavoriteSavedView}
                onSetDefaultView={handleSetDefaultSavedView}
                onDeleteView={handleDeleteSavedView}
              />
            </div>
          {/snippet}
        </Popover>
      </div>

      <div class="nk-toolbar-right nk-tbl-viewbar-right">
        {#if recordsViewMode !== "form"}
          <FilterSortGroupBar
            bind:this={filterBarRef}
            {ft}
            tableUid={activeTable.table_uid}
            fields={activeTable.fields}
            filter={activeFilter}
            sorts={activeSorts}
            groups={activeGroups}
            totalMatched={queryTotalMatched}
            {busy}
            hideGroupTrigger={true}
            onQueryParamsChanged={handleQueryParamsChanged}
          />
        {/if}

        <Popover
          bind:open={toolsPopoverOpen}
          align="right"
          width="18.5rem"
          label={ft("tables.tools_menu_btn")}
          testid="grid-tools-popover"
        >
          {#snippet trigger({ toggle, open })}
            <button
              type="button"
              class="nk-btn-ghost nk-tbl-sub-btn"
              class:is-active={open || fieldsDrawerOpen || gridControls.findPanelOpen || gridControls.columnsMenuOpen || gridControls.condPanelOpen}
              aria-expanded={open}
              data-testid="grid-tools-menu-btn"
              onclick={toggle}
            >
              <Icon name="sliders" size={14} />
              <span>{ft("tables.tools_menu_btn")}</span>
            </button>
          {/snippet}
          {#snippet children({ close })}
            <div class="nk-tbl-tools-pop">
              <div class="nk-tbl-tools-list">
                <button
                  type="button"
                  class="nk-tbl-tool-item"
                  class:is-active={fieldsDrawerOpen}
                  data-testid="open-fields-drawer-btn"
                  onclick={() => {
                    fieldsDrawerOpen = true;
                    close();
                  }}
                >
                  <Icon name="columns" size={14} />
                  <span>{ft("tables.fields_drawer_btn")}</span>
                  <span class="nk-tbl-mini-count nk-tbl-tool-item-meta">{activeTable?.fields.length ?? 0}</span>
                </button>
                {#if recordsViewMode !== "form"}
                  <button
                    type="button"
                    class="nk-tbl-tool-item"
                    class:is-active={activeGroups.length > 0}
                    data-testid="tools-open-group-btn"
                    onclick={() => {
                      close();
                      filterBarRef?.openGroupPopover();
                    }}
                  >
                    <Icon name="group" size={14} />
                    <span>{ft("tables.query.group_btn", { count: activeGroups.length })}</span>
                  </button>
                {/if}
              </div>

              {#if recordsViewMode === "grid"}
                <div class="nk-tbl-pop-divider"></div>

                {#if canWrite}
                  <div class="nk-tbl-tools-row">
                    <button
                      type="button"
                      class="nk-btn-ghost nk-tbl-tool-chip"
                      disabled={busy || !gridControls.canUndo}
                      data-testid="grid-undo-btn"
                      onclick={() => {
                        gridRef?.triggerUndo();
                        close();
                      }}
                    >
                      <Icon name="undo" size={14} />
                      <span>{ft("tables.grid.undo")}</span>
                    </button>
                    <button
                      type="button"
                      class="nk-btn-ghost nk-tbl-tool-chip"
                      disabled={busy || !gridControls.canRedo}
                      data-testid="grid-redo-btn"
                      onclick={() => {
                        gridRef?.triggerRedo();
                        close();
                      }}
                    >
                      <Icon name="redo" size={14} />
                      <span>{ft("tables.grid.redo")}</span>
                    </button>
                    <button
                      type="button"
                      class="nk-btn-ghost nk-tbl-tool-chip"
                      disabled={busy}
                      data-testid="grid-paste-btn"
                      onclick={() => {
                        close();
                        gridRef?.triggerPaste();
                      }}
                    >
                      <span>{ft("tables.grid.paste")}</span>
                    </button>
                  </div>
                {/if}

                <div class="nk-tbl-tools-list">
                  <button
                    type="button"
                    class="nk-tbl-tool-item"
                    class:is-active={gridControls.findPanelOpen}
                    data-testid="grid-find-btn"
                    onclick={() => {
                      gridRef?.toggleFindPanel();
                      close();
                    }}
                  >
                    <Icon name="search" size={14} />
                    <span>{ft("tables.grid.find_replace")}</span>
                  </button>
                  <button
                    type="button"
                    class="nk-tbl-tool-item"
                    class:is-active={gridControls.columnsMenuOpen}
                    data-testid="grid-columns-menu-btn"
                    onclick={() => {
                      gridRef?.toggleColumnsMenu();
                      close();
                    }}
                  >
                    <Icon name="eye" size={14} />
                    <span>{ft("tables.grid.columns_menu")}</span>
                  </button>
                  <button
                    type="button"
                    class="nk-tbl-tool-item"
                    class:is-active={gridControls.condPanelOpen}
                    data-testid="grid-cond-format-btn"
                    onclick={() => {
                      gridRef?.toggleCondPanel();
                      close();
                    }}
                  >
                    <Icon name="tag" size={14} />
                    <span>{ft("tables.grid.cond_format")}</span>
                  </button>
                  <button
                    type="button"
                    class="nk-tbl-tool-item"
                    class:is-active={gridControls.wrapText}
                    aria-pressed={gridControls.wrapText}
                    data-testid="grid-wrap-toggle-btn"
                    onclick={() => {
                      gridRef?.toggleGridWrap();
                      close();
                    }}
                  >
                    <Icon name="list" size={14} />
                    <span>{gridControls.wrapText ? ft("tables.grid.wrap_on") : ft("tables.grid.wrap_off")}</span>
                  </button>
                  <button
                    type="button"
                    class="nk-tbl-tool-item"
                    class:is-active={gridControls.summaryFooterVisible}
                    aria-pressed={gridControls.summaryFooterVisible}
                    data-testid="grid-summary-toggle-btn"
                    onclick={() => {
                      gridRef?.toggleSummaryFooter();
                      close();
                    }}
                  >
                    <Icon name="hash" size={14} />
                    <span>{gridControls.summaryFooterVisible ? ft("tables.grid.summary_toggle_hide") : ft("tables.grid.summary_toggle_show")}</span>
                  </button>
                  <button
                    type="button"
                    class="nk-tbl-tool-item"
                    class:is-active={gridControls.fullscreen}
                    data-testid="grid-fullscreen-btn"
                    onclick={() => {
                      gridRef?.triggerFullscreen();
                      close();
                    }}
                  >
                    <Icon name={gridControls.fullscreen ? "minimize" : "maximize"} size={14} />
                    <span>{gridControls.fullscreen ? ft("tables.grid.fullscreen_exit") : ft("tables.grid.fullscreen_enter")}</span>
                  </button>
                </div>

                <div class="nk-tbl-pop-divider"></div>

                <label class="nk-tbl-tool-field">
                  <span>{ft("tables.grid.col_freeze_label")}</span>
                  <select
                    class="nk-input nk-tbl-tool-select"
                    aria-label={ft("tables.grid.col_freeze_label")}
                    data-testid="grid-freeze-select"
                    value={String(gridControls.frozenCount)}
                    onchange={(ev) => {
                      gridRef?.setFrozenColumnCount(Number((ev.currentTarget as HTMLSelectElement).value));
                      close();
                    }}
                  >
                    <option value="0">{ft("tables.grid.col_freeze_none")}</option>
                    {#each [1, 2, 3, 4, 5] as n (n)}
                      {#if n <= gridControls.maxFreezeCount}
                        <option value={String(n)}>{ft("tables.grid.col_freeze_count", { count: n })}</option>
                      {/if}
                    {/each}
                  </select>
                </label>

                <label class="nk-tbl-tool-field">
                  <span>{ft("tables.grid.row_height_label")}</span>
                  <select
                    class="nk-input nk-tbl-tool-select"
                    aria-label={ft("tables.grid.row_height_label")}
                    data-testid="grid-row-height-select"
                    value={String(gridControls.rowHeight)}
                    onchange={(ev) => {
                      gridRef?.setGridRowHeight(Number((ev.currentTarget as HTMLSelectElement).value));
                      close();
                    }}
                  >
                    <option value="32">{ft("tables.grid.row_height_compact")}</option>
                    <option value="42">{ft("tables.grid.row_height_normal")}</option>
                    <option value="64">{ft("tables.grid.row_height_tall")}</option>
                  </select>
                </label>
              {/if}
            </div>
          {/snippet}
        </Popover>

        {#if canWrite && recordsViewMode !== "form"}
          <button
            type="button"
            class="nk-button nk-button-primary nk-tbl-primary-cta"
            disabled={busy}
            data-testid="new-record-btn"
            onclick={handlePrimaryNewRecord}
          >
            <Icon name="plus" size={14} />
            <span>{ft("tables.record_new_btn")}</span>
          </button>
        {/if}
      </div>
    </div>
  {/if}

  <!-- Dismissible Notices (0px when idle) -->
  {#if errorMsg}
    <div class="nk-alert-error nk-tbl-banner" role="alert" data-testid="tables-error">
      <span>{errorMsg}</span>
      <button type="button" class="nk-icon-btn nk-icon-btn--sm" aria-label={ft("tables.close_btn")} onclick={() => (errorMsg = null)}>
        <Icon name="close" size={14} />
      </button>
    </div>
  {/if}
  {#if infoMsg}
    <div class="nk-alert-success nk-tbl-banner" role="status" data-testid="tables-info">
      <span>{infoMsg}</span>
      <button type="button" class="nk-icon-btn nk-icon-btn--sm" aria-label={ft("tables.close_btn")} onclick={() => (infoMsg = null)}>
        <Icon name="close" size={14} />
      </button>
    </div>
  {/if}
  {#if lastExportResult}
    <div class="nk-tbl-export-banner" data-testid="table-export-notes-panel">
      <div class="nk-row" style="justify-content: space-between; width: 100%;">
        <strong>{ft("tables.export.notes_title")}</strong>
        <button type="button" class="nk-icon-btn nk-icon-btn--sm" aria-label={ft("tables.close_btn")} onclick={() => (lastExportResult = null)}>
          <Icon name="close" size={14} />
        </button>
      </div>
      {#if lastExportResult.conversion_notes.length > 0}
        <ul class="nk-list" style="margin: 0.25rem 0 0 0;">
          {#each lastExportResult.conversion_notes as note (note)}
            <li class="nk-list-item">{note}</li>
          {/each}
        </ul>
      {/if}
      {#if lastExportResult.workbook_uid}
        <p class="nk-mono" style="margin: 0.25rem 0 0 0;" data-testid="table-export-wb-uid">{lastExportResult.workbook_uid}</p>
      {/if}
    </div>
  {/if}

  <!-- On-Demand AI Panels (only rendered when user clicks AI menu) -->
  {#if aiBlueprintOpen && canWrite}
    <div class="nk-tbl-ai-dock">
      {#if AiBlueprintComp}
        <AiBlueprintComp
          {t}
          {projectUid}
          onClose={() => (aiBlueprintOpen = false)}
          onCommitted={(createdUids: string[]) => {
            void loadTables(createdUids[0], true);
          }}
        />
      {:else}
        <section class="nk-card" data-testid="ai-table-blueprint-modal">
          <p class="nk-muted">{t("system.status.loading")}</p>
        </section>
      {/if}
    </div>
  {/if}

  {#if activeTable && aiTableOpsOpen}
    <div class="nk-tbl-ai-dock">
      {#if AiTableOpsComp}
        <AiTableOpsComp
          {t}
          {projectUid}
          tableUid={activeTable.table_uid}
          tableName={activeTable.name}
          fields={activeTable.fields}
          {canWrite}
          {activeViewUid}
          {activeFilter}
          {activeSorts}
          {activeGroups}
          {currentPageRecordUids}
          selectedRecordUids={selectedGridRecordUids}
          onClose={() => (aiTableOpsOpen = false)}
          onMutated={() => {
            void handleBatchJobCompleted();
          }}
        />
      {:else}
        <section class="nk-card" data-testid="ai-table-ops-panel">
          <p class="nk-muted">{t("system.status.loading")}</p>
        </section>
      {/if}
    </div>
  {/if}

  {#if activeTable && aiAutofillOpen}
    <div class="nk-tbl-ai-dock">
      {#if AiAutofillComp}
        <AiAutofillComp
          {t}
          {projectUid}
          tableUid={activeTable.table_uid}
          tableName={activeTable.name}
          fields={activeTable.fields}
          {canWrite}
          onClose={() => (aiAutofillOpen = false)}
          onMutated={() => {
            void handleBatchJobCompleted();
          }}
        />
      {:else}
        <section class="nk-card" data-testid="ai-autofill-panel">
          <p class="nk-muted">{t("system.status.loading")}</p>
        </section>
      {/if}
    </div>
  {/if}

  {#if activeTable && sampleDrawerOpen}
    <div class="nk-tbl-ai-dock">
      {#if SampleDrawerComp}
        <SampleDrawerComp
          {t}
          tableUid={activeTable.table_uid}
          {canWrite}
          onClose={() => (sampleDrawerOpen = false)}
          onPromoted={() => {
            if (activeTable) void openTable(activeTable.table_uid);
          }}
        />
      {:else}
        <section class="nk-card" data-testid="table-sample-records-drawer">
          <p class="nk-muted">{t("system.status.loading")}</p>
        </section>
      {/if}
    </div>
  {/if}

  <!-- MAIN DATA STAGE (80%+ Viewport!) -->
  <div class="nk-tbl-stage" data-testid="table-records-panel">
    {#if loading}
      <div class="nk-tbl-center-state">
        <ViewStateBanner {t} state="loading" />
      </div>
    {:else if tables.length === 0}
      <div class="nk-tbl-center-state">
        <div class="nk-empty-state">
          <Icon name="table" size={32} />
          <p class="nk-muted" style="margin: 0.65rem 0 1rem 0;">{ft("tables.empty")}</p>
          {#if canWrite}
            <div class="nk-row" style="justify-content: center; gap: 0.5rem;">
              <button
                type="button"
                class="nk-button nk-button-primary"
                onclick={() => {
                  createMode = "table";
                  createPopoverOpen = true;
                }}
              >
                <Icon name="plus" size={15} />
                <span>{ft("tables.create_btn")}</span>
              </button>
              <button
                type="button"
                class="nk-button"
                onclick={toggleAiBlueprint}
              >
                <Icon name="sparkles" size={15} />
                <span>{t("ai.table_bp.open_btn")}</span>
              </button>
            </div>
          {/if}
        </div>
      </div>
    {:else if activeTable}
      {#if activeGroups.length > 0}
        {@const grandAggs = queryTotalsResult.filter((a) => hasRenderableAggregate(a))}
        <section
          class="nk-tbl-group-summary"
          aria-label={ft("tables.query.group_summary_heading")}
          data-testid="table-group-summary"
        >
          <div class="nk-row" style="justify-content: space-between; margin-bottom: 0.45rem; flex-wrap: wrap; gap: 0.4rem;">
            <strong style="font-size: 0.86rem;">{ft("tables.query.group_summary_heading")}</strong>
            <span class="nk-muted" style="font-size: 0.82rem;" data-testid="group-summary-matched">
              {ft("tables.query.matched_count", { count: queryTotalMatched ?? records.length })}
            </span>
          </div>
          {#if queryGroupsResult.length === 0}
            <p class="nk-muted" style="margin: 0 0 0.4rem 0; font-size: 0.84rem;">{ft("tables.query.empty_groups")}</p>
          {:else}
            <div style="display: flex; flex-direction: column; gap: 0.4rem; margin-bottom: 0.5rem;">
              {#each queryGroupsResult as bucket (bucket.group_key)}
                {@render renderGroupBucket(bucket, 0, "")}
              {/each}
            </div>
          {/if}
          <div
            class="nk-row"
            style="flex-wrap: wrap; gap: 0.45rem; padding-top: 0.45rem; border-top: 1px solid var(--nk-hairline, var(--nk-border)); font-variant-numeric: tabular-nums; align-items: center;"
            data-testid="table-grand-totals"
          >
            <strong style="font-size: 0.84rem;">{ft("tables.query.grand_totals_label")}</strong>
            <span class="nk-badge nk-badge--muted" data-testid="grand-totals-count">
              {ft("tables.query.group_bucket_count", { count: queryTotalMatched ?? records.length })}
            </span>
            {#each grandAggs as agg (agg.field_uid)}
              {@const aggField = getFieldByUid(agg.field_uid)}
              {#if aggField && aggField.field_type === "currency"}
                {#each sortedCurrencyEntries(agg) as [ccy, amt] (ccy)}
                  <span class="nk-badge nk-badge--accent" data-testid={`grand-total-${agg.field_uid}-${ccy}`}>
                    {`${aggField.name} (${ccy}): ${formatAggNumber(amt)}`}
                  </span>
                {/each}
              {:else if aggField && agg.sum !== null && agg.sum !== undefined}
                <span class="nk-badge nk-badge--accent" data-testid={`grand-total-${agg.field_uid}`}>
                  {`${aggField.name}: ${ft("tables.query.agg_sum", { value: formatAggNumber(agg.sum) })}`}
                </span>
              {/if}
            {/each}
          </div>
        </section>
      {/if}

      {#if recordsViewMode === "kanban"}
        <div class="nk-tbl-view-pad">
          {#if KanbanViewComp}
            <KanbanViewComp
              {ft}
              {projectUid}
              tableUid={activeTable.table_uid}
              viewUid={activeSavedView?.view_type === "kanban" ? activeSavedView.view_uid : null}
              fields={activeTable.fields}
              {activeFilter}
              groupByFieldUid={activeKanbanGroupByFieldUid || activeSavedView?.config?.kanban?.group_by_field_uid || null}
              refreshVersion={kanbanRefreshSeq}
              onGroupByChange={handleKanbanGroupByChange}
              onRecordMoved={handleKanbanRecordMoved}
              onOpenRecordDetail={openRecordDetail}
            />
          {:else}
            <ViewStateBanner {t} state="loading" />
          {/if}
        </div>
      {:else if recordsViewMode === "calendar"}
        <div class="nk-tbl-view-pad">
          {#if CalendarViewComp}
            <CalendarViewComp
              {ft}
              {projectUid}
              tableUid={activeTable.table_uid}
              viewUid={activeSavedView?.view_type === "calendar" ? activeSavedView.view_uid : null}
              fields={activeTable.fields}
              {activeFilter}
              startFieldUid={activeCalendarStartFieldUid || null}
              endFieldUid={activeCalendarEndFieldUid || null}
              defaultMode={activeCalendarMode}
              refreshVersion={calendarRefreshSeq}
              onConfigChange={handleCalendarConfigChange}
              onRecordRescheduled={handleCalendarRecordRescheduled}
              onOpenRecordDetail={openRecordDetail}
            />
          {:else}
            <ViewStateBanner {t} state="loading" />
          {/if}
        </div>
      {:else if recordsViewMode === "gallery"}
        <div class="nk-tbl-view-pad">
          {#if GalleryViewComp}
            <GalleryViewComp
              {ft}
              {projectUid}
              tableUid={activeTable.table_uid}
              viewUid={activeSavedView?.view_type === "gallery" ? activeSavedView.view_uid : null}
              fields={activeTable.fields}
              refreshVersion={galleryRefreshSeq}
              onOpenRecordDetail={openRecordDetail}
            />
          {:else}
            <ViewStateBanner {t} state="loading" />
          {/if}
        </div>
      {:else if recordsViewMode === "form" && activeSavedView && activeSavedView.view_type === "form"}
        <div class="nk-tbl-view-pad">
          {#if FormViewComp}
            <FormViewComp
              {ft}
              {projectUid}
              tableUid={activeTable.table_uid}
              viewUid={activeSavedView.view_uid}
              fields={activeTable.fields}
              onOpenRecordDetail={openRecordDetail}
              onSubmitted={handleFormSubmitted}
            />
          {:else}
            <ViewStateBanner {t} state="loading" />
          {/if}
        </div>
      {:else if recordsViewMode === "grid"}
        <VirtualTableGrid
          bind:this={gridRef}
          {ft}
          {locale}
          {userUid}
          tableUid={activeTable.table_uid}
          fields={activeTable.fields}
          {records}
          totalRecordCount={queryTotalMatched ?? activeTable.record_count}
          {canWrite}
          busy={busy || loadingMoreRecords}
          {hasMore}
          hideToolbar={true}
          {recordLeasesByUid}
          {refCandidatesByKind}
          initialLayout={gridLayout}
          onLayoutChange={handleGridLayoutChange}
          onBatchRecords={handleGridBatch}
          onCreateRecord={handleGridCreateRecord}
          onOpenNewRecordForm={(prefill) => void startNewRecord(prefill)}
          onLoadMore={handleGridLoadMore}
          onAddField={handleGridAddField}
          onRenameField={handleGridRenameField}
          onDeleteField={handleGridDeleteField}
          onSetPrimaryField={handleSetPrimaryField}
          onReorderFields={handleGridReorderFields}
          onReorderRecords={handleGridReorderRecords}
          onOpenRecordDetail={openRecordDetail}
          onSelectionChange={handleGridSelectionChange}
          onOpenFieldsDrawer={() => (fieldsDrawerOpen = true)}
          onControlsStateChange={(s) => (gridControls = s)}
        />
      {:else if records.length === 0}
        <div class="nk-tbl-center-state">
          <p class="nk-muted" data-testid="records-empty">{ft("tables.record_empty")}</p>
        </div>
      {:else}
        <!-- Classic Table View -->
        <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
        <div
          role="region"
          aria-label={activeTable.name}
          tabindex="0"
          class="nk-tbl-classic-wrap"
        >
          <table class="nk-tbl-classic" data-testid="basic-records-table">
            <thead>
              <tr>
                {#each activeTable.fields as field (field.field_uid)}
                  <th
                    data-testid={`col-header-${field.field_uid}`}
                    ondblclick={() => {
                      if (canWrite && !busy) startClassicFieldRename(field);
                    }}
                  >
                    {#if classicRenamingFieldUid === field.field_uid}
                      <input
                        bind:this={classicRenameInputEl}
                        class="nk-input nk-tbl-classic-col-rename-input"
                        type="text"
                        maxlength="120"
                        aria-label={ft("tables.field.rename_col_aria", { name: field.name })}
                        data-testid={`classic-col-rename-input-${field.field_uid}`}
                        bind:value={classicRenameFieldDraft}
                        oncompositionstart={() => (classicRenameComposing = true)}
                        oncompositionend={() => (classicRenameComposing = false)}
                        onkeydown={(ev) => handleClassicFieldRenameKeyDown(ev, field)}
                        onblur={() => {
                          if (!classicRenameComposing) void saveClassicFieldRename(field);
                        }}
                      />
                    {:else}
                      <span class="nk-tbl-classic-col-head">
                        <span class={field.is_required ? "nk-tbl-classic-col-label is-required" : "nk-tbl-classic-col-label"}>{field.name}</span>
                        {#if canWrite}
                          <button
                            type="button"
                            class="nk-tbl-classic-col-rename-btn"
                            aria-label={ft("tables.field.rename_col_aria", { name: field.name })}
                            title={ft("tables.field.rename_col_aria", { name: field.name })}
                            data-testid={`classic-col-rename-btn-${field.field_uid}`}
                            onclick={(ev) => {
                              ev.stopPropagation();
                              startClassicFieldRename(field);
                            }}
                          >
                            <Icon name="edit" size={12} />
                          </button>
                          {#if !field.is_primary}
                            <button
                              type="button"
                              class="nk-tbl-classic-col-delete-btn"
                              disabled={busy}
                              aria-label={ft("tables.field.delete_col_aria", { name: field.name })}
                              title={ft("tables.field.delete_col_aria", { name: field.name })}
                              data-testid={`classic-col-delete-btn-${field.field_uid}`}
                              onclick={(ev) => {
                                ev.stopPropagation();
                                void handleGridDeleteField(field.field_uid);
                              }}
                            >
                              <Icon name="trash" size={12} />
                            </button>
                          {/if}
                        {/if}
                      </span>
                    {/if}
                    {#if field.is_primary}
                      <span class="nk-badge nk-badge--muted" data-testid={`primary-field-badge-${field.field_uid}`}>
                        {ft("tables.field.primary_badge")}
                      </span>
                    {/if}
                    {#if isSensitiveField(field)}
                      <span class="nk-badge nk-badge--muted" data-testid={`sensitive-field-badge-${field.field_uid}`}>
                        {ft("tables.sensitive.badge")}
                      </span>
                    {/if}
                  </th>
                {/each}
                <th>{ft("tables.actions_col")}</th>
              </tr>
            </thead>
            <tbody>
              {#each records as rec (rec.record_uid)}
                {@const recLease = recordLeasesByUid[rec.record_uid]}
                <tr data-testid={`record-row-${rec.record_uid}`}>
                  {#each activeTable.fields as field (field.field_uid)}
                    {@const cellVal = rec.values[field.field_uid]}
                    {@const cellMeta = rec.computed_meta?.[field.field_uid]}
                    {@const computedStatus = getComputedStatus(cellVal, cellMeta)}
                    {@const cellRedacted =
                      computedStatus === "redacted" || isRedactedValue(cellVal)}
                    {@const cellErr = cellRedacted ? null : getComputedError(cellVal, cellMeta)}
                    {@const showLastValid =
                      !cellRedacted && computedStatus === "error" && hasLastValidValue(cellMeta)}
                    <td
                      data-testid={`cell-${rec.record_uid}-${field.field_uid}`}
                      data-computed-status={computedStatus ?? undefined}
                      ondblclick={() => {
                        if (canWrite && !busy) void startEditRecord(rec);
                      }}
                    >
                      {#if cellRedacted}
                        <span
                          class="nk-muted"
                          data-redacted="true"
                          data-testid={`sensitive-redacted-cell-${rec.record_uid}-${field.field_uid}`}
                        >
                          {ft("tables.sensitive.redacted")}
                        </span>
                      {:else if cellErr}
                        <span
                          class="nk-badge nk-badge--danger"
                          data-derived-error={cellErr.code}
                          data-testid={`derived-error-cell-${rec.record_uid}-${field.field_uid}`}
                          title={cellErr.message ?? cellErr.code}
                        >
                          {formatDerivedErrorLabel(ft, cellErr)}
                        </span>
                        {#if showLastValid && cellMeta}
                          {@const lvText = formatDerivedCellValue(cellMeta.last_valid_value, ft)}
                          {@const lvTime = formatComputedTimestamp(cellMeta.last_valid_at_ms, locale)}
                          <span
                            class="nk-tbl-valid-chip"
                            data-testid={`computed-last-valid-${rec.record_uid}-${field.field_uid}`}
                            title={lvTime
                              ? ft("tables.computed.last_valid_title_at", { value: lvText, time: lvTime })
                              : ft("tables.computed.last_valid_title", { value: lvText })}
                          >
                            {ft("tables.computed.last_valid_chip", { value: lvText })}
                          </span>
                        {/if}
                      {:else if isReferenceField(field.field_type) && isResolvedReferenceValue(cellVal) && cellVal.stale}
                        <span
                          class="nk-muted"
                          data-testid={`stale-ref-badge-${rec.record_uid}-${field.field_uid}`}
                        >
                          {`${ft("tables.ref.stale")} (${cellVal.ref_uid})`}
                        </span>
                      {:else}
                        <span>{displayCellValue(cellVal, field)}</span>
                        {#if computedStatus === "stale"}
                          <span
                            class="nk-tbl-stale-chip"
                            data-computed-status="stale"
                            data-testid={`computed-stale-${rec.record_uid}-${field.field_uid}`}
                            title={cellMeta
                              ? ft("tables.computed.stale_title", { seq: cellMeta.recalc_seq })
                              : ft("tables.computed.stale")}
                          >
                            {ft("tables.computed.stale")}
                          </span>
                        {/if}
                      {/if}
                    </td>
                  {/each}
                  <td>
                    <div class="nk-row" style="flex-wrap: wrap; gap: 0.3rem;">
                      <button
                        type="button"
                        class="nk-btn-ghost nk-tbl-sm-btn"
                        disabled={busy}
                        data-testid={`classic-row-detail-${rec.record_uid}`}
                        onclick={() => openRecordDetail(rec.record_uid)}
                      >
                        {ft("tables.detail.open_btn")}
                      </button>
                      {#if canWrite}
                        {#if recLease && recLease.holder_uid !== userUid}
                          <span class="nk-badge nk-badge--warn" data-testid={`record-locked-badge-${rec.record_uid}`}>
                            {ft("tables.lease.record_locked_badge", {
                              holder: recLease.holder_uid,
                            })}
                          </span>
                          {#if isProjectAdmin}
                            <button
                              type="button"
                              class="nk-button nk-button-danger nk-tbl-sm-btn"
                              disabled={busy}
                              data-testid={`takeover-record-lease-${rec.record_uid}`}
                              onclick={() => void handleTakeoverRecordLease(rec.record_uid)}
                            >
                              {ft("tables.lease.record_takeover_btn")}
                            </button>
                          {/if}
                        {/if}
                        <button
                          type="button"
                          class="nk-btn-ghost nk-tbl-sm-btn"
                          disabled={busy}
                          data-testid={`edit-record-btn-${rec.record_uid}`}
                          onclick={() => void startEditRecord(rec)}
                        >
                          {ft("tables.record_edit_btn")}
                        </button>
                        <button
                          type="button"
                          class="nk-btn-ghost nk-tbl-sm-btn nk-tbl-danger-text"
                          disabled={busy}
                          data-testid={`delete-record-btn-${rec.record_uid}`}
                          onclick={() => void handleDeleteRecord(rec.record_uid)}
                        >
                          {ft("tables.record_delete_btn")}
                        </button>
                      {/if}
                    </div>
                  </td>
                </tr>
              {/each}
            </tbody>
          </table>

          {#if hasMore && nextCursor}
            <div style="padding: 0.75rem;">
              <button
                type="button"
                class="nk-button"
                disabled={busy}
                data-testid="load-more-records-btn"
                onclick={() => void loadActiveRecords(activeTable!.table_uid, nextCursor, true)}
              >
                {ft("tables.record_load_more")}
              </button>
            </div>
          {/if}
        </div>
      {/if}

      <!-- Compact Currency Summary Strip (at bottom, zero chrome above table) -->
      {#if currencyFields.length > 0}
        <div class="nk-tbl-currency-strip" data-testid="currency-summary-bar">
          <span class="nk-muted" style="font-weight: 600;">{ft("tables.currency.summary_heading")}:</span>
          {#each currencyFields as cField (cField.field_uid)}
            {@const agg = currencyAggregates[cField.field_uid]}
            <div class="nk-row" style="gap: 0.35rem;" data-testid={`currency-summary-${cField.field_uid}`}>
              <span>{cField.name}</span>
              {#if agg && Object.keys(agg.sums_by_currency).length > 0}
                {#each Object.entries(agg.sums_by_currency) as [ccy, sum] (ccy)}
                  <span class="nk-badge nk-badge--muted" data-testid={`currency-sum-${cField.field_uid}-${ccy}`}>
                    {`${ccy}: ${sum}`}
                  </span>
                {/each}
                {#if agg.mixed_currencies && !agg.grand_total}
                  <span
                    class="nk-badge nk-badge--danger"
                    role="status"
                    data-testid={`currency-mixed-warning-${cField.field_uid}`}
                  >
                    {ft("tables.currency.mixed_forbidden")}
                  </span>
                {/if}
              {:else}
                <span class="nk-muted">{ft("tables.currency.empty")}</span>
              {/if}
            </div>
          {/each}
        </div>
      {/if}
    {/if}
  </div>

  <!-- SLIDE-OVER DRAWER 1: Field Manager (0px taken above table by default!) -->
  {#if activeTable}
    <SlideDrawer
      bind:open={fieldsDrawerOpen}
      title={ft("tables.fields_heading")}
      subtitle={`${activeTable.name} · ${ft("tables.schema_version", { version: activeTable.schema_version })}`}
      width="35rem"
      testid="table-fields-panel"
      closeLabel={ft("tables.close_btn")}
    >
      <div class="nk-tbl-drawer-stack">
        {#if canWrite}
          <form
            class="nk-tbl-drawer-card"
            data-testid="table-meta-form"
            onsubmit={(ev) => {
              ev.preventDefault();
              if (activeTable) {
                void saveRenameTable(activeTable.table_uid, tableMetaNameDraft, tableMetaDescDraft);
              }
            }}
          >
            <div class="nk-tbl-drawer-sec-title">{ft("tables.meta_heading")}</div>
            <div class="nk-tbl-form-grid">
              <label class="nk-tbl-field">
                <span>{ft("tables.rename_input_label")}</span>
                <input
                  class="nk-input"
                  type="text"
                  maxlength="120"
                  placeholder={ft("tables.rename_placeholder")}
                  data-testid="drawer-table-name-input"
                  bind:value={tableMetaNameDraft}
                />
              </label>
              <label class="nk-tbl-field">
                <span>{ft("tables.description_label")}</span>
                <input
                  class="nk-input"
                  type="text"
                  maxlength="2000"
                  placeholder={ft("tables.description_placeholder")}
                  data-testid="drawer-table-desc-input"
                  bind:value={tableMetaDescDraft}
                />
              </label>
            </div>
            <div class="nk-row" style="justify-content: flex-end; margin-top: 0.55rem;">
              <button
                type="submit"
                class="nk-button nk-button-primary nk-tbl-sm-btn"
                disabled={busy ||
                  !tableMetaNameDraft.trim() ||
                  (tableMetaNameDraft.trim() === activeTable.name &&
                    tableMetaDescDraft.trim() === (activeTable.description ?? ""))}
                data-testid="drawer-table-meta-save-btn"
              >
                {ft("tables.meta_save_btn")}
              </button>
            </div>
          </form>

          <div class="nk-tbl-drawer-card">
            <form
              class="nk-tbl-add-field-grid"
              onsubmit={handleAddField}
              data-testid="add-field-form"
            >
              <input
                class="nk-input"
                type="text"
                aria-label={ft("tables.field_name_placeholder")}
                placeholder={ft("tables.field_name_placeholder")}
                data-testid="new-field-name-input"
                bind:value={newFieldName}
              />
              <select
                class="nk-input"
                aria-label={ft("tables.fields_heading")}
                data-testid="new-field-type-select"
                bind:value={newFieldType}
              >
                <option value="text">{ft("tables.type.text")}</option>
                <option value="url">{ft("tables.type.url")}</option>
                <option value="email">{ft("tables.type.email")}</option>
                <option value="phone">{ft("tables.type.phone")}</option>
                <option value="integer">{ft("tables.type.integer")}</option>
                <option value="decimal">{ft("tables.type.decimal")}</option>
                <option value="currency">{ft("tables.type.currency")}</option>
                <option value="percent">{ft("tables.type.percent")}</option>
                <option value="date">{ft("tables.type.date")}</option>
                <option value="datetime">{ft("tables.type.datetime")}</option>
                <option value="duration">{ft("tables.type.duration")}</option>
                <option value="status">{ft("tables.type.status")}</option>
                <option value="single_select">{ft("tables.type.single_select")}</option>
                <option value="multi_select">{ft("tables.type.multi_select")}</option>
                <option value="checkbox">{ft("tables.type.checkbox")}</option>
                <option value="member">{ft("tables.type.member")}</option>
                <option value="agent">{ft("tables.type.agent")}</option>
                <option value="task">{ft("tables.type.task")}</option>
                <option value="document">{ft("tables.type.document")}</option>
                <option value="attachment">{ft("tables.type.attachment")}</option>
                <option value="auto_number">{ft("tables.type.auto_number")}</option>
                <option value="created_at">{ft("tables.type.created_at")}</option>
                <option value="created_by">{ft("tables.type.created_by")}</option>
                <option value="updated_at">{ft("tables.type.updated_at")}</option>
                <option value="updated_by">{ft("tables.type.updated_by")}</option>
                <option value="formula">{ft("tables.type.formula")}</option>
                <option value="ai_fill">{t("ai.autofill.field_type_label")}</option>
              </select>
              <button
                type="submit"
                class="nk-button nk-button-primary"
                disabled={busy || !newFieldName.trim()}
                data-testid="add-field-btn"
              >
                {ft("tables.field_add_btn")}
              </button>

              {#if newFieldType === "text"}
                <label class="nk-row nk-tbl-full-span" style="gap: 0.35rem; font-size: 0.84rem;">
                  <input type="checkbox" data-testid="field-cfg-multiline" bind:checked={newFieldMultiline} />
                  <span>{ft("tables.field.cfg.multiline")}</span>
                </label>
              {/if}
              {#if newFieldType === "decimal" || newFieldType === "currency" || newFieldType === "percent"}
                <div class="nk-row nk-tbl-full-span" style="gap: 0.4rem; flex-wrap: wrap;">
                  <input
                    class="nk-input"
                    style="max-width: 6rem;"
                    type="number"
                    min="0"
                    max="12"
                    aria-label={ft("tables.field.cfg.scale")}
                    placeholder={ft("tables.field.cfg.scale")}
                    data-testid="field-cfg-scale"
                    bind:value={newFieldScale}
                  />
                  <select
                    class="nk-input"
                    style="max-width: 9rem;"
                    aria-label={ft("tables.field.cfg.rounding")}
                    data-testid="field-cfg-rounding"
                    bind:value={newFieldRounding}
                  >
                    {#each ROUNDING_MODES as mode (mode)}
                      <option value={mode}>{ft(`tables.field.rounding.${mode}`)}</option>
                    {/each}
                  </select>
                  {#if newFieldType === "currency"}
                    <select
                      class="nk-input"
                      style="max-width: 6.5rem;"
                      aria-label={ft("tables.field.cfg.currency")}
                      data-testid="field-cfg-currency"
                      bind:value={newFieldDefaultCurrency}
                    >
                      {#each CURRENCY_CODES as code (code)}
                        <option value={code}>{code}</option>
                      {/each}
                    </select>
                  {/if}
                </div>
              {/if}
              {#if isSelectFieldType(newFieldType)}
                <input
                  class="nk-input nk-tbl-full-span"
                  type="text"
                  aria-label={ft("tables.field.cfg.options_placeholder")}
                  placeholder={ft("tables.field.cfg.options_placeholder")}
                  data-testid="field-cfg-options"
                  bind:value={newFieldOptionsInput}
                />
              {/if}
              {#if newFieldType === "auto_number"}
                <input
                  class="nk-input nk-tbl-full-span"
                  type="text"
                  aria-label={ft("tables.field.auto_prefix")}
                  placeholder={ft("tables.field.auto_prefix")}
                  data-testid="field-cfg-auto-prefix"
                  bind:value={newFieldAutoPrefix}
                />
              {/if}
            </form>

            <div class="nk-row" style="gap: 0.35rem; flex-wrap: wrap; margin-top: 0.65rem; padding-top: 0.6rem; border-top: 1px solid var(--nk-hairline, var(--nk-border));">
              <button
                type="button"
                class="nk-btn-ghost nk-tbl-sm-btn"
                disabled={busy || tables.length === 0}
                aria-expanded={relationFormOpen}
                data-testid="table-add-relation-btn"
                onclick={toggleRelationForm}
              >
                <Icon name="link" size={13} />
                <span>{relationFormOpen ? ft("tables.relation.close_btn") : ft("tables.relation.add_btn")}</span>
              </button>
              <button
                type="button"
                class="nk-btn-ghost nk-tbl-sm-btn"
                disabled={busy}
                aria-expanded={derivedFormOpen}
                data-testid="table-add-derived-btn"
                onclick={toggleDerivedForm}
              >
                <Icon name="hash" size={13} />
                <span>{derivedFormOpen ? ft("tables.derived.close_btn") : ft("tables.derived.add_btn")}</span>
              </button>
              <button
                type="button"
                class="nk-btn-ghost nk-tbl-sm-btn"
                disabled={busy}
                aria-expanded={formulaFormOpen}
                data-testid="table-add-formula-btn"
                onclick={toggleFormulaForm}
              >
                <Icon name="code" size={13} />
                <span>{formulaFormOpen ? ft("tables.formula.close_form_btn") : ft("tables.formula.add_btn")}</span>
              </button>
            </div>
          </div>
        {/if}

        {#if canWrite && relationFormOpen}
          <form class="nk-tbl-drawer-card" onsubmit={handleCreateRelation} data-testid="relation-create-form">
            <div class="nk-tbl-drawer-sec-title">{ft("tables.relation.heading")}</div>
            <div class="nk-tbl-form-grid">
              <label class="nk-tbl-field">
                <span>{ft("tables.relation.name_label")}</span>
                <input class="nk-input" type="text" placeholder={ft("tables.relation.name_placeholder")} data-testid="relation-name-input" bind:value={relationName} />
              </label>
              <label class="nk-tbl-field">
                <span>{ft("tables.relation.target_table_label")}</span>
                <select class="nk-input" data-testid="relation-target-table-select" bind:value={relationTargetTableUid}>
                  <option value="">{ft("tables.relation.target_table_placeholder")}</option>
                  {#each tables as targetTbl (targetTbl.table_uid)}
                    <option value={targetTbl.table_uid}>{targetTbl.name}</option>
                  {/each}
                </select>
              </label>
              <label class="nk-tbl-field">
                <span>{ft("tables.relation.cardinality_label")}</span>
                <select class="nk-input" data-testid="relation-cardinality-select" bind:value={relationCardinality}>
                  {#each RELATION_CARDINALITIES as card (card)}
                    <option value={card}>{ft(`tables.relation.cardinality.${card}`)}</option>
                  {/each}
                </select>
              </label>
            </div>
            <div class="nk-row" style="flex-wrap: wrap; gap: 0.65rem; margin: 0.5rem 0;">
              <label class="nk-row" style="gap: 0.35rem; font-size: 0.84rem;">
                <input type="checkbox" data-testid="relation-bidirectional-checkbox" bind:checked={relationBidirectional} />
                <span>{ft("tables.relation.bidirectional_label")}</span>
              </label>
              {#if relationBidirectional}
                <input class="nk-input" style="max-width: 14rem;" type="text" aria-label={ft("tables.relation.reverse_name_label")} placeholder={ft("tables.relation.reverse_name_placeholder")} data-testid="relation-reverse-name-input" bind:value={relationReverseName} />
              {/if}
            </div>
            <div class="nk-row" style="gap: 0.45rem;">
              <button type="submit" class="nk-button nk-button-primary" disabled={busy || !relationName.trim() || !relationTargetTableUid} data-testid="relation-create-submit-btn">
                {ft("tables.relation.submit_btn")}
              </button>
              <button type="button" class="nk-btn-ghost" disabled={busy} onclick={toggleRelationForm}>
                {ft("tables.field_cancel_btn")}
              </button>
            </div>
          </form>
        {/if}

        {#if canWrite && derivedFormOpen}
          <form class="nk-tbl-drawer-card" onsubmit={handleCreateDerivedField} data-testid="derived-field-form">
            <div class="nk-tbl-drawer-sec-title">{ft("tables.derived.heading")}</div>
            {#if activeRelationFields.length === 0}
              <p class="nk-muted" style="margin: 0 0 0.5rem 0; font-size: 0.84rem;" data-testid="derived-no-relations-hint">
                {ft("tables.derived.no_relations_hint")}
              </p>
            {:else}
              <div class="nk-tbl-form-grid">
                <label class="nk-tbl-field">
                  <span>{ft("tables.derived.kind_label")}</span>
                  <select class="nk-input" data-testid="derived-kind-select" bind:value={derivedKind}>
                    <option value="lookup">{ft("tables.derived.kind.lookup")}</option>
                    <option value="rollup">{ft("tables.derived.kind.rollup")}</option>
                  </select>
                </label>
                <label class="nk-tbl-field">
                  <span>{ft("tables.derived.name_label")}</span>
                  <input class="nk-input" type="text" placeholder={ft("tables.derived.name_placeholder")} data-testid="derived-name-input" bind:value={derivedName} />
                </label>
                <label class="nk-tbl-field">
                  <span>{ft("tables.derived.relation_label")}</span>
                  <select class="nk-input" data-testid="derived-relation-select" value={derivedRelationFieldUid} onchange={handleDerivedRelationChange}>
                    <option value="">{ft("tables.derived.relation_placeholder")}</option>
                    {#each activeRelationFields as relField (relField.field_uid)}
                      <option value={relField.field_uid}>{relField.name}</option>
                    {/each}
                  </select>
                </label>
                <label class="nk-tbl-field">
                  <span>{ft("tables.derived.target_field_label")}</span>
                  <select class="nk-input" disabled={derivedTargetLoading || !derivedRelationFieldUid} data-testid="derived-target-field-select" bind:value={derivedTargetFieldUid}>
                    <option value="">
                      {derivedTargetLoading ? ft("tables.derived.target_fields_loading") : ft("tables.derived.target_field_placeholder")}
                    </option>
                    {#each derivedTargetFields as tgtField (tgtField.field_uid)}
                      <option value={tgtField.field_uid}>{tgtField.name}</option>
                    {/each}
                  </select>
                </label>
                {#if derivedKind === "rollup"}
                  <label class="nk-tbl-field">
                    <span>{ft("tables.derived.rollup_op_label")}</span>
                    <select class="nk-input" data-testid="derived-rollup-op-select" bind:value={derivedRollupOp}>
                      {#each ROLLUP_OPS as op (op)}
                        <option value={op}>{ft(`tables.derived.op.${op}`)}</option>
                      {/each}
                    </select>
                  </label>
                {/if}
              </div>
            {/if}
            <div class="nk-row" style="gap: 0.45rem; margin-top: 0.55rem;">
              <button type="submit" class="nk-button nk-button-primary" disabled={busy || derivedTargetLoading || !derivedName.trim() || !derivedRelationFieldUid || !derivedTargetFieldUid} data-testid="derived-create-submit-btn">
                {ft("tables.derived.submit_btn")}
              </button>
              <button type="button" class="nk-btn-ghost" disabled={busy} onclick={toggleDerivedForm}>
                {ft("tables.field_cancel_btn")}
              </button>
            </div>
          </form>
        {/if}

        {#if canWrite && formulaFormOpen}
          <form class="nk-tbl-drawer-card" onsubmit={handleCreateFormulaField} data-testid="formula-create-form">
            <div class="nk-tbl-drawer-sec-title">{ft("tables.formula.create_heading")}</div>
            <label class="nk-tbl-field">
              <span>{ft("tables.formula.create_name_label")}</span>
              <input class="nk-input" type="text" placeholder={ft("tables.formula.create_name_placeholder")} data-testid="formula-create-name-input" bind:value={formulaNewFieldName} />
            </label>
            <div class="nk-row" style="gap: 0.45rem; margin-top: 0.55rem;">
              <button type="submit" class="nk-button nk-button-primary" disabled={busy || !formulaNewFieldName.trim()} data-testid="formula-create-submit-btn">
                {ft("tables.formula.create_submit_btn")}
              </button>
              <button type="button" class="nk-btn-ghost" disabled={busy} onclick={toggleFormulaForm}>
                {ft("tables.field_cancel_btn")}
              </button>
            </div>
          </form>
        {/if}

        <ul class="nk-tbl-field-list" data-testid="field-list">
          {#each activeTable.fields as field, idx (field.field_uid)}
            <li class="nk-tbl-field-item" data-testid={`field-row-${field.field_uid}`}>
              <div class="nk-tbl-field-item-head">
                <div class="nk-row" style="gap: 0.35rem; flex-wrap: wrap; min-width: 0;">
                  {#if renamingFieldUid === field.field_uid}
                    <input
                      class="nk-input"
                      style="max-width: 11rem; padding: 0.25rem 0.5rem;"
                      type="text"
                      aria-label={ft("tables.field_rename_btn")}
                      data-testid={`rename-field-input-${field.field_uid}`}
                      bind:value={renameFieldDraft}
                      onkeydown={(ev) => {
                        if (ev.isComposing || ev.key === "Process" || ev.keyCode === 229) return;
                        if (ev.key === "Enter") {
                          ev.preventDefault();
                          void saveRenameField(field.field_uid);
                        } else if (ev.key === "Escape") {
                          ev.preventDefault();
                          renamingFieldUid = null;
                        }
                      }}
                    />
                    <button
                      type="button"
                      class="nk-button nk-button-primary nk-tbl-sm-btn"
                      disabled={busy}
                      data-testid={`save-rename-field-${field.field_uid}`}
                      onclick={() => void saveRenameField(field.field_uid)}
                    >
                      {ft("tables.field_save_btn")}
                    </button>
                    <button type="button" class="nk-btn-ghost nk-tbl-sm-btn" onclick={() => (renamingFieldUid = null)}>
                      {ft("tables.field_cancel_btn")}
                    </button>
                  {:else}
                    <strong class="nk-tbl-field-name" data-testid={`field-name-${field.field_uid}`}>{field.name}</strong>
                    <span class="nk-badge nk-badge--muted">{fieldTypeLabel(field.field_type)}</span>
                    {#if field.is_primary}
                      <span class="nk-badge nk-badge--accent" data-testid={`field-list-primary-badge-${field.field_uid}`}>
                        {ft("tables.field.primary_badge")}
                      </span>
                    {/if}
                    {#if field.is_required}
                      <span class="nk-badge nk-badge--muted">{ft("tables.field.required")}</span>
                    {/if}
                    {#if field.is_unique}
                      <span class="nk-badge nk-badge--muted">{ft("tables.field.unique")}</span>
                    {/if}
                    {#if isSensitiveField(field)}
                      <span class="nk-badge nk-badge--warn" data-testid={`field-list-sensitive-badge-${field.field_uid}`}>
                        {ft("tables.sensitive.badge")}
                      </span>
                    {/if}
                  {/if}
                </div>

                {#if canWrite && renamingFieldUid !== field.field_uid}
                  <div class="nk-row" style="gap: 0.2rem; flex-wrap: wrap;">
                    {#if field.field_type === "formula"}
                      <button
                        type="button"
                        class="nk-button nk-button-primary nk-tbl-sm-btn"
                        disabled={busy}
                        data-testid={`field-edit-formula-${field.field_uid}`}
                        onclick={() => openFormulaEditor(field)}
                      >
                        {ft("tables.formula.edit_btn")}
                      </button>
                    {/if}
                    {#if isSelectFieldType(field.field_type)}
                      <button
                        type="button"
                        class="nk-btn-ghost nk-tbl-sm-btn"
                        disabled={busy}
                        data-testid={`manage-options-btn-${field.field_uid}`}
                        onclick={() => toggleOptionManager(field.field_uid)}
                      >
                        {managingOptionsFieldUid === field.field_uid ? ft("tables.options.close_btn") : ft("tables.options.manage_btn")}
                      </button>
                    {/if}
                    <button
                      type="button"
                      class="nk-btn-ghost nk-tbl-sm-btn"
                      disabled={busy}
                      data-testid={`field-settings-btn-${field.field_uid}`}
                      onclick={() => toggleFieldSettings(field)}
                    >
                      {settingsFieldUid === field.field_uid ? ft("tables.field.settings_close_btn") : ft("tables.field.settings_btn")}
                    </button>
                    <button
                      type="button"
                      class="nk-btn-ghost nk-tbl-sm-btn"
                      disabled={busy}
                      data-testid={`rename-field-btn-${field.field_uid}`}
                      onclick={() => startRenameField(field)}
                    >
                      {ft("tables.field_rename_btn")}
                    </button>
                    <button
                      type="button"
                      class="nk-icon-btn nk-icon-btn--sm"
                      disabled={busy || idx === 0}
                      aria-label={ft("tables.field_move_left")}
                      title={ft("tables.field_move_left")}
                      data-testid={`move-left-field-${field.field_uid}`}
                      onclick={() => void moveField(idx, -1)}
                    >
                      <Icon name="chevron-up" size={14} />
                    </button>
                    <button
                      type="button"
                      class="nk-icon-btn nk-icon-btn--sm"
                      disabled={busy || idx === activeTable.fields.length - 1}
                      aria-label={ft("tables.field_move_right")}
                      title={ft("tables.field_move_right")}
                      data-testid={`move-right-field-${field.field_uid}`}
                      onclick={() => void moveField(idx, 1)}
                    >
                      <Icon name="chevron-down" size={14} />
                    </button>
                    <button
                      type="button"
                      class="nk-btn-ghost nk-tbl-sm-btn"
                      disabled={busy}
                      data-testid={`toggle-index-field-${field.field_uid}`}
                      onclick={() => void toggleFieldIndex(field)}
                    >
                      {field.is_indexed ? ft("tables.field_indexed_on") : ft("tables.field_indexed_off")}
                    </button>
                    {#if !field.is_primary}
                      <button
                        type="button"
                        class="nk-btn-ghost nk-tbl-sm-btn nk-tbl-danger-text"
                        disabled={busy}
                        data-testid={`field-quick-delete-btn-${field.field_uid}`}
                        onclick={() => {
                          settingsFieldUid = field.field_uid;
                          syncSettingsDraftFromField(field);
                          convertPreview = null;
                          convertPreviewFieldUid = null;
                          void handleStartDeleteField(field);
                        }}
                      >
                        {ft("tables.field.delete_btn")}
                      </button>
                    {/if}
                  </div>
                {/if}
              </div>

              {#if canWrite && settingsFieldUid === field.field_uid}
                <div class="nk-tbl-field-subpanel" data-testid={`field-settings-panel-${field.field_uid}`}>
                  <div class="nk-tbl-drawer-sec-title">{ft("tables.field.settings_heading")}</div>
                  <div class="nk-tbl-form-grid">
                    <label class="nk-tbl-field">
                      <span>{ft("tables.field.description")}</span>
                      <input class="nk-input" type="text" placeholder={ft("tables.field.description_placeholder")} data-testid={`field-desc-input-${field.field_uid}`} bind:value={settingsDescDraft} />
                    </label>
                    <label class="nk-tbl-field">
                      <span>{ft("tables.field.default_value")}</span>
                      <input class="nk-input" type="text" placeholder={ft("tables.field.default_value_placeholder")} data-testid={`field-default-input-${field.field_uid}`} bind:value={settingsDefaultDraft} />
                    </label>
                  </div>
                  <div class="nk-row" style="flex-wrap: wrap; gap: 0.75rem; font-size: 0.84rem;">
                    <label class="nk-row" style="gap: 0.3rem;">
                      <input type="checkbox" data-testid={`field-required-toggle-${field.field_uid}`} bind:checked={settingsRequiredDraft} />
                      <span>{ft("tables.field.required")}</span>
                    </label>
                    <label class="nk-row" style="gap: 0.3rem;">
                      <input type="checkbox" data-testid={`field-unique-toggle-${field.field_uid}`} bind:checked={settingsUniqueDraft} />
                      <span>{ft("tables.field.unique")}</span>
                    </label>
                  </div>

                  {#if isProjectAdmin}
                    <div class="nk-tbl-subbox" data-testid={`field-sensitive-section-${field.field_uid}`}>
                      <div class="nk-tbl-drawer-sec-title">{ft("tables.sensitive.heading")}</div>
                      <label class="nk-row" style="gap: 0.35rem; font-size: 0.84rem;">
                        <input type="checkbox" data-testid={`field-sensitive-toggle-${field.field_uid}`} bind:checked={settingsSensitiveEnabled} />
                        <span>{ft("tables.sensitive.enable_toggle")}</span>
                      </label>
                      <div class="nk-row" style="flex-wrap: wrap; gap: 0.65rem; font-size: 0.82rem;">
                        <label class="nk-row" style="gap: 0.25rem;">
                          <input type="checkbox" disabled={!settingsSensitiveEnabled} data-testid={`field-sensitive-editor-view-${field.field_uid}`} bind:checked={settingsAllowEditorView} />
                          <span>{ft("tables.sensitive.allow_editor_view")}</span>
                        </label>
                        <label class="nk-row" style="gap: 0.25rem;">
                          <input type="checkbox" disabled={!settingsSensitiveEnabled} data-testid={`field-sensitive-viewer-view-${field.field_uid}`} bind:checked={settingsAllowViewerView} />
                          <span>{ft("tables.sensitive.allow_viewer_view")}</span>
                        </label>
                        <label class="nk-row" style="gap: 0.25rem;">
                          <input type="checkbox" disabled={!settingsSensitiveEnabled} data-testid={`field-sensitive-editor-edit-${field.field_uid}`} bind:checked={settingsAllowEditorEdit} />
                          <span>{ft("tables.sensitive.allow_editor_edit")}</span>
                        </label>
                        <label class="nk-row" style="gap: 0.25rem;">
                          <input type="checkbox" disabled={!settingsSensitiveEnabled} data-testid={`field-sensitive-outbound-${field.field_uid}`} bind:checked={settingsAllowOutbound} />
                          <span>{ft("tables.sensitive.allow_outbound")}</span>
                        </label>
                        <label class="nk-row" style="gap: 0.25rem;">
                          <input type="checkbox" disabled={!settingsSensitiveEnabled} data-testid={`field-sensitive-model-${field.field_uid}`} bind:checked={settingsAllowModel} />
                          <span>{ft("tables.sensitive.allow_model")}</span>
                        </label>
                        <label class="nk-row" style="gap: 0.25rem;">
                          <input type="checkbox" disabled={!settingsSensitiveEnabled} data-testid={`field-sensitive-agent-${field.field_uid}`} bind:checked={settingsAllowAgent} />
                          <span>{ft("tables.sensitive.allow_agent")}</span>
                        </label>
                      </div>
                    </div>
                  {/if}

                  <div class="nk-row" style="flex-wrap: wrap; gap: 0.45rem;">
                    <button type="button" class="nk-button nk-button-primary nk-tbl-sm-btn" disabled={busy} data-testid={`field-save-settings-btn-${field.field_uid}`} onclick={() => void saveFieldSettings(field)}>
                      {ft("tables.field.save_settings_btn")}
                    </button>
                    {#if !field.is_primary}
                      <button type="button" class="nk-button nk-tbl-sm-btn" disabled={busy} data-testid={`field-set-primary-btn-${field.field_uid}`} onclick={() => void handleSetPrimaryField(field.field_uid)}>
                        {ft("tables.field.set_primary_btn")}
                      </button>
                    {/if}
                  </div>

                  {#if !isSystemReadonlyField(field.field_type) && field.field_type !== "relation" && !isDerivedField(field.field_type)}
                    <div class="nk-tbl-subbox">
                      <div class="nk-tbl-drawer-sec-title">{ft("tables.field.convert_heading")}</div>
                      <div class="nk-row" style="flex-wrap: wrap; gap: 0.45rem; align-items: center;">
                        <select
                          class="nk-input"
                          style="max-width: 10rem;"
                          aria-label={ft("tables.field.convert_target_label")}
                          data-testid={`field-convert-type-${field.field_uid}`}
                          bind:value={convertTargetType}
                          onchange={() => {
                            convertPreview = null;
                            convertPreviewFieldUid = null;
                          }}
                        >
                          {#each CONVERTIBLE_FIELD_TYPES as ftype (ftype)}
                            <option value={ftype}>{fieldTypeLabel(ftype)}</option>
                          {/each}
                        </select>
                        <button type="button" class="nk-button nk-tbl-sm-btn" disabled={busy} data-testid={`field-convert-preview-btn-${field.field_uid}`} onclick={() => void handlePreviewConvertField(field)}>
                          {ft("tables.field.convert_preview_btn")}
                        </button>
                      </div>

                      {#if convertPreview && convertPreviewFieldUid === field.field_uid}
                        {@const previewOk = convertPreview.ok_count ?? convertPreview.success_count ?? 0}
                        <div class="nk-tbl-subbox" role="region" aria-label={ft("tables.field.convert_heading")}>
                          <div data-testid="field-convert-preview-summary">
                            {ft("tables.field.convert_summary", {
                              ok: previewOk,
                              lossy: convertPreview.lossy_count ?? 0,
                              failed: convertPreview.failed_count ?? 0,
                            })}
                          </div>
                          {#if convertPreview.samples && convertPreview.samples.length > 0}
                            <ul style="margin: 0; padding-left: 1.1rem; font-size: 0.82rem;">
                              {#each convertPreview.samples as samp (samp.record_uid)}
                                <li>
                                  <span>{editCellValue(samp.old_value)}</span>
                                  <span> → </span>
                                  <span>{samp.new_value !== undefined && samp.new_value !== null ? editCellValue(samp.new_value) : editCellValue(samp.old_value)}</span>
                                  <span class="nk-muted"> ({convertSampleStatusLabel(samp.status)})</span>
                                </li>
                              {/each}
                            </ul>
                          {/if}
                          <div class="nk-row" style="gap: 0.4rem;">
                            <button type="button" class="nk-button nk-button-primary nk-tbl-sm-btn" disabled={busy} data-testid={`field-convert-confirm-btn-${field.field_uid}`} onclick={() => void handleConfirmConvertField(field)}>
                              {ft("tables.field.convert_confirm_btn")}
                            </button>
                            <button type="button" class="nk-btn-ghost nk-tbl-sm-btn" disabled={busy} onclick={() => { convertPreview = null; convertPreviewFieldUid = null; }}>
                              {ft("tables.field_cancel_btn")}
                            </button>
                          </div>
                        </div>
                      {/if}
                    </div>
                  {/if}

                  {#if !field.is_primary}
                    <div class="nk-tbl-subbox">
                      <button type="button" class="nk-button nk-button-danger nk-tbl-sm-btn" disabled={busy} data-testid={`field-delete-btn-${field.field_uid}`} onclick={() => void handleStartDeleteField(field)}>
                        {ft("tables.field.delete_btn")}
                      </button>

                      {#if deleteFieldPresentation === "drawer" && pendingDeleteFieldUid === field.field_uid}
                        {@const preview =
                          pendingDeleteField && pendingDeleteField.field_uid === field.field_uid
                            ? pendingDeleteField
                            : null}
                        <div class="nk-tbl-subbox" role="region" aria-label={ft("tables.field.delete_preview_title")} data-testid="field-delete-preview-panel">
                          <div style="font-weight: 600;">{ft("tables.field.delete_preview_title")}</div>
                          {#if !preview}
                            <p class="nk-muted" style="margin: 0;">{t("system.status.loading")}</p>
                            <div class="nk-row" style="gap: 0.4rem;">
                              <button type="button" class="nk-button nk-button-danger nk-tbl-sm-btn" disabled data-testid="field-delete-confirm-btn">
                                {ft("tables.field.delete_confirm_btn")}
                              </button>
                              <button type="button" class="nk-btn-ghost nk-tbl-sm-btn" disabled={busy} data-testid="field-delete-cancel-btn" onclick={cancelDeleteField}>
                                {ft("tables.field_cancel_btn")}
                              </button>
                            </div>
                          {:else}
                            {@const replaceCandidates = getDeleteReplacementCandidates(preview, activeTable.fields)}
                            {@const requiresReplacement = preview.dependencies.length > 0 || preview.can_delete_directly === false}
                            <div data-testid="field-delete-impact-records">
                              {ft("tables.field.delete_impact_records", { count: preview.non_empty_record_count })}
                            </div>
                            <div data-testid="field-delete-impact-deps">
                              {ft("tables.field.delete_impact_deps", { count: preview.dependencies.length })}
                            </div>
                            {#if preview.dependencies.length > 0}
                              <ul style="margin: 0; padding-left: 1.1rem; font-size: 0.82rem; display: flex; flex-direction: column; gap: 0.25rem;" data-testid="field-delete-deps-list">
                                {#each preview.dependencies as dep, depIdx (`${dep.dep_uid ?? depIdx}:${dep.consumer_kind}:${dep.consumer_uid}`)}
                                  <li data-dep-kind={dep.consumer_kind} data-dep-uid={dep.consumer_uid} data-testid={`field-delete-dep-${dep.consumer_kind}-${dep.consumer_uid}`}>
                                    <span class="nk-tbl-dep-chip">{formatDepConsumerKind(dep.consumer_kind)}</span>
                                    <strong>{dep.consumer_name || dep.consumer_label || dep.consumer_uid}</strong>
                                    {#if dep.detail}<span class="nk-muted"> ({dep.detail})</span>{/if}
                                  </li>
                                {/each}
                              </ul>
                            {/if}
                            {#if requiresReplacement && !deleteReplacementFieldUid}
                              <div class="nk-tbl-warn-hint" data-testid="field-delete-replace-hint">
                                {ft("tables.field.delete_replace_required_hint")}
                              </div>
                            {/if}
                            <label class="nk-tbl-field">
                              <span>{ft("tables.field.delete_replace_label")}</span>
                              <select class="nk-input" data-testid="field-delete-replacement-select" bind:value={deleteReplacementFieldUid}>
                                <option value="">{ft("tables.field.delete_replace_none")}</option>
                                {#each replaceCandidates as cand (cand.field_uid)}
                                  <option value={cand.field_uid}>{cand.name}</option>
                                {/each}
                              </select>
                            </label>
                            <div class="nk-row" style="gap: 0.4rem;">
                              <button type="button" class="nk-button nk-button-danger nk-tbl-sm-btn" disabled={busy || (requiresReplacement && !deleteReplacementFieldUid)} data-testid="field-delete-confirm-btn" onclick={() => void handleConfirmDeleteField()}>
                                {requiresReplacement ? ft("tables.field.delete_replace_confirm_btn") : ft("tables.field.delete_confirm_btn")}
                              </button>
                              <button type="button" class="nk-btn-ghost nk-tbl-sm-btn" disabled={busy} data-testid="field-delete-cancel-btn" onclick={cancelDeleteField}>
                                {ft("tables.field_cancel_btn")}
                              </button>
                            </div>
                          {/if}
                        </div>
                      {/if}
                    </div>
                  {/if}
                </div>
              {/if}

              {#if canWrite && managingOptionsFieldUid === field.field_uid && isSelectFieldType(field.field_type)}
                {@const fieldOpts = getFieldOptions(field)}
                <div class="nk-tbl-field-subpanel" data-testid={`field-options-panel-${field.field_uid}`}>
                  <div class="nk-tbl-drawer-sec-title">{ft("tables.options.heading")}</div>
                  {#if fieldOpts.length === 0}
                    <div class="nk-muted" style="font-size: 0.84rem;">{ft("tables.options.empty")}</div>
                  {:else}
                    <div style="display: flex; flex-direction: column; gap: 0.35rem;">
                      {#each fieldOpts as opt (opt.id)}
                        <div class="nk-row" style="justify-content: space-between; flex-wrap: wrap; gap: 0.35rem; padding: 0.3rem 0.5rem; border: 1px solid var(--nk-hairline, var(--nk-border)); border-radius: 6px;" data-testid={`option-row-${opt.id}`}>
                          {#if renamingOptionKey === `${field.field_uid}:${opt.id}`}
                            <div class="nk-row" style="gap: 0.3rem;">
                              <input class="nk-input" style="max-width: 11rem;" type="text" aria-label={ft("tables.options.rename_btn")} data-testid={`rename-option-input-${opt.id}`} bind:value={renameOptionDraft} />
                              <button type="button" class="nk-button nk-button-primary nk-tbl-sm-btn" disabled={busy || !renameOptionDraft.trim()} data-testid={`save-rename-option-${opt.id}`} onclick={() => void saveRenameOption(field.field_uid, opt.id)}>
                                {ft("tables.field_save_btn")}
                              </button>
                              <button type="button" class="nk-btn-ghost nk-tbl-sm-btn" onclick={() => (renamingOptionKey = null)}>
                                {ft("tables.field_cancel_btn")}
                              </button>
                            </div>
                          {:else}
                            <div class="nk-row" style="gap: 0.4rem;">
                              <span aria-hidden="true" style={`display: inline-block; width: 0.65rem; height: 0.65rem; border-radius: 50%; background: ${opt.color || "#1d7f70"};`}></span>
                              <span data-testid={`option-label-${opt.id}`}>{opt.label}</span>
                            </div>
                            <div class="nk-row" style="gap: 0.25rem;">
                              <button type="button" class="nk-btn-ghost nk-tbl-sm-btn" disabled={busy} data-testid={`rename-option-btn-${opt.id}`} onclick={() => startRenameOption(field.field_uid, opt)}>
                                {ft("tables.options.rename_btn")}
                              </button>
                              <button type="button" class="nk-btn-ghost nk-tbl-sm-btn nk-tbl-danger-text" disabled={busy} data-testid={`delete-option-btn-${opt.id}`} onclick={() => void startDeleteOptionImpact(field.field_uid, opt)}>
                                {ft("tables.options.delete_merge_btn")}
                              </button>
                            </div>
                          {/if}
                        </div>
                      {/each}
                    </div>
                  {/if}

                  <div class="nk-row" style="gap: 0.35rem; flex-wrap: wrap;">
                    <input class="nk-input" style="flex: 1;" type="text" aria-label={ft("tables.options.add_placeholder")} placeholder={ft("tables.options.add_placeholder")} data-testid={`add-option-input-${field.field_uid}`} bind:value={newOptionLabel} />
                    <button type="button" class="nk-button nk-tbl-sm-btn" disabled={busy || !newOptionLabel.trim()} data-testid={`add-option-btn-${field.field_uid}`} onclick={() => void handleAddOption(field)}>
                      {ft("tables.options.add_btn")}
                    </button>
                  </div>

                  {#if pendingDeleteOption && pendingDeleteOption.field_uid === field.field_uid}
                    {@const mergeCandidates = fieldOpts.filter((o) => o.id !== pendingDeleteOption!.option_id)}
                    <div class="nk-tbl-subbox" role="region" aria-label={ft("tables.options.delete_merge_btn")} data-testid="option-impact-panel">
                      <div>
                        {ft("tables.options.impact_notice", { count: pendingDeleteOption.affected_record_count })}
                        <span style="margin-left: 0.5rem;">
                          {ft("tables.options.impact_count_label")}:
                          <strong data-testid="option-impact-count">{pendingDeleteOption.affected_record_count}</strong>
                        </span>
                      </div>
                      <label class="nk-tbl-field">
                        <span>{ft("tables.options.merge_into")}</span>
                        <select class="nk-input" data-testid="option-merge-target-select" bind:value={mergeTargetOptionId}>
                          <option value="">{ft("tables.options.merge_clear")}</option>
                          {#each mergeCandidates as target (target.id)}
                            <option value={target.id}>{target.label}</option>
                          {/each}
                        </select>
                      </label>
                      <div class="nk-row" style="gap: 0.4rem;">
                        <button type="button" class="nk-button nk-button-danger nk-tbl-sm-btn" disabled={busy} data-testid="confirm-delete-option-btn" onclick={() => void confirmDeleteOrMergeOption()}>
                          {ft("tables.options.confirm_delete_btn")}
                        </button>
                        <button type="button" class="nk-btn-ghost nk-tbl-sm-btn" disabled={busy} data-testid="cancel-delete-option-btn" onclick={() => { pendingDeleteOption = null; mergeTargetOptionId = ""; }}>
                          {ft("tables.field_cancel_btn")}
                        </button>
                      </div>
                    </div>
                  {/if}
                </div>
              {/if}
            </li>
          {/each}
        </ul>
      </div>
    </SlideDrawer>
  {/if}

  <!-- SLIDE-OVER DRAWER 2: New / Edit Record Form -->
  {#if activeTable}
    <SlideDrawer
      open={Boolean(creatingRecord || editingRecordUid)}
      title={creatingRecord ? ft("tables.record_modal_title_new") : ft("tables.record_modal_title_edit")}
      subtitle={activeTable.name}
      width="30rem"
      testid="record-editor-drawer"
      closeLabel={ft("tables.close_btn")}
      onClose={cancelRecordEditor}
    >
      <form class="nk-tbl-record-form" onsubmit={saveRecordEditor} data-testid="record-editor-form">
        {#each activeTable.fields as field (field.field_uid)}
          {#if editingRecordUid && editingRedactedFields[field.field_uid]}
            <label class="nk-tbl-field">
              <span>{field.name}</span>
              <input class="nk-input" type="text" disabled readonly data-testid={`record-redacted-${field.field_uid}`} value={ft("tables.sensitive.redacted")} />
            </label>
          {:else if isSystemReadonlyField(field.field_type) || field.field_type === "relation" || isDerivedField(field.field_type)}
            <label class="nk-tbl-field">
              <span>{field.name}</span>
              <input
                class="nk-input"
                type="text"
                disabled
                readonly
                placeholder={field.field_type === "relation"
                  ? ft("tables.relation.detail_hint")
                  : field.field_type === "formula"
                    ? ft("tables.formula.readonly_hint")
                    : isDerivedField(field.field_type)
                      ? ft("tables.derived.readonly_hint")
                      : ft("tables.field.system_readonly")}
                data-testid={`record-readonly-${field.field_uid}`}
                value={field.field_type === "relation" ? "" : (recordDraft[field.field_uid] ?? "")}
              />
            </label>
          {:else if isReferenceField(field.field_type)}
            <label class="nk-tbl-field">
              <span>{field.name}{#if field.is_required}<span class="nk-tbl-req-mark" aria-hidden="true">*</span>{/if}</span>
              <select class="nk-input" aria-required={field.is_required ? "true" : undefined} data-testid={`record-input-${field.field_uid}`} bind:value={recordDraft[field.field_uid]}>
                <option value="">{ft("tables.ref.none")}</option>
                {#each refCandidatesByKind[field.field_type] ?? [] as cand (cand.uid)}
                  <option value={cand.uid}>{cand.label}</option>
                {/each}
              </select>
            </label>
          {:else if field.field_type === "currency"}
            <div class="nk-tbl-field">
              <span>{field.name}{#if field.is_required}<span class="nk-tbl-req-mark" aria-hidden="true">*</span>{/if}</span>
              <div class="nk-row" style="gap: 0.35rem;">
                <input class="nk-input" style="flex: 1; min-width: 0;" type="text" aria-required={field.is_required ? "true" : undefined} aria-label={`${field.name} ${ft("tables.currency.amount_label")}`} data-testid={`record-input-${field.field_uid}-amount`} bind:value={recordDraft[field.field_uid]} />
                <select class="nk-input" style="max-width: 5.5rem;" aria-label={`${field.name} ${ft("tables.currency.code_label")}`} data-testid={`record-input-${field.field_uid}-currency`} bind:value={recordCurrencyDraft[field.field_uid]}>
                  {#each CURRENCY_CODES as code (code)}
                    <option value={code}>{code}</option>
                  {/each}
                </select>
              </div>
            </div>
          {:else if field.field_type === "date"}
            <label class="nk-tbl-field">
              <span>{field.name}{#if field.is_required}<span class="nk-tbl-req-mark" aria-hidden="true">*</span>{/if}</span>
              <input class="nk-input" type="date" aria-required={field.is_required ? "true" : undefined} data-testid={`record-input-${field.field_uid}`} bind:value={recordDraft[field.field_uid]} />
            </label>
          {:else if field.field_type === "datetime"}
            <label class="nk-tbl-field">
              <span>{field.name}{#if field.is_required}<span class="nk-tbl-req-mark" aria-hidden="true">*</span>{/if}</span>
              <input class="nk-input" type="text" aria-required={field.is_required ? "true" : undefined} placeholder={ft("tables.datetime.placeholder")} data-testid={`record-input-${field.field_uid}`} bind:value={recordDraft[field.field_uid]} />
            </label>
          {:else if field.field_type === "duration"}
            <label class="nk-tbl-field">
              <span>{field.name}{#if field.is_required}<span class="nk-tbl-req-mark" aria-hidden="true">*</span>{/if}</span>
              <input class="nk-input" type="text" aria-required={field.is_required ? "true" : undefined} placeholder={ft("tables.duration.placeholder")} data-testid={`record-input-${field.field_uid}`} bind:value={recordDraft[field.field_uid]} />
            </label>
          {:else if field.field_type === "checkbox"}
            <label class="nk-row" style="gap: 0.45rem; padding: 0.3rem 0;">
              <input type="checkbox" data-testid={`record-input-${field.field_uid}`} bind:checked={recordBoolDraft[field.field_uid]} />
              <span>{field.name}{#if field.is_required}<span class="nk-tbl-req-mark" aria-hidden="true">*</span>{/if}</span>
            </label>
          {:else if field.field_type === "status" || field.field_type === "single_select"}
            <label class="nk-tbl-field">
              <span>{field.name}{#if field.is_required}<span class="nk-tbl-req-mark" aria-hidden="true">*</span>{/if}</span>
              <select class="nk-input" aria-required={field.is_required ? "true" : undefined} data-testid={`record-input-${field.field_uid}`} bind:value={recordDraft[field.field_uid]}>
                <option value="">{ft("tables.select.none")}</option>
                {#each getFieldOptions(field) as opt (opt.id)}
                  <option value={opt.id}>{opt.label}</option>
                {/each}
              </select>
            </label>
          {:else if field.field_type === "multi_select"}
            <fieldset class="nk-tbl-fieldset">
              <legend>{field.name}{#if field.is_required}<span class="nk-tbl-req-mark" aria-hidden="true">*</span>{/if}</legend>
              <div class="nk-row" style="flex-wrap: wrap; gap: 0.55rem;">
                {#each getFieldOptions(field) as opt (opt.id)}
                  <label class="nk-row" style="gap: 0.25rem;">
                    <input
                      type="checkbox"
                      data-testid={`record-multi-${field.field_uid}-${opt.id}`}
                      checked={(recordMultiDraft[field.field_uid] ?? []).includes(opt.id)}
                      onchange={(e) => toggleMultiSelectOption(field.field_uid, opt.id, e.currentTarget.checked)}
                    />
                    <span>{opt.label}</span>
                  </label>
                {/each}
              </div>
            </fieldset>
          {:else}
            <label class="nk-tbl-field">
              <span>{field.name}{#if field.is_required}<span class="nk-tbl-req-mark" aria-hidden="true">*</span>{/if}</span>
              <input class="nk-input" type="text" aria-required={field.is_required ? "true" : undefined} data-testid={`record-input-${field.field_uid}`} bind:value={recordDraft[field.field_uid]} />
            </label>
          {/if}
        {/each}

        <div class="nk-tbl-drawer-foot">
          {#if editingRecordUid && canWrite}
            <button
              type="button"
              class="nk-button nk-button-danger nk-tbl-drawer-foot-danger"
              disabled={busy}
              data-testid="record-editor-delete-btn"
              onclick={() => {
                if (editingRecordUid) void handleDeleteRecord(editingRecordUid);
              }}
            >
              {ft("tables.detail.delete_btn")}
            </button>
          {/if}
          <button type="button" class="nk-btn-ghost" data-testid="cancel-record-btn" onclick={cancelRecordEditor}>
            {ft("tables.field_cancel_btn")}
          </button>
          <button type="submit" class="nk-button nk-button-primary" disabled={busy} data-testid="save-record-btn">
            {ft("tables.record_save_btn")}
          </button>
        </div>
      </form>
    </SlideDrawer>
  {/if}

  <!-- SLIDE-OVER DRAWER 3: Schema Edit Lock (on-demand via "⋯" menu or lock pill) -->
  {#if activeTable && canWrite}
    <SlideDrawer
      bind:open={lockDrawerOpen}
      title={ft("tables.lock_status_title")}
      subtitle={`${activeTable.name} · ${ft("tables.schema_version", { version: activeTable.schema_version })}`}
      width="24rem"
      testid="schema-lease-bar"
      closeLabel={ft("tables.close_btn")}
    >
      <div class="nk-tbl-drawer-stack">
        {#if schemaLeaseToken && schemaLeaseTableUid === activeTable.table_uid}
          <p class="nk-muted" style="margin: 0;" data-testid="schema-lease-self-badge">
            {ft("tables.lease.schema_held_self")}
          </p>
          <button type="button" class="nk-button" disabled={busy} data-testid="release-schema-lease-btn" onclick={() => void releaseSchemaLease()}>
            {ft("tables.lease.schema_release_btn")}
          </button>
        {:else if schemaLeaseSnapshot && schemaLeaseSnapshot.holder_uid !== userUid}
          <p class="nk-muted" style="margin: 0;" data-testid="schema-lease-other-badge">
            {ft("tables.lease.schema_held_other", { holder: schemaLeaseSnapshot.holder_uid })}
          </p>
          {#if isProjectAdmin}
            <label class="nk-tbl-field">
              <span>{ft("tables.lease.takeover_reason_placeholder")}</span>
              <input class="nk-input" type="text" placeholder={ft("tables.lease.takeover_reason_placeholder")} data-testid="schema-takeover-reason-input" bind:value={takeoverReason} />
            </label>
            <button type="button" class="nk-button nk-button-danger" disabled={busy} data-testid="takeover-schema-lease-btn" onclick={() => void handleTakeoverSchemaLease()}>
              {ft("tables.lease.takeover_btn")}
            </button>
          {/if}
        {:else}
          <button type="button" class="nk-button nk-button-primary" disabled={busy} data-testid="acquire-schema-lease-btn" onclick={() => void acquireSchemaLease()}>
            {ft("tables.lease.schema_lock_btn")}
          </button>
        {/if}
      </div>
    </SlideDrawer>
  {/if}

  {#if activeTable && canWrite && formulaEditorField && FormulaEditorModalComp}
    <FormulaEditorModalComp
      open={true}
      {ft}
      {locale}
      {projectUid}
      tableUid={activeTable.table_uid}
      field={formulaEditorField}
      fields={activeTable.fields}
      onSaved={handleFormulaSaved}
      onClose={closeFormulaEditor}
    />
  {/if}

  {#if activeTable && canWrite && batchModalOpen && BatchUpdateModalComp}
    <BatchUpdateModalComp
      {ft}
      open={batchModalOpen}
      {projectUid}
      tableUid={activeTable.table_uid}
      fields={activeTable.fields}
      {currentPageRecordUids}
      selectedRecordUids={selectedGridRecordUids}
      {activeViewUid}
      {activeFilter}
      totalMatched={queryTotalMatched}
      onClose={closeBatchUpdateModal}
      onCompleted={handleBatchJobCompleted}
    />
  {/if}

  {#if activeTable && canWrite && deleteFieldPresentation === "modal" && pendingDeleteFieldUid && !fieldsDrawerOpen}
    {@const targetUid = pendingDeleteFieldUid}
    {@const preview =
      pendingDeleteField && pendingDeleteField.field_uid === targetUid ? pendingDeleteField : null}
    {@const deleteTargetField = activeTable.fields.find((f) => f.field_uid === targetUid) ?? null}
    {@const deleteTargetName = deleteTargetField?.name || preview?.field_name || targetUid}
    {@const replaceCandidates = preview
      ? getDeleteReplacementCandidates(preview, activeTable.fields)
      : []}
    {@const requiresReplacement = preview
      ? preview.dependencies.length > 0 || preview.can_delete_directly === false
      : false}
    <div
      class="nk-tbl-modal-backdrop liquid-glass-scrim"
      role="presentation"
      onclick={(ev) => {
        if (ev.target === ev.currentTarget && !busy) cancelDeleteField();
      }}
    >
      <div
        class="nk-tbl-modal liquid-glass liquid-glass--modal"
        use:liquidGlass
        role="dialog"
        aria-modal="true"
        aria-label={ft("tables.field.delete_preview_title")}
        data-testid="field-delete-preview-panel"
      >
        <header class="nk-tbl-modal-head">
          <div class="nk-tbl-modal-titles">
            <h2 class="nk-tbl-modal-title">{ft("tables.field.delete_preview_title")}</h2>
            {#if deleteTargetName}
              <p class="nk-tbl-modal-subtitle" data-testid="field-delete-target-name">{deleteTargetName}</p>
            {/if}
          </div>
          <button
            type="button"
            class="nk-icon-btn nk-icon-btn--sm"
            disabled={busy}
            aria-label={ft("tables.close_btn")}
            title={ft("tables.close_btn")}
            onclick={cancelDeleteField}
          >
            <Icon name="close" size={16} />
          </button>
        </header>

        <div class="nk-tbl-modal-body">
          {#if !preview}
            <p class="nk-muted" style="margin: 0;">{t("system.status.loading")}</p>
          {:else}
            <div data-testid="field-delete-impact-records">
              {ft("tables.field.delete_impact_records", { count: preview.non_empty_record_count })}
            </div>
            <div data-testid="field-delete-impact-deps">
              {ft("tables.field.delete_impact_deps", { count: preview.dependencies.length })}
            </div>
            {#if preview.dependencies.length > 0}
              <ul class="nk-tbl-modal-deps" data-testid="field-delete-deps-list">
                {#each preview.dependencies as dep, depIdx (`${dep.dep_uid ?? depIdx}:${dep.consumer_kind}:${dep.consumer_uid}`)}
                  <li
                    data-dep-kind={dep.consumer_kind}
                    data-dep-uid={dep.consumer_uid}
                    data-testid={`field-delete-dep-${dep.consumer_kind}-${dep.consumer_uid}`}
                  >
                    <span class="nk-tbl-dep-chip">{formatDepConsumerKind(dep.consumer_kind)}</span>
                    <strong>{dep.consumer_name || dep.consumer_label || dep.consumer_uid}</strong>
                    {#if dep.detail}<span class="nk-muted"> ({dep.detail})</span>{/if}
                  </li>
                {/each}
              </ul>
            {/if}
            {#if requiresReplacement && !deleteReplacementFieldUid}
              <div class="nk-tbl-warn-hint" data-testid="field-delete-replace-hint">
                {ft("tables.field.delete_replace_required_hint")}
              </div>
            {/if}
            <label class="nk-tbl-field">
              <span>{ft("tables.field.delete_replace_label")}</span>
              <select
                class="nk-input"
                data-testid="field-delete-replacement-select"
                bind:value={deleteReplacementFieldUid}
              >
                <option value="">{ft("tables.field.delete_replace_none")}</option>
                {#each replaceCandidates as cand (cand.field_uid)}
                  <option value={cand.field_uid}>{cand.name}</option>
                {/each}
              </select>
            </label>
          {/if}
        </div>

        <footer class="nk-tbl-modal-foot">
          <button
            type="button"
            class="nk-btn-ghost nk-tbl-sm-btn"
            disabled={busy}
            data-testid="field-delete-cancel-btn"
            onclick={cancelDeleteField}
          >
            {ft("tables.field_cancel_btn")}
          </button>
          <button
            type="button"
            class="nk-button nk-button-danger nk-tbl-sm-btn"
            disabled={busy || !preview || (requiresReplacement && !deleteReplacementFieldUid)}
            data-testid="field-delete-confirm-btn"
            onclick={() => void handleConfirmDeleteField()}
          >
            {requiresReplacement
              ? ft("tables.field.delete_replace_confirm_btn")
              : ft("tables.field.delete_confirm_btn")}
          </button>
        </footer>
      </div>
    </div>
  {/if}

  {#if canWrite && tabCtxMenu}
    <div
      bind:this={tabCtxMenuEl}
      class="nk-tbl-tab-ctx-menu liquid-glass-menu nk-popover-card"
      style={`left: ${tabCtxMenu.left}px; top: ${tabCtxMenu.top}px;`}
      role="menu"
      tabindex={-1}
      aria-label={ft("tables.tab_ctx_menu_label")}
      data-testid="resource-tab-context-menu"
      oncontextmenu={(ev) => ev.preventDefault()}
    >
      <button
        type="button"
        role="menuitem"
        class="nk-tbl-tab-ctx-item"
        disabled={busy}
        data-testid="tab-ctx-rename-btn"
        onclick={() => {
          const ctx = tabCtxMenu;
          closeTabCtxMenu();
          if (!ctx) return;
          if (ctx.kind === "table") {
            startRenameTable(ctx.item);
          } else {
            startRenameWorkbook(ctx.item);
          }
        }}
      >
        <Icon name="edit" size={14} />
        <span>{tabCtxMenu.kind === "table" ? ft("tables.rename_btn") : t("workbooks.rename_btn")}</span>
      </button>

      {#if tabCtxMenu.kind === "table"}
        <button
          type="button"
          role="menuitem"
          class="nk-tbl-tab-ctx-item"
          disabled={busy}
          data-testid="tab-ctx-duplicate-btn"
          onclick={() => {
            const ctx = tabCtxMenu;
            closeTabCtxMenu();
            if (ctx?.kind === "table") {
              void handleDuplicateStructure(ctx.item);
            }
          }}
        >
          <Icon name="copy" size={14} />
          <span>{ft("tables.duplicate_btn")}</span>
        </button>
      {/if}

      <div class="nk-tbl-tab-ctx-sep" role="separator"></div>

      <button
        type="button"
        role="menuitem"
        class="nk-tbl-tab-ctx-item is-danger"
        disabled={busy}
        data-testid="tab-ctx-delete-btn"
        onclick={() => {
          const ctx = tabCtxMenu;
          closeTabCtxMenu();
          if (!ctx) return;
          if (ctx.kind === "table") {
            const isActive = activeTable?.table_uid === ctx.item.table_uid;
            openDeleteResourceModal({
              kind: "table",
              uid: ctx.item.table_uid,
              name: isActive && activeTable ? activeTable.name : ctx.item.name,
              recordCount: isActive && activeTable ? activeTable.record_count : ctx.item.record_count,
              fieldCount: isActive && activeTable ? activeTable.fields.length : ctx.item.field_count,
            });
          } else {
            openDeleteResourceModal({
              kind: "workbook",
              uid: ctx.item.workbook_uid,
              name: ctx.item.name,
              sheetCount: ctx.item.sheet_count,
              cellCount: ctx.item.non_empty_cells,
            });
          }
        }}
      >
        <Icon name="trash" size={14} />
        <span>
          {tabCtxMenu.kind === "table"
            ? ft("tables.delete_table_btn")
            : ft("tables.workbook.delete_btn")}
        </span>
      </button>
    </div>
  {/if}

  {#if canWrite && pendingDeleteResource}
    {@const target = pendingDeleteResource}
    {@const modalTitle =
      target.kind === "table"
        ? ft("tables.delete_table_title")
        : ft("tables.workbook.delete_title")}
    {@const modalDesc =
      target.kind === "table"
        ? ft("tables.delete_table_desc", {
            name: target.name,
            records: target.recordCount,
            fields: target.fieldCount,
          })
        : ft("tables.workbook.delete_desc", {
            name: target.name,
            sheets: target.sheetCount,
            cells: target.cellCount,
          })}
    <div
      class="nk-tbl-modal-backdrop liquid-glass-scrim"
      role="presentation"
      onclick={(ev) => {
        if (ev.target === ev.currentTarget && !busy) closeDeleteResourceModal();
      }}
    >
      <div
        class="nk-tbl-modal liquid-glass liquid-glass--modal"
        use:liquidGlass
        role="dialog"
        aria-modal="true"
        aria-label={modalTitle}
        data-testid="resource-delete-confirm-modal"
      >
        <header class="nk-tbl-modal-head">
          <div class="nk-tbl-modal-titles">
            <h2 class="nk-tbl-modal-title">{modalTitle}</h2>
            <p class="nk-tbl-modal-subtitle" data-testid="resource-delete-target-name">
              {target.name}
            </p>
          </div>
          <button
            type="button"
            class="nk-icon-btn nk-icon-btn--sm"
            disabled={busy}
            aria-label={ft("tables.close_btn")}
            title={ft("tables.close_btn")}
            onclick={closeDeleteResourceModal}
          >
            <Icon name="close" size={16} />
          </button>
        </header>

        <div class="nk-tbl-modal-body">
          <p class="nk-tbl-delete-desc">{modalDesc}</p>
          <div class="nk-tbl-recycle-hint" data-testid="resource-delete-recycle-hint">
            <Icon name="info" size={15} />
            <span>{ft("tables.delete_recycle_hint")}</span>
          </div>
          {#if errorMsg}
            <p class="nk-tbl-danger-text" style="margin: 0;">{errorMsg}</p>
          {/if}
        </div>

        <footer class="nk-tbl-modal-foot">
          <button
            type="button"
            class="nk-btn-ghost nk-tbl-sm-btn"
            disabled={busy}
            data-testid="resource-delete-cancel-btn"
            onclick={closeDeleteResourceModal}
          >
            {ft("tables.field_cancel_btn")}
          </button>
          <button
            type="button"
            class="nk-button nk-button-danger nk-tbl-sm-btn"
            disabled={busy}
            data-testid="resource-delete-confirm-btn"
            onclick={() => void handleConfirmDeleteResource()}
          >
            {ft("tables.delete_confirm_btn")}
          </button>
        </footer>
      </div>
    </div>
  {/if}

  {#if detailRecordUid && RecordDetailDrawerComp}
    <RecordDetailDrawerComp
      {ft}
      {locale}
      {projectUid}
      tableUid={detailTableUid ?? activeTable?.table_uid ?? ""}
      recordUid={detailRecordUid}
      tableSchemaVersion={activeTable?.schema_version ?? 1}
      {canWrite}
      leaseToken={detailRecordUid && editingRecordUid === detailRecordUid ? editingRecordLeaseToken : null}
      returnLabel={returnPath
        ? returnKind === "task"
          ? ft("tables.detail.back_to_task")
          : ft("tables.detail.back_to_origin")
        : null}
      onReturn={returnPath ? onReturnToOrigin ?? null : null}
      onClose={closeRecordDetail}
      onRecordUpdated={handleDetailRecordUpdated}
      onRecordDeleted={handleDetailRecordDeleted}
      onRelationsUpdated={handleDetailRelationsUpdated}
      onOpenTask={handleDrawerOpenTask}
    />
  {/if}
</section>
{/if}

<style>
  .nk-tbl-workspace {
    display: flex;
    flex-direction: column;
    min-height: calc(100dvh - 196px);
    padding: 0;
    overflow: visible;
  }

  .nk-tbl-loading-sheet {
    padding: 2rem;
  }

  .nk-tbl-topbar {
    position: relative;
    z-index: 30;
    padding: 0.45rem 0.85rem;
    min-height: 46px;
    border-bottom: 1px solid var(--nk-hairline, var(--nk-border));
    gap: 0.5rem;
  }

  .nk-tbl-workspace.is-grid-fullscreen {
    backdrop-filter: none !important;
    -webkit-backdrop-filter: none !important;
    filter: none !important;
    transform: none !important;
    z-index: 120;
  }

  .nk-tbl-workspace.is-grid-fullscreen .nk-tbl-topbar,
  .nk-tbl-workspace.is-grid-fullscreen .nk-tbl-viewbar {
    z-index: 0;
  }

  .nk-tbl-switcher-wrap {
    flex: 1 1 auto;
    min-width: 0;
    display: flex;
    align-items: center;
    gap: 0.4rem;
    flex-wrap: nowrap;
  }

  .nk-tbl-type-pills {
    flex-shrink: 0;
  }

  .nk-tbl-tabs-rail {
    display: flex;
    align-items: center;
    gap: 0.2rem;
    overflow-x: auto;
    min-width: 0;
    scrollbar-width: none;
  }

  .nk-tbl-tabs-rail::-webkit-scrollbar {
    display: none;
  }

  .nk-tbl-wb-inline {
    display: inline-flex;
    align-items: center;
    gap: 0.2rem;
  }

  .nk-tbl-sheet-tab-group {
    display: inline-flex;
    align-items: center;
    flex-shrink: 0;
    border-radius: 7px;
  }

  .nk-tbl-sheet-tab-group.has-edit {
    padding: 0;
    gap: 0;
    background: var(--nk-accent-soft);
    border-radius: 7px;
    border: 1px solid transparent;
  }

  .nk-tbl-sheet-tab {
    font: inherit;
    display: inline-flex;
    align-items: center;
    gap: 0.35rem;
    padding: 0.3rem 0.65rem;
    border: 1px solid transparent;
    border-radius: 7px;
    background: transparent;
    color: var(--nk-text-muted);
    font-size: 0.85rem;
    font-weight: 500;
    cursor: pointer;
    white-space: nowrap;
    flex-shrink: 0;
    transition: background 120ms ease, color 120ms ease;
  }

  .nk-tbl-sheet-tab:hover {
    background: var(--nk-surface-hover);
    color: var(--nk-text);
  }

  .nk-tbl-sheet-tab.is-active {
    background: var(--nk-accent-soft);
    color: var(--nk-accent);
    font-weight: 600;
  }

  .nk-tbl-sheet-tab-group.has-edit .nk-tbl-sheet-tab.is-active {
    background: transparent;
    border-color: transparent;
    box-shadow: none;
    padding-right: 0.35rem;
    border-top-right-radius: 0;
    border-bottom-right-radius: 0;
  }

  .nk-tbl-tab-edit-btn {
    font: inherit;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    padding: 0.3rem 0.45rem 0.3rem 0.25rem;
    border: 1px solid transparent;
    border-top-right-radius: 7px;
    border-bottom-right-radius: 7px;
    background: transparent;
    color: var(--nk-accent);
    cursor: pointer;
    opacity: 0.82;
    transition: opacity 120ms ease, background 120ms ease;
  }

  .nk-tbl-tab-edit-btn:hover:not(:disabled),
  .nk-tbl-tab-edit-btn:focus-visible:not(:disabled) {
    opacity: 1;
    background: color-mix(in srgb, var(--nk-accent) 14%, transparent);
  }

  .nk-tbl-tab-edit-btn:disabled {
    opacity: 0.45;
    cursor: not-allowed;
  }

  .nk-tbl-rename-inline {
    display: inline-flex;
    align-items: center;
    gap: 0.3rem;
    padding: 0.16rem 0.35rem 0.16rem 0.5rem;
    border: 1px solid color-mix(in srgb, var(--nk-accent) 45%, var(--nk-border));
    border-radius: 8px;
    background: var(--nk-surface);
    color: var(--nk-accent);
    flex-shrink: 0;
  }

  .nk-tbl-rename-input {
    width: 10.5rem;
    min-width: 7rem;
    padding: 0.2rem 0.45rem;
    font-size: 0.84rem;
    line-height: 1.3;
  }

  .nk-tbl-sheet-tab-name {
    max-width: 11rem;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .nk-tbl-sheet-tab-count {
    font-size: 0.74rem;
    opacity: 0.72;
    font-variant-numeric: tabular-nums;
  }

  .nk-tbl-new-trigger {
    flex-shrink: 0;
    padding: 0.28rem 0.55rem;
    font-size: 0.82rem;
    gap: 0.25rem;
  }

  .nk-tbl-topbar-actions {
    flex-shrink: 0;
    gap: 0.35rem;
  }

  .nk-tbl-primary-cta {
    padding: 0.34rem 0.75rem;
    font-size: 0.83rem;
    display: inline-flex;
    align-items: center;
    gap: 0.3rem;
  }

  .nk-tbl-lock-chip {
    cursor: pointer;
    border: none;
    display: inline-flex;
    align-items: center;
    gap: 0.25rem;
  }

  .nk-tbl-viewbar {
    position: relative;
    z-index: 20;
    padding: 0.35rem 0.95rem;
    min-height: 40px;
    border-bottom: 1px solid var(--nk-hairline, var(--nk-border));
    background: transparent;
    gap: 0.5rem;
  }

  .nk-tbl-viewbar-left,
  .nk-tbl-viewbar-right {
    display: flex;
    align-items: center;
    gap: 0.35rem;
    flex-wrap: wrap;
  }

  .nk-tbl-view-trigger {
    padding: 0.28rem 0.62rem;
    font-size: 0.83rem;
    font-weight: 550;
    gap: 0.35rem;
    border: 1px solid var(--nk-hairline, var(--nk-border));
    border-radius: 999px;
    background: var(--nk-surface-subtle);
  }

  .nk-tbl-view-pop {
    display: flex;
    flex-direction: column;
    gap: 0.65rem;
  }

  .nk-tbl-view-pop-pills {
    width: 100%;
    justify-content: space-between;
  }

  .nk-tbl-tool-item-meta {
    margin-left: auto;
  }

  .nk-tbl-sub-btn {
    padding: 0.28rem 0.55rem;
    font-size: 0.82rem;
    gap: 0.3rem;
  }

  .nk-tbl-mini-count {
    font-size: 0.72rem;
    padding: 0 0.36rem;
    border-radius: 999px;
    background: var(--nk-surface-subtle);
    color: var(--nk-text-muted);
    font-variant-numeric: tabular-nums;
  }

  .nk-tbl-create-pop,
  .nk-tbl-tools-pop {
    display: flex;
    flex-direction: column;
    gap: 0.65rem;
  }

  .nk-tbl-create-form {
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
  }

  .nk-tbl-pop-divider {
    height: 1px;
    background: var(--nk-hairline, var(--nk-border));
    margin: 0.1rem 0;
  }

  .nk-tbl-ai-create-btn {
    width: 100%;
    justify-content: flex-start;
    gap: 0.45rem;
    padding: 0.42rem 0.55rem;
    font-size: 0.84rem;
    color: var(--nk-accent);
  }

  .nk-tbl-tools-row {
    display: flex;
    align-items: center;
    gap: 0.3rem;
    flex-wrap: wrap;
  }

  .nk-tbl-tool-chip {
    padding: 0.25rem 0.5rem;
    font-size: 0.8rem;
    gap: 0.25rem;
  }

  .nk-tbl-tools-list {
    display: flex;
    flex-direction: column;
    gap: 0.1rem;
  }

  .nk-tbl-tool-item {
    font: inherit;
    width: 100%;
    display: flex;
    align-items: center;
    gap: 0.5rem;
    padding: 0.42rem 0.55rem;
    border: none;
    border-radius: 6px;
    background: transparent;
    color: var(--nk-text);
    font-size: 0.84rem;
    text-align: left;
    cursor: pointer;
  }

  .nk-tbl-tool-item:hover {
    background: var(--nk-surface-hover);
  }

  .nk-tbl-tool-item.is-active {
    background: var(--nk-accent-soft);
    color: var(--nk-accent);
    font-weight: 550;
  }

  .nk-tbl-tool-field {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.5rem;
    font-size: 0.82rem;
    color: var(--nk-text-muted);
  }

  .nk-tbl-tool-select {
    width: auto;
    max-width: 9.5rem;
    padding: 0.24rem 0.45rem;
    font-size: 0.8rem;
  }

  .nk-tbl-banner {
    margin: 0;
    border-radius: 0;
    border-left: none;
    border-right: none;
    border-top: none;
    padding: 0.45rem 0.85rem;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.5rem;
    font-size: 0.85rem;
  }

  .nk-tbl-export-banner {
    padding: 0.55rem 0.95rem;
    border-bottom: 1px solid var(--nk-hairline, var(--nk-border));
    background: var(--nk-surface-subtle);
    font-size: 0.84rem;
  }

  .nk-tbl-ai-dock {
    padding: 0.65rem 0.95rem;
    border-bottom: 1px solid var(--nk-hairline, var(--nk-border));
    background: var(--nk-surface-subtle);
  }

  .nk-tbl-stage {
    position: relative;
    flex: 1 1 auto;
    display: flex;
    flex-direction: column;
    min-height: 0;
    min-width: 0;
    background: transparent;
  }

  .nk-tbl-center-state {
    flex: 1 1 auto;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 3rem 1.5rem;
  }

  .nk-tbl-view-pad {
    padding: 0.95rem;
    flex: 1 1 auto;
    min-height: 0;
  }

  .nk-tbl-group-summary {
    padding: 0.6rem 0.95rem;
    border-bottom: 1px solid var(--nk-hairline, var(--nk-border));
    background: var(--nk-surface-subtle);
  }

  .nk-tbl-bucket {
    padding: 0.45rem 0.65rem;
    border: 1px solid var(--nk-hairline, var(--nk-border));
    border-radius: 10px;
    background: var(--nk-surface-subtle);
  }

  .nk-tbl-bucket--nested {
    margin-left: 1rem;
    border-left: 3px solid var(--nk-accent);
  }

  .nk-tbl-classic-wrap {
    overflow-x: auto;
    flex: 1 1 auto;
  }

  .nk-tbl-classic {
    width: 100%;
    border-collapse: collapse;
    font-size: 0.875rem;
  }

  .nk-tbl-classic th {
    text-align: left;
    padding: 0.5rem 0.75rem;
    background: var(--nk-surface-subtle);
    color: var(--nk-text-muted);
    font-weight: 600;
    font-size: 0.8rem;
    border-bottom: 1px solid var(--nk-hairline, var(--nk-border));
    white-space: nowrap;
  }

  .nk-tbl-classic td {
    padding: 0.55rem 0.75rem;
    border-bottom: 1px solid var(--nk-hairline, var(--nk-border));
  }

  .nk-tbl-classic tbody tr:hover {
    background: var(--nk-surface-hover);
  }

  .nk-tbl-currency-strip {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.6rem;
    padding: 0.42rem 0.95rem;
    border-top: 1px solid var(--nk-hairline, var(--nk-border));
    background: var(--nk-surface-subtle);
    font-size: 0.8rem;
    font-variant-numeric: tabular-nums;
  }

  .nk-tbl-drawer-stack {
    display: flex;
    flex-direction: column;
    gap: 0.85rem;
  }

  .nk-tbl-drawer-card {
    padding: 0.75rem;
    border: 1px solid var(--nk-hairline, var(--nk-border));
    border-radius: 12px;
    background: var(--nk-surface-subtle);
  }

  .nk-tbl-drawer-sec-title {
    font-size: 0.84rem;
    font-weight: 650;
    margin-bottom: 0.45rem;
    color: var(--nk-text);
  }

  .nk-tbl-add-field-grid {
    display: grid;
    grid-template-columns: 1fr auto auto;
    gap: 0.4rem;
    align-items: center;
  }

  .nk-tbl-full-span {
    grid-column: 1 / -1;
  }

  .nk-tbl-form-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(12rem, 1fr));
    gap: 0.55rem;
  }

  .nk-tbl-field {
    display: flex;
    flex-direction: column;
    gap: 0.25rem;
    font-size: 0.82rem;
    color: var(--nk-text-muted);
  }

  .nk-tbl-field-list {
    list-style: none;
    padding: 0;
    margin: 0;
    display: flex;
    flex-direction: column;
    gap: 0.45rem;
  }

  .nk-tbl-field-item {
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
    padding: 0.6rem 0.7rem;
    border: 1px solid var(--nk-hairline, var(--nk-border));
    border-radius: 12px;
    background: var(--nk-surface-subtle);
  }

  .nk-tbl-field-item-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.45rem;
    flex-wrap: wrap;
  }

  .nk-tbl-field-name {
    font-size: 0.88rem;
  }

  .nk-tbl-field-subpanel {
    padding-top: 0.55rem;
    border-top: 1px dashed var(--nk-hairline, var(--nk-border));
    display: flex;
    flex-direction: column;
    gap: 0.55rem;
  }

  .nk-tbl-subbox {
    padding: 0.55rem 0.65rem;
    border: 1px solid var(--nk-hairline, var(--nk-border));
    border-radius: 10px;
    background: transparent;
    display: flex;
    flex-direction: column;
    gap: 0.45rem;
  }

  .nk-tbl-record-form {
    display: flex;
    flex-direction: column;
    gap: 0.75rem;
  }

  .nk-tbl-fieldset {
    border: 1px solid var(--nk-hairline, var(--nk-border));
    border-radius: 8px;
    padding: 0.45rem 0.65rem;
    margin: 0;
  }

  .nk-tbl-fieldset legend {
    font-size: 0.82rem;
    color: var(--nk-text-muted);
    padding: 0 0.25rem;
  }

  .nk-tbl-drawer-foot {
    display: flex;
    justify-content: flex-end;
    align-items: center;
    gap: 0.45rem;
    padding-top: 0.75rem;
    border-top: 1px solid var(--nk-hairline, var(--nk-border));
    margin-top: 0.25rem;
  }

  .nk-tbl-drawer-foot-danger {
    margin-right: auto;
  }

  .nk-tbl-modal-backdrop {
    position: fixed;
    inset: 0;
    display: grid;
    place-items: center;
    z-index: 135;
    padding: var(--nk-space-md, 1rem);
  }

  .nk-tbl-modal {
    width: min(30rem, 100%);
    max-height: 85vh;
    overflow-y: auto;
    color: var(--nk-text);
    border-radius: var(--nk-radius-xl, 22px);
    padding: 1.15rem 1.25rem;
    display: flex;
    flex-direction: column;
    gap: 0.85rem;
  }

  .nk-tbl-modal-head {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 0.65rem;
    padding-bottom: 0.6rem;
    border-bottom: 1px solid var(--nk-hairline, var(--nk-border));
  }

  .nk-tbl-modal-titles {
    display: flex;
    flex-direction: column;
    gap: 0.2rem;
    min-width: 0;
  }

  .nk-tbl-modal-title {
    margin: 0;
    font-size: 1rem;
    font-weight: 650;
    color: var(--nk-text);
  }

  .nk-tbl-modal-subtitle {
    margin: 0;
    font-size: 0.86rem;
    font-weight: 600;
    color: var(--nk-text-muted);
    word-break: break-word;
  }

  .nk-tbl-modal-body {
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
    font-size: 0.88rem;
  }

  .nk-tbl-modal-deps {
    margin: 0;
    padding-left: 1.1rem;
    font-size: 0.82rem;
    display: flex;
    flex-direction: column;
    gap: 0.25rem;
  }

  .nk-tbl-modal-foot {
    display: flex;
    justify-content: flex-end;
    align-items: center;
    gap: 0.45rem;
    padding-top: 0.65rem;
    border-top: 1px solid var(--nk-hairline, var(--nk-border));
  }

  .nk-tbl-sm-btn {
    padding: 0.24rem 0.5rem;
    font-size: 0.8rem;
    gap: 0.25rem;
  }

  .nk-tbl-danger-text {
    color: var(--nk-danger);
  }

  .nk-tbl-dep-chip {
    display: inline-block;
    padding: 0.05rem 0.35rem;
    margin-right: 0.35rem;
    border-radius: 4px;
    background: var(--nk-surface-subtle);
    border: 1px solid var(--nk-border);
    color: var(--nk-text);
    font-size: 0.76rem;
    font-weight: 600;
  }

  .nk-tbl-warn-hint {
    padding: 0.35rem 0.55rem;
    border-radius: 6px;
    background: var(--nk-warning-bg);
    border: 1px solid var(--nk-warning-border);
    color: var(--nk-warning);
    font-size: 0.84rem;
  }

  .nk-tbl-valid-chip {
    display: inline-block;
    margin-left: 0.35rem;
    padding: 0.08rem 0.4rem;
    border-radius: 4px;
    background: var(--nk-accent-soft);
    border: 1px solid color-mix(in srgb, var(--nk-accent) 45%, transparent);
    color: var(--nk-accent);
    font-size: 0.78rem;
    font-weight: 600;
  }

  .nk-tbl-stale-chip {
    display: inline-block;
    margin-left: 0.35rem;
    padding: 0.08rem 0.4rem;
    border-radius: 4px;
    background: var(--nk-warning-bg);
    border: 1px solid var(--nk-warning-border);
    color: var(--nk-warning);
    font-size: 0.78rem;
    font-weight: 600;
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

  .nk-tbl-req-mark {
    color: var(--nk-danger, #c83232);
    margin-left: 0.15rem;
    font-weight: 700;
  }

  .nk-tbl-classic-col-label.is-required::after {
    content: " *";
    color: var(--nk-danger, #c83232);
    font-weight: 700;
  }

  .nk-tbl-classic-col-head {
    display: inline-flex;
    align-items: center;
    gap: 0.25rem;
  }

  .nk-tbl-classic-col-rename-btn,
  .nk-tbl-classic-col-delete-btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 20px;
    height: 20px;
    padding: 0;
    border: none;
    border-radius: 4px;
    background: transparent;
    color: var(--nk-text-muted);
    cursor: pointer;
    opacity: 0.35;
    transition: opacity 120ms ease, background 120ms ease, color 120ms ease;
  }

  th:hover .nk-tbl-classic-col-rename-btn,
  th:hover .nk-tbl-classic-col-delete-btn,
  .nk-tbl-classic-col-rename-btn:focus-visible,
  .nk-tbl-classic-col-delete-btn:focus-visible {
    opacity: 1;
  }

  .nk-tbl-classic-col-rename-btn:hover {
    background: var(--nk-accent-soft);
    color: var(--nk-accent);
  }

  .nk-tbl-classic-col-delete-btn:hover {
    background: var(--nk-danger-bg);
    color: var(--nk-danger);
  }

  .nk-tbl-classic-col-rename-input {
    min-width: 6.5rem;
    max-width: 12rem;
    height: 28px;
    padding: 0.15rem 0.4rem;
    font-size: 0.84rem;
  }

  .nk-tbl-tab-ctx-menu {
    position: fixed;
    z-index: 140;
    min-width: 11.5rem;
    max-width: 17.5rem;
    padding: 0.32rem;
    display: flex;
    flex-direction: column;
    gap: 0.08rem;
  }

  .nk-tbl-tab-ctx-sep {
    height: 1px;
    background: var(--nk-hairline, var(--nk-divider));
    margin: 0.25rem 0.2rem;
  }

  .nk-tbl-tab-ctx-item {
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

  .nk-tbl-tab-ctx-item:hover:not(:disabled),
  .nk-tbl-tab-ctx-item:focus-visible:not(:disabled) {
    background: var(--nk-surface-hover);
  }

  .nk-tbl-tab-ctx-item:disabled {
    opacity: 0.45;
    cursor: not-allowed;
  }

  .nk-tbl-tab-ctx-item.is-danger {
    color: var(--nk-danger);
  }

  .nk-tbl-tab-ctx-item.is-danger:hover:not(:disabled),
  .nk-tbl-tab-ctx-item.is-danger:focus-visible:not(:disabled) {
    background: var(--nk-danger-bg);
  }

  .nk-tbl-delete-desc {
    margin: 0;
    color: var(--nk-text);
    line-height: 1.5;
  }

  .nk-tbl-recycle-hint {
    display: flex;
    align-items: flex-start;
    gap: 0.45rem;
    padding: 0.5rem 0.65rem;
    border-radius: 8px;
    background: var(--nk-surface-subtle);
    border: 1px solid var(--nk-hairline, var(--nk-border));
    color: var(--nk-text-muted);
    font-size: 0.82rem;
    line-height: 1.45;
  }

  .nk-tbl-recycle-hint :global(.nk-icon) {
    margin-top: 0.1rem;
    color: var(--nk-accent);
    flex-shrink: 0;
  }
</style>

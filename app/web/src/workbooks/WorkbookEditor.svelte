<script lang="ts">
  import { onDestroy, onMount, tick, type Component } from "svelte";
  import { apiRequest, getCsrfToken, type ApiError } from "../api/client";
  import type { Locale, MessageCatalog, MessageParams } from "../i18n/index";
  import { formatFeatureMessage, loadFeatureCatalog } from "../i18n/feature";
  import ActionMenu, { type ActionMenuItem } from "../ui/ActionMenu.svelte";
  import Icon from "../ui/Icon.svelte";
  import { liquidGlass, spotlight } from "../ui/liquidGlass";
  import Popover from "../ui/Popover.svelte";
  import SlideDrawer from "../ui/SlideDrawer.svelte";
  import type { CsvPreviewResult } from "./csvPreviewCore";
  import WorkbookChartsPanel, { type ChartEvaluated, type WorkbookImage } from "./WorkbookChartsPanel.svelte";
  import WorkbookPivotPanel, { type PivotEvaluated, type PivotValueField } from "./WorkbookPivotPanel.svelte";

  type Translator = (id: string, params?: MessageParams) => string;

  interface StoredCell {
    raw?: string | null;
    formula?: string | null;
    value?: { type: string; value?: unknown };
    display_text: string;
    number_format?: string | null;
    style?: { bold?: boolean; wrap?: boolean; bg_color?: string; text_color?: string } | null;
  }

  interface SheetGridMeta {
    zoom_pct?: number;
    merges?: Array<{ r1: number; c1: number; r2: number; c2: number }>;
    hidden_rows?: number[];
    hidden_cols?: number[];
    conditional_formats?: Array<{
      id: string;
      range: { r1: number; c1: number; r2: number; c2: number };
      op: string;
      threshold: string;
      bg_color: string;
    }>;
    validations?: Array<{
      id: string;
      range: { r1: number; c1: number; r2: number; c2: number };
      kind: string;
      options?: string[];
    }>;
    protected_ranges?: Array<{
      id: string;
      range: { r1: number; c1: number; r2: number; c2: number };
      allowed_user_uids: string[];
      reason?: string;
    }>;
    comments?: Array<{ id: string; row: number; col: number; text: string }>;
  }

  interface SheetSummary {
    sheet_uid: string;
    name: string;
    position: number;
    hidden: boolean;
    tab_color?: string | null;
    frozen_rows: number;
    frozen_cols: number;
    grid_meta?: SheetGridMeta;
  }

  interface WorkbookDetail {
    workbook_uid: string;
    project_uid: string;
    name: string;
    date_system: "1900" | "1904";
    current_version: number;
    active_sheet_uid: string;
    sheets: SheetSummary[];
    chunk_count: number;
    total_chunk_rows: number;
    non_empty_cells: number;
    engine_version: number;
  }

  interface WorkbookChunkDto {
    chunk_id: number;
    sheet_uid: string;
    chunk_row: number;
    chunk_col: number;
    version: number;
    non_empty_count: number;
    cells: Record<string, StoredCell>;
  }

  interface VersionSummary {
    version_uid: string;
    version: number;
    label?: string | null;
    dataset_hash: string;
    is_full_snapshot: boolean;
    created_by_uid: string;
    created_at_ms: number;
  }

  interface ProjectMemberItem {
    subject_uid: string;
    subject_kind: string;
    display_name?: string;
    username?: string;
    role: string;
  }

  interface Props {
    t: Translator;
    locale?: Locale;
    projectUid: string;
    workbookUid: string;
    currentUserUid?: string;
    canWrite?: boolean;
    onBack: () => void;
    onSwitchWorkbook?: (workbookUid: string) => void;
    onRenamed?: (workbookUid: string, nextName: string) => void;
    onDeleted?: (workbookUid: string, name: string) => void;
  }

  let {
    t,
    locale = "zh-CN",
    projectUid,
    workbookUid,
    currentUserUid = "",
    canWrite = true,
    onBack,
    onSwitchWorkbook,
    onRenamed,
    onDeleted,
  }: Props = $props();

  let switchedWorkbookUid = $state<string | null>(null);
  let lastPropWorkbookUid = "";
  const currentWorkbookUid = $derived(switchedWorkbookUid ?? workbookUid);

  let featCatalog = $state.raw<MessageCatalog>({});
  $effect(() => {
    const loc = locale;
    void loadFeatureCatalog("workbooks", loc).then((cat) => {
      featCatalog = cat;
    });
  });

  function ft(id: string, params?: MessageParams): string {
    return formatFeatureMessage(locale, featCatalog, t, id, params);
  }

  const BASE_VISIBLE_ROWS = 16;
  const BASE_VISIBLE_COLS = 8;
  const MAX_VISIBLE_ROWS = 200;
  const MAX_VISIBLE_COLS = 52;

  let detail = $state<WorkbookDetail | null>(null);
  let activeSheetUid = $state("");
  let cellsMap = $state.raw<Record<string, StoredCell>>({});
  const sheetCellsCache = new Map<string, Record<string, StoredCell>>();
  let extraRows = $state(0);
  let extraCols = $state(0);
  let selectedRow = $state(0);
  let selectedCol = $state(0);
  let selEndRow = $state(0);
  let selEndCol = $state(0);
  let formulaInputEl = $state<HTMLInputElement | null>(null);

  // Inline workbook title rename state
  let wbRenameOpen = $state(false);
  let wbRenameDraft = $state("");
  let wbRenameInputEl = $state<HTMLInputElement | null>(null);
  let wbDeleteConfirmOpen = $state(false);

  function openWbDeleteConfirm(): void {
    errorMsg = "";
    wbDeleteConfirmOpen = true;
  }

  function closeWbDeleteConfirm(): void {
    if (busy) return;
    wbDeleteConfirmOpen = false;
    errorMsg = "";
  }

  $effect(() => {
    if (!wbDeleteConfirmOpen || !canWrite || typeof window === "undefined") {
      return;
    }
    const onKeyDown = (ev: KeyboardEvent) => {
      if (ev.key === "Escape" && !busy) {
        ev.preventDefault();
        ev.stopPropagation();
        closeWbDeleteConfirm();
      }
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => {
      window.removeEventListener("keydown", onKeyDown, true);
    };
  });

  const visibleRowCount = $derived.by(() => {
    let maxR = BASE_VISIBLE_ROWS - 1;
    for (const k of Object.keys(cellsMap)) {
      const r = Number.parseInt(k.split(",")[0] ?? "0", 10);
      if (Number.isFinite(r) && r + 3 > maxR) maxR = r + 3;
    }
    maxR = Math.max(maxR, selectedRow + 2, selEndRow + 2);
    return Math.min(MAX_VISIBLE_ROWS, Math.max(BASE_VISIBLE_ROWS, maxR + 1) + extraRows);
  });

  const visibleColCount = $derived.by(() => {
    let maxC = BASE_VISIBLE_COLS - 1;
    for (const k of Object.keys(cellsMap)) {
      const c = Number.parseInt(k.split(",")[1] ?? "0", 10);
      if (Number.isFinite(c) && c + 2 > maxC) maxC = c + 2;
    }
    maxC = Math.max(maxC, selectedCol + 1, selEndCol + 1);
    return Math.min(MAX_VISIBLE_COLS, Math.max(BASE_VISIBLE_COLS, maxC + 1) + extraCols);
  });
  let nameBoxInput = $state("A1");
  let copiedSelection = $state<{ sheet_uid: string; r1: number; c1: number; r2: number; c2: number } | null>(null);
  let findText = $state("");
  let replaceTextVal = $state("");
  let commentDraft = $state("");
  let formulaInput = $state("");
  let leaseToken = $state<string | null>(null);
  let selfHolderUid = $state("");
  const effectiveCurrentUserUid = $derived(currentUserUid || selfHolderUid);
  let leaseHeartbeatTimer: ReturnType<typeof setInterval> | null = null;
  let lockedByOther = $state(false);
  let wasmVersion = $state<number | null>(null);
  let fullscreen = $state(false);
  let zoomPct = $state(100);
  let showVersions = $state(false);
  let aiWorkbookOpsOpen = $state(false);
  let AiWorkbookOpsComp = $state<Component<any> | null>(null);
  let unmounted = false;
  let mountedReady = false;
  let bgJobPollSeq = 0;

  let validationConfigOpen = $state(false);
  let validationOptionsDraft = $state("");
  let protectConfigOpen = $state(false);
  let protectSelectedUids = $state<string[]>([]);
  let protectExtraUidsDraft = $state("");
  let protectReasonDraft = $state("");
  let projectMembers = $state<ProjectMemberItem[]>([]);

  function toggleAiWorkbookOps(): void {
    aiWorkbookOpsOpen = !aiWorkbookOpsOpen;
    if (aiWorkbookOpsOpen && !AiWorkbookOpsComp) {
      void import("../ai/AiWorkbookOpsPanel.svelte").then((m) => {
        AiWorkbookOpsComp = m.default;
      });
    }
  }

  function formatSelectionA1(): string {
    const r1 = Math.min(selectedRow, selEndRow);
    const r2 = Math.max(selectedRow, selEndRow);
    const c1 = Math.min(selectedCol, selEndCol);
    const c2 = Math.max(selectedCol, selEndCol);
    return `${cellAddr(r1, c1)}:${cellAddr(r2, c2)}`;
  }
  let versions = $state<VersionSummary[]>([]);
  let renameDraft = $state("");
  let deletePreview = $state<{
    sheet_uid: string;
    sheet_name: string;
    can_delete: boolean;
    blocked_reason?: string | null;
    referencing_cells: Array<{ sheet_uid: string; sheet_name: string; address: string; formula: string }>;
  } | null>(null);
  let infoMsg = $state("");
  let errorMsg = $state("");
  let busy = $state(false);
  let namedRanges = $state<Array<{ name: string; scope_sheet_uid?: string | null; scope_sheet_name?: string | null; ref_expr: string }>>([]);
  let namedRangeName = $state("");
  let namedRangeExpr = $state("");
  let traceResult = $state<{ target: string; precedents: string[]; dependents: string[]; cycles: string[] } | null>(null);
  let charts = $state<ChartEvaluated[]>([]);
  let images = $state<WorkbookImage[]>([]);
  let pivots = $state<PivotEvaluated[]>([]);
  let printArea = $state("A1:D10");
  let printPreview = $state<{
    print_area: string;
    page_count: number;
    layout: { pages: Array<{ page_no: number; lines: Array<{ text: string }> }> };
  } | null>(null);
  let rangeCommentDraft = $state("");
  let rangeComments = $state<Array<{ comment_uid: string; range_a1: string; body: string; stale: boolean }>>([]);
  let csvInput = $state("");
  let csvFileBytes = $state.raw<Uint8Array | null>(null);
  let csvFileName = $state("");
  let csvFileInputEl = $state<HTMLInputElement | null>(null);
  let csvPreview = $state<CsvPreviewResult | null>(null);
  let csvWorker: Worker | null = null;
  let csvWorkerReqId = 1;
  let csvWorkerBusy = false;
  const pendingCsvWorker = new Map<
    number,
    { resolve: (v: CsvPreviewResult | null) => void; reject: (e: Error) => void }
  >();
  let xlsxFileBase64 = $state("");
  let bgJob = $state<{
    job_id: string;
    status: string;
    job_kind: string;
    artifact_ready: boolean;
    artifact_ext?: string | null;
    last_error?: string | null;
  } | null>(null);
  let xlsxReport = $state<{
    original_sha256: string;
    recommended_mode: string;
    calamine_verified: boolean;
    sheets: Array<{ name: string; hidden: boolean; formula_count: number; merged_ranges: string[]; preview_rows: string[][] }>;
    findings: Array<{ kind: string; severity: string; location: string; impact: string; detail: string }>;
  } | null>(null);

  let worker: Worker | null = null;
  let workerReqId = 1;
  const pendingWorker = new Map<number, { resolve: (v: unknown) => void; reject: (e: unknown) => void }>();

  function colLabel(c: number): string {
    return String.fromCharCode(65 + c);
  }

  function cellAddr(r: number, c: number): string {
    return `${colLabel(c)}${r + 1}`;
  }

  function callWorker(type: string, payload?: unknown): Promise<unknown> {
    if (!worker) return Promise.reject(new Error("Worker not running"));
    const id = workerReqId++;
    return new Promise((resolve, reject) => {
      pendingWorker.set(id, { resolve, reject });
      worker!.postMessage({ id, type, payload });
    });
  }

  function rejectAllPendingWorker(err: Error): void {
    const entries = [...pendingWorker.values()];
    pendingWorker.clear();
    for (const p of entries) {
      p.reject(err);
    }
  }

  function startWorker(): void {
    worker = new Worker(new URL("./workbookCalc.worker.ts", import.meta.url), { type: "module" });
    (window as unknown as { __nkWorkbookWorkersActive?: number }).__nkWorkbookWorkersActive =
      ((window as unknown as { __nkWorkbookWorkersActive?: number }).__nkWorkbookWorkersActive ?? 0) + 1;
    worker.onmessage = (ev: MessageEvent<{ id: number; ok: boolean; engineVersion?: number; result?: unknown; error?: string }>) => {
      const p = pendingWorker.get(ev.data.id);
      if (!p) return;
      pendingWorker.delete(ev.data.id);
      if (ev.data.ok) {
        p.resolve(ev.data.result ?? ev.data.engineVersion);
      } else {
        p.reject(new Error(ev.data.error ?? "worker_error"));
      }
    };
    worker.onerror = (ev: ErrorEvent) => {
      const err = new Error(ev.message || "Workbook WASM worker error");
      if (!unmounted) errorMsg = err.message;
      rejectAllPendingWorker(err);
    };
    worker.onmessageerror = () => {
      const err = new Error("Workbook WASM worker message error");
      if (!unmounted) errorMsg = err.message;
      rejectAllPendingWorker(err);
    };
    void callWorker("init")
      .then((ver) => {
        if (!unmounted) wasmVersion = Number(ver);
      })
      .catch((err) => {
        if (!unmounted) errorMsg = err instanceof Error ? err.message : String(err);
      });
  }

  function stopWorker(): void {
    rejectAllPendingWorker(new Error("Workbook WASM worker stopped"));
    if (worker) {
      worker.terminate();
      worker = null;
      const cur = (window as unknown as { __nkWorkbookWorkersActive?: number }).__nkWorkbookWorkersActive ?? 1;
      (window as unknown as { __nkWorkbookWorkersActive?: number }).__nkWorkbookWorkersActive = Math.max(0, cur - 1);
    }
    cellsMap = {};
  }

  async function loadWorkbook(
    targetWbUid = currentWorkbookUid,
    syncIfCell?: { row: number; col: number },
  ): Promise<void> {
    errorMsg = "";
    try {
      const res = await apiRequest<{
        workbook: WorkbookDetail;
        lease?: { holder_uid: string; is_self: boolean } | null;
      }>(`/api/v1/projects/${projectUid}/workbooks/${targetWbUid}`);
      detail = res.workbook;
      if (res.lease?.is_self && res.lease.holder_uid) {
        selfHolderUid = res.lease.holder_uid;
      }
      const urlSheet = typeof window !== "undefined" ? new URLSearchParams(window.location.search).get("sheet") : null;
      if (!activeSheetUid) {
        if (urlSheet && res.workbook.sheets.some((s) => s.sheet_uid === urlSheet)) {
          activeSheetUid = urlSheet;
        } else {
          activeSheetUid = res.workbook.active_sheet_uid || res.workbook.sheets[0]?.sheet_uid || "";
        }
      } else if (!res.workbook.sheets.some((s) => s.sheet_uid === activeSheetUid)) {
        activeSheetUid = res.workbook.sheets.find((s) => !s.hidden)?.sheet_uid || res.workbook.sheets[0]?.sheet_uid || "";
      }
      const curSheet = res.workbook.sheets.find((s) => s.sheet_uid === activeSheetUid);
      renameDraft = curSheet?.name ?? "";
      lockedByOther = Boolean(res.lease && !res.lease.is_self);
      sheetCellsCache.clear();
      await loadChunks(activeSheetUid, targetWbUid, syncIfCell);
    } catch (err) {
      const ae = err as ApiError;
      errorMsg = ae?.message ?? String(err);
    }
  }

  async function switchSheet(sheetUid: string): Promise<void> {
    closeWbCtxMenu();
    activeSheetUid = sheetUid;
    extraRows = 0;
    extraCols = 0;
    const curSheet = detail?.sheets.find((s) => s.sheet_uid === sheetUid);
    renameDraft = curSheet?.name ?? "";
    if (typeof window !== "undefined") {
      const u = new URL(window.location.href);
      u.searchParams.set("sheet", sheetUid);
      window.history.replaceState({}, "", u.toString());
    }
    await loadChunks(sheetUid);
  }

  async function ensureLease(): Promise<boolean> {
    if (!canWrite) return false;
    if (!leaseToken) await acquireLease();
    return Boolean(leaseToken);
  }

  async function handleAddSheet(): Promise<void> {
    if (!(await ensureLease())) return;
    busy = true;
    errorMsg = "";
    try {
      const res = await apiRequest<{ workbook: WorkbookDetail; sheet: SheetSummary }>(
        `/api/v1/projects/${projectUid}/workbooks/${currentWorkbookUid}/sheets`,
        { method: "POST", csrf: true, body: { lease_token: leaseToken } },
      );
      detail = res.workbook;
      await switchSheet(res.sheet.sheet_uid);
    } catch (err) {
      errorMsg = (err as ApiError)?.message ?? String(err);
    } finally {
      busy = false;
    }
  }

  async function handleDuplicateSheet(): Promise<void> {
    if (!activeSheetUid || !(await ensureLease())) return;
    busy = true;
    errorMsg = "";
    try {
      const res = await apiRequest<{ workbook: WorkbookDetail; sheet: SheetSummary }>(
        `/api/v1/projects/${projectUid}/workbooks/${currentWorkbookUid}/sheets/${activeSheetUid}/duplicate`,
        { method: "POST", csrf: true, body: { lease_token: leaseToken } },
      );
      detail = res.workbook;
      await switchSheet(res.sheet.sheet_uid);
    } catch (err) {
      errorMsg = (err as ApiError)?.message ?? String(err);
    } finally {
      busy = false;
    }
  }

  async function handleRenameSheet(e: Event): Promise<void> {
    e.preventDefault();
    if (!activeSheetUid || !renameDraft.trim() || !(await ensureLease())) return;
    busy = true;
    errorMsg = "";
    try {
      const res = await apiRequest<{ workbook: WorkbookDetail }>(
        `/api/v1/projects/${projectUid}/workbooks/${currentWorkbookUid}/sheets/${activeSheetUid}`,
        { method: "PATCH", csrf: true, body: { name: renameDraft.trim(), lease_token: leaseToken } },
      );
      detail = res.workbook;
      await loadChunks(activeSheetUid);
    } catch (err) {
      errorMsg = (err as ApiError)?.message ?? String(err);
    } finally {
      busy = false;
    }
  }

  async function handleSetTabColor(color: string): Promise<void> {
    if (!activeSheetUid || !(await ensureLease())) return;
    busy = true;
    errorMsg = "";
    try {
      const res = await apiRequest<{ workbook: WorkbookDetail }>(
        `/api/v1/projects/${projectUid}/workbooks/${currentWorkbookUid}/sheets/${activeSheetUid}`,
        { method: "PATCH", csrf: true, body: { tab_color: color || null, lease_token: leaseToken } },
      );
      detail = res.workbook;
      await loadChunks(activeSheetUid);
    } catch (err) {
      errorMsg = (err as ApiError)?.message ?? String(err);
    } finally {
      busy = false;
    }
  }

  async function handleToggleHideSheet(sheetUid: string, hide: boolean): Promise<void> {
    if (!(await ensureLease())) return;
    busy = true;
    errorMsg = "";
    try {
      const res = await apiRequest<{ workbook: WorkbookDetail }>(
        `/api/v1/projects/${projectUid}/workbooks/${currentWorkbookUid}/sheets/${sheetUid}`,
        { method: "PATCH", csrf: true, body: { hidden: hide, lease_token: leaseToken } },
      );
      detail = res.workbook;
      if (hide && activeSheetUid === sheetUid) {
        const nextVis = res.workbook.sheets.find((s) => !s.hidden);
        if (nextVis) await switchSheet(nextVis.sheet_uid);
      }
    } catch (err) {
      const ae = err as ApiError;
      errorMsg = ae?.message_id ? ft(ae.message_id) : (ae?.message ?? String(err));
    } finally {
      busy = false;
    }
  }

  async function handleMoveSheet(delta: -1 | 1): Promise<void> {
    if (!detail || !activeSheetUid || !(await ensureLease())) return;
    const uids = detail.sheets.map((s) => s.sheet_uid);
    const idx = uids.indexOf(activeSheetUid);
    const nextIdx = idx + delta;
    if (idx < 0 || nextIdx < 0 || nextIdx >= uids.length) return;
    const copy = [...uids];
    const curItem = copy[idx];
    const nextItem = copy[nextIdx];
    if (curItem === undefined || nextItem === undefined) return;
    copy[idx] = nextItem;
    copy[nextIdx] = curItem;
    busy = true;
    errorMsg = "";
    try {
      const res = await apiRequest<{ workbook: WorkbookDetail }>(
        `/api/v1/projects/${projectUid}/workbooks/${currentWorkbookUid}/sheets/reorder`,
        { method: "POST", csrf: true, body: { sheet_uids: copy, lease_token: leaseToken } },
      );
      detail = res.workbook;
      await loadChunks(activeSheetUid);
    } catch (err) {
      errorMsg = (err as ApiError)?.message ?? String(err);
    } finally {
      busy = false;
    }
  }

  async function handlePreviewDeleteSheet(): Promise<void> {
    if (!activeSheetUid) return;
    errorMsg = "";
    try {
      const res = await apiRequest<{
        preview: {
          sheet_uid: string;
          sheet_name: string;
          can_delete: boolean;
          blocked_reason?: string | null;
          referencing_cells: Array<{ sheet_uid: string; sheet_name: string; address: string; formula: string }>;
        };
      }>(`/api/v1/projects/${projectUid}/workbooks/${currentWorkbookUid}/sheets/${activeSheetUid}/delete-preview`);
      deletePreview = res.preview;
    } catch (err) {
      errorMsg = (err as ApiError)?.message ?? String(err);
    }
  }

  async function handleConfirmDeleteSheet(): Promise<void> {
    if (!deletePreview || !deletePreview.can_delete || !(await ensureLease())) return;
    busy = true;
    errorMsg = "";
    try {
      const targetUid = deletePreview.sheet_uid;
      const res = await apiRequest<{ workbook: WorkbookDetail }>(
        `/api/v1/projects/${projectUid}/workbooks/${currentWorkbookUid}/sheets/${targetUid}`,
        { method: "DELETE", csrf: true, body: { lease_token: leaseToken } },
      );
      deletePreview = null;
      detail = res.workbook;
      const nextVis = res.workbook.sheets.find((s) => !s.hidden) ?? res.workbook.sheets[0];
      if (nextVis) await switchSheet(nextVis.sheet_uid);
    } catch (err) {
      const ae = err as ApiError;
      errorMsg = ae?.message_id ? ft(ae.message_id) : (ae?.message ?? String(err));
    } finally {
      busy = false;
    }
  }

  async function fetchSheetCellsMap(sheetUid: string, targetWbUid = currentWorkbookUid): Promise<Record<string, StoredCell>> {
    const res = await apiRequest<{ chunks: WorkbookChunkDto[] }>(
      `/api/v1/projects/${projectUid}/workbooks/${targetWbUid}/chunks?sheet_uid=${encodeURIComponent(sheetUid)}`,
    );
    const merged: Record<string, StoredCell> = {};
    for (const ch of res.chunks) {
      for (const [k, v] of Object.entries(ch.cells)) {
        merged[k] = v;
      }
    }
    sheetCellsCache.set(sheetUid, merged);
    return merged;
  }

  async function loadChunks(
    sheetUid: string,
    targetWbUid = currentWorkbookUid,
    syncIfCell?: { row: number; col: number },
  ): Promise<void> {
    if (!sheetUid) return;
    cellsMap = await fetchSheetCellsMap(sheetUid, targetWbUid);
    const inputFocused =
      typeof document !== "undefined" &&
      document.activeElement?.getAttribute("data-testid") === "wb-formula-input";
    const cellMatches =
      !syncIfCell || (selectedRow === syncIfCell.row && selectedCol === syncIfCell.col);
    if (cellMatches && !inputFocused) {
      syncFormulaBar(selectedRow, selectedCol);
    }
  }

  function syncFormulaBar(r: number, c: number): void {
    const cell = cellsMap[`${r},${c}`];
    formulaInput = cell?.formula ?? cell?.raw ?? "";
  }

  function parseAddrToken(tok: string): { r: number; c: number } | null {
    const m = /^\$?([A-Za-z]+)\$?(\d+)$/.exec(tok.trim());
    if (!m || !m[1] || !m[2]) return null;
    let col = 0;
    for (const ch of m[1].toUpperCase()) {
      col = col * 26 + (ch.charCodeAt(0) - 64);
    }
    const row = Number(m[2]) - 1;
    if (row < 0 || col <= 0) return null;
    return { r: row, c: col - 1 };
  }

  function formatSelectionAddr(): string {
    const r1 = Math.min(selectedRow, selEndRow);
    const c1 = Math.min(selectedCol, selEndCol);
    const r2 = Math.max(selectedRow, selEndRow);
    const c2 = Math.max(selectedCol, selEndCol);
    return r1 === r2 && c1 === c2 ? cellAddr(r1, c1) : `${cellAddr(r1, c1)}:${cellAddr(r2, c2)}`;
  }

  function selectCell(r: number, c: number, extend = false): void {
    if (extend) {
      selEndRow = r;
      selEndCol = c;
    } else {
      selectedRow = r;
      selectedCol = c;
      selEndRow = r;
      selEndCol = c;
    }
    nameBoxInput = formatSelectionAddr();
    syncFormulaBar(selectedRow, selectedCol);
  }

  function handleNameBoxJump(e: Event): void {
    e.preventDefault();
    const raw = nameBoxInput.trim();
    if (!raw) return;
    let targetRef = raw;
    if (raw.includes("!")) {
      const [sheetPart, refPart] = raw.split("!", 2);
      const cleanSheet = (sheetPart ?? "").replace(/^'|'$/g, "");
      const found = detail?.sheets.find((s) => s.name.toLowerCase() === cleanSheet.toLowerCase());
      if (found) {
        void switchSheet(found.sheet_uid);
      }
      targetRef = refPart ?? "";
    }
    const parts = targetRef.split(":");
    const p1 = parseAddrToken(parts[0] ?? "");
    if (!p1) return;
    const p2 = parts[1] ? parseAddrToken(parts[1]) : p1;
    if (!p2) return;
    selectedRow = Math.min(p1.r, p2.r);
    selectedCol = Math.min(p1.c, p2.c);
    selEndRow = Math.max(p1.r, p2.r);
    selEndCol = Math.max(p1.c, p2.c);
    nameBoxInput = formatSelectionAddr();
    syncFormulaBar(selectedRow, selectedCol);
  }

  function currentRangeObj() {
    return {
      r1: Math.min(selectedRow, selEndRow),
      c1: Math.min(selectedCol, selEndCol),
      r2: Math.max(selectedRow, selEndRow),
      c2: Math.max(selectedCol, selEndCol),
    };
  }

  function handleCopySelection(): void {
    if (!activeSheetUid) return;
    copiedSelection = { sheet_uid: activeSheetUid, ...currentRangeObj() };
  }

  async function runEditOp(opPayload: Record<string, unknown>): Promise<void> {
    if (!(await ensureLease())) return;
    busy = true;
    errorMsg = "";
    infoMsg = "";
    try {
      const res = await apiRequest<{
        result: { workbook: WorkbookDetail; replaced_count: number };
      }>(`/api/v1/projects/${projectUid}/workbooks/${currentWorkbookUid}/ops`, {
        method: "POST",
        csrf: true,
        body: { lease_token: leaseToken, ...opPayload },
      });
      detail = res.result.workbook;
      await loadChunks(activeSheetUid);
      if (opPayload.op === "find_replace") {
        infoMsg = ft("workbooks.ops.replaced_notice", { count: String(res.result.replaced_count) });
      }
    } catch (err) {
      errorMsg = (err as ApiError)?.message ?? String(err);
    } finally {
      busy = false;
    }
  }

  async function handleUndoRedo(kind: "undo" | "redo"): Promise<void> {
    if (!(await ensureLease())) return;
    busy = true;
    errorMsg = "";
    infoMsg = "";
    try {
      const res = await apiRequest<{ result: { workbook: WorkbookDetail } }>(
        `/api/v1/projects/${projectUid}/workbooks/${currentWorkbookUid}/${kind}`,
        { method: "POST", csrf: true, body: { lease_token: leaseToken } },
      );
      detail = res.result.workbook;
      await loadChunks(activeSheetUid);
    } catch (err) {
      errorMsg = (err as ApiError)?.message ?? String(err);
    } finally {
      busy = false;
    }
  }

  async function handleFillSeriesDown(): Promise<void> {
    if (!activeSheetUid) return;
    const rng = currentRangeObj();
    const dstR2 = Math.min(visibleRowCount - 1, Math.max(rng.r2 + 3, rng.r1 + 4));
    await runEditOp({
      op: "fill_range",
      sheet_uid: activeSheetUid,
      src_range: rng,
      dst_range: { r1: rng.r1, c1: rng.c1, r2: dstR2, c2: rng.c2 },
      mode: "series",
    });
  }

  async function handlePaste(mode: "all" | "values" | "formulas" | "formats"): Promise<void> {
    if (!copiedSelection || !activeSheetUid) return;
    await runEditOp({
      op: "copy_paste",
      src_sheet_uid: copiedSelection.sheet_uid,
      src_range: {
        r1: copiedSelection.r1,
        c1: copiedSelection.c1,
        r2: copiedSelection.r2,
        c2: copiedSelection.c2,
      },
      dst_sheet_uid: activeSheetUid,
      dst_row: selectedRow,
      dst_col: selectedCol,
      mode,
    });
  }

  async function handleFindReplace(e: Event): Promise<void> {
    e.preventDefault();
    if (!findText) return;
    await runEditOp({
      op: "find_replace",
      sheet_uid: activeSheetUid || null,
      find: findText,
      replace: replaceTextVal,
      match_case: false,
      in_formulas: false,
    });
  }

  function activeSheetMeta(): SheetGridMeta {
    return detail?.sheets.find((s) => s.sheet_uid === activeSheetUid)?.grid_meta ?? {};
  }

  async function saveSheetMeta(patch: { frozen_rows?: number; frozen_cols?: number; grid_meta?: Partial<SheetGridMeta> }): Promise<void> {
    if (!activeSheetUid || !(await ensureLease())) return;
    busy = true;
    errorMsg = "";
    try {
      const res = await apiRequest<{ workbook: WorkbookDetail }>(
        `/api/v1/projects/${projectUid}/workbooks/${currentWorkbookUid}/sheets/${activeSheetUid}/meta`,
        { method: "PUT", csrf: true, body: { lease_token: leaseToken, ...patch } },
      );
      detail = res.workbook;
      await loadChunks(activeSheetUid);
    } catch (err) {
      errorMsg = (err as ApiError)?.message ?? String(err);
    } finally {
      busy = false;
    }
  }

  async function applyCellStylePatch(stylePatch: { bold?: boolean; wrap?: boolean }, numberFormat?: string): Promise<void> {
    if (!detail || !activeSheetUid || !(await ensureLease())) return;
    busy = true;
    errorMsg = "";
    try {
      const existing = cellsMap[`${selectedRow},${selectedCol}`];
      const mergedStyle = { ...(existing?.style ?? {}), ...stylePatch };
      await apiRequest(`/api/v1/projects/${projectUid}/workbooks/${currentWorkbookUid}/cells`, {
        method: "POST",
        csrf: true,
        body: {
          expected_version: detail.current_version,
          lease_token: leaseToken,
          patches: [
            {
              sheet_uid: activeSheetUid,
              row: selectedRow,
              col: selectedCol,
              input: existing?.formula ?? existing?.raw ?? null,
              number_format: numberFormat ?? existing?.number_format ?? null,
              style: mergedStyle,
            },
          ],
        },
      });
      await loadWorkbook();
    } catch (err) {
      errorMsg = (err as ApiError)?.message ?? String(err);
    } finally {
      busy = false;
    }
  }

  function toggleBold(): void {
    void applyCellStylePatch({ bold: !(cellsMap[`${selectedRow},${selectedCol}`]?.style?.bold) });
  }

  function toggleWrap(): void {
    void applyCellStylePatch({ wrap: !(cellsMap[`${selectedRow},${selectedCol}`]?.style?.wrap) });
  }

  function handleNumFormatChange(e: Event): void {
    void applyCellStylePatch({}, (e.currentTarget as HTMLSelectElement).value);
  }

  async function handleMergeRange(): Promise<void> {
    const meta = activeSheetMeta();
    const nextMerges = [...(meta.merges ?? []), currentRangeObj()];
    await saveSheetMeta({ grid_meta: { merges: nextMerges } });
  }

  async function handleUnmergeAll(): Promise<void> {
    await saveSheetMeta({ grid_meta: { merges: [] } });
  }

  async function handleHideCurrentRow(): Promise<void> {
    const meta = activeSheetMeta();
    const set = new Set(meta.hidden_rows ?? []);
    set.add(selectedRow);
    await saveSheetMeta({ grid_meta: { hidden_rows: [...set] } });
  }

  async function handleShowAllRows(): Promise<void> {
    await saveSheetMeta({ grid_meta: { hidden_rows: [] } });
  }

  async function handleAddCondFormat(): Promise<void> {
    const meta = activeSheetMeta();
    const next = [
      ...(meta.conditional_formats ?? []),
      { id: `cf-${Date.now()}`, range: currentRangeObj(), op: "gt", threshold: "150", bg_color: "#fef08a" },
    ];
    await saveSheetMeta({ grid_meta: { conditional_formats: next } });
  }

  function rangesOverlap(
    a: { r1: number; c1: number; r2: number; c2: number },
    b: { r1: number; c1: number; r2: number; c2: number },
  ): boolean {
    return a.r1 <= b.r2 && a.r2 >= b.r1 && a.c1 <= b.c2 && a.c2 >= b.c1;
  }

  async function loadProjectMembers(): Promise<void> {
    try {
      const res = await apiRequest<{ members: ProjectMemberItem[] }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/members`,
      );
      projectMembers = (res.members ?? []).filter((m) => !m.subject_kind || m.subject_kind === "user");
    } catch {
      projectMembers = [];
    }
  }

  function openValidationConfig(): void {
    const rng = currentRangeObj();
    const existing = (activeSheetMeta().validations ?? []).find((v) => rangesOverlap(v.range, rng));
    validationOptionsDraft = existing?.options?.length
      ? existing.options.join(", ")
      : ft("workbooks.fmt.validate_default_options");
    validationConfigOpen = true;
  }

  async function handleSaveListValidation(e: Event): Promise<void> {
    e.preventDefault();
    const options = validationOptionsDraft
      .split(/[\n,]+/)
      .map((s) => s.trim())
      .filter(Boolean);
    if (options.length === 0) return;
    const rng = currentRangeObj();
    const meta = activeSheetMeta();
    const kept = (meta.validations ?? []).filter((v) => !rangesOverlap(v.range, rng));
    const next = [...kept, { id: `val-${Date.now()}`, range: rng, kind: "list", options }];
    await saveSheetMeta({ grid_meta: { validations: next } });
    validationConfigOpen = false;
  }

  async function handleClearListValidation(): Promise<void> {
    const rng = currentRangeObj();
    const meta = activeSheetMeta();
    const next = (meta.validations ?? []).filter((v) => !rangesOverlap(v.range, rng));
    await saveSheetMeta({ grid_meta: { validations: next } });
    validationConfigOpen = false;
  }

  function openProtectRangeConfig(): void {
    void loadProjectMembers();
    const rng = currentRangeObj();
    const existing = (activeSheetMeta().protected_ranges ?? []).find((pr) => rangesOverlap(pr.range, rng));
    const selfUid = effectiveCurrentUserUid;
    protectSelectedUids = Array.from(
      new Set([...(selfUid ? [selfUid] : []), ...(existing?.allowed_user_uids ?? [])].filter(Boolean)),
    );
    protectExtraUidsDraft = "";
    protectReasonDraft = existing?.reason || ft("workbooks.fmt.protect_reason_default");
    protectConfigOpen = true;
  }

  function toggleProtectMemberUid(uid: string): void {
    if (!uid || uid === effectiveCurrentUserUid) return;
    if (protectSelectedUids.includes(uid)) {
      protectSelectedUids = protectSelectedUids.filter((id) => id !== uid);
    } else {
      protectSelectedUids = [...protectSelectedUids, uid];
    }
  }

  async function handleSaveProtectRange(e: Event): Promise<void> {
    e.preventDefault();
    const selfUid = effectiveCurrentUserUid;
    const extraUids = protectExtraUidsDraft
      .split(/[\n,]+/)
      .map((s) => s.trim())
      .filter(Boolean);
    const allowedUids = Array.from(
      new Set([...(selfUid ? [selfUid] : []), ...protectSelectedUids, ...extraUids].filter(Boolean)),
    );
    const rng = currentRangeObj();
    const meta = activeSheetMeta();
    const kept = (meta.protected_ranges ?? []).filter((pr) => !rangesOverlap(pr.range, rng));
    const next = [
      ...kept,
      {
        id: `pr-${Date.now()}`,
        range: rng,
        allowed_user_uids: allowedUids,
        reason: protectReasonDraft.trim() || ft("workbooks.fmt.protect_reason_default"),
      },
    ];
    await saveSheetMeta({ grid_meta: { protected_ranges: next } });
    protectConfigOpen = false;
  }

  async function handleClearProtectRange(): Promise<void> {
    const rng = currentRangeObj();
    const meta = activeSheetMeta();
    const next = (meta.protected_ranges ?? []).filter((pr) => !rangesOverlap(pr.range, rng));
    await saveSheetMeta({ grid_meta: { protected_ranges: next } });
    protectConfigOpen = false;
  }

  async function handleAddComment(e: Event): Promise<void> {
    e.preventDefault();
    if (!commentDraft.trim()) return;
    const meta = activeSheetMeta();
    const next = [
      ...(meta.comments ?? []),
      { id: `cmt-${Date.now()}`, row: selectedRow, col: selectedCol, text: commentDraft.trim() },
    ];
    commentDraft = "";
    await saveSheetMeta({ grid_meta: { comments: next } });
  }

  function cellHasComment(r: number, c: number): string | null {
    const found = (activeSheetMeta().comments ?? []).find((x) => x.row === r && x.col === c);
    return found ? found.text : null;
  }

  function cellIsProtected(r: number, c: number): boolean {
    return (activeSheetMeta().protected_ranges ?? []).some(
      (pr) => r >= pr.range.r1 && r <= pr.range.r2 && c >= pr.range.c1 && c <= pr.range.c2,
    );
  }

  function cellCondBg(r: number, c: number, cell?: StoredCell): string | null {
    const rules = activeSheetMeta().conditional_formats ?? [];
    for (const rule of rules) {
      if (r >= rule.range.r1 && r <= rule.range.r2 && c >= rule.range.c1 && c <= rule.range.c2) {
        const num = typeof cell?.value?.value === "number" ? cell.value.value : Number(cell?.display_text);
        if (rule.op === "gt" && Number.isFinite(num) && num > Number(rule.threshold)) {
          return rule.bg_color;
        }
      }
    }
    return null;
  }

  async function acquireLease(targetWbUid = currentWorkbookUid): Promise<void> {
    if (!canWrite) return;
    errorMsg = "";
    try {
      const res = await apiRequest<{ lease: { lease_token: string; holder_uid?: string } }>(
        `/api/v1/projects/${projectUid}/workbooks/${targetWbUid}/lease`,
        { method: "POST", csrf: true },
      );
      leaseToken = res.lease.lease_token;
      if (res.lease.holder_uid) {
        selfHolderUid = res.lease.holder_uid;
      }
      lockedByOther = false;
    } catch (err) {
      const ae = err as ApiError;
      if (ae?.status === 423) {
        lockedByOther = true;
      }
      errorMsg = ae?.message ?? String(err);
    }
  }

  async function releaseLease(targetWbUid = currentWorkbookUid): Promise<void> {
    if (!leaseToken) return;
    const tok = leaseToken;
    leaseToken = null;
    try {
      await apiRequest(`/api/v1/projects/${projectUid}/workbooks/${targetWbUid}/lease`, {
        method: "DELETE",
        csrf: true,
        body: { lease_token: tok },
      });
    } catch {
      // Best effort on unmount
    }
  }

  function handlePageHide(): void {
    if (!leaseToken) return;
    const tok = leaseToken;
    const targetWbUid = currentWorkbookUid;
    leaseToken = null;
    const headers: Record<string, string> = {
      "Content-Type": "application/json",
    };
    const csrf = getCsrfToken();
    if (csrf) headers["X-CSRF-Token"] = csrf;
    try {
      void fetch(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/workbooks/${encodeURIComponent(targetWbUid)}/lease`,
        {
          method: "DELETE",
          keepalive: true,
          credentials: "same-origin",
          headers,
          body: JSON.stringify({ lease_token: tok }),
        },
      );
    } catch {
      // Best effort during tab close / reload
    }
  }

  async function runWasmRecalc(): Promise<void> {
    if (!detail || !worker) return;
    const sheet = detail.sheets.find((s) => s.sheet_uid === activeSheetUid);
    if (!sheet) return;
    sheetCellsCache.set(activeSheetUid, cellsMap);

    const hasCrossSheetFormula =
      detail.sheets.length > 1 &&
      Object.values(cellsMap).some((v) => typeof v.formula === "string" && v.formula.includes("!"));

    if (hasCrossSheetFormula) {
      for (const s of detail.sheets) {
        if (s.sheet_uid !== activeSheetUid && !sheetCellsCache.has(s.sheet_uid)) {
          try {
            await fetchSheetCellsMap(s.sheet_uid);
          } catch {
            // Keep evaluating available sheets
          }
        }
      }
    }

    const toCalcCells = (map: Record<string, StoredCell>) =>
      Object.entries(map).map(([k, v]) => {
        const [r, c] = k.split(",").map(Number);
        return { row: r, col: c, raw: v.raw ?? null, formula: v.formula ?? null };
      });

    const targetSheets = hasCrossSheetFormula ? detail.sheets : [sheet];
    const sheetsPayload = targetSheets.map((s) => ({
      name: s.name,
      cells: toCalcCells(s.sheet_uid === activeSheetUid ? cellsMap : (sheetCellsCache.get(s.sheet_uid) ?? {})),
      hidden_rows: s.grid_meta?.hidden_rows ?? [],
    }));

    const out = (await callWorker("eval", {
      date_system: detail.date_system,
      named_ranges: namedRanges.map((nr) => ({
        name: nr.name,
        scope_sheet: nr.scope_sheet_name ?? null,
        ref_expr: nr.ref_expr,
      })),
      sheets: sheetsPayload,
    })) as {
      cells?: Array<{
        sheet?: string;
        row: number;
        col: number;
        value: { type: string; value?: unknown };
        display_text: string;
      }>;
    };
    if (out?.cells) {
      const next = { ...cellsMap };
      for (const c of out.cells) {
        if (c.sheet && c.sheet !== sheet.name) continue;
        const key = `${c.row},${c.col}`;
        if (next[key]) {
          next[key] = { ...next[key], value: c.value, display_text: c.display_text };
        }
      }
      cellsMap = next;
      sheetCellsCache.set(activeSheetUid, next);
    }
  }

  async function startWbRename(): Promise<void> {
    if (!detail || !canWrite || busy) return;
    wbRenameDraft = detail.name;
    wbRenameOpen = true;
    await tick();
    wbRenameInputEl?.focus();
    wbRenameInputEl?.select();
  }

  function cancelWbRename(): void {
    wbRenameOpen = false;
    wbRenameDraft = "";
  }

  async function saveWbRename(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    if (!detail || !canWrite) return;
    const trimmed = wbRenameDraft.trim();
    if (!trimmed) {
      errorMsg = ft("table.name.invalid");
      return;
    }
    busy = true;
    errorMsg = "";
    infoMsg = "";
    try {
      const res = await apiRequest<{ workbook: WorkbookDetail }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/workbooks/${encodeURIComponent(currentWorkbookUid)}`,
        {
          method: "PATCH",
          csrf: true,
          body: { name: trimmed },
        },
      );
      if (res.workbook) {
        detail = res.workbook;
      } else {
        detail = { ...detail, name: trimmed };
      }
      wbRenameOpen = false;
      infoMsg = ft("workbooks.renamed_notice");
      onRenamed?.(currentWorkbookUid, detail.name);
    } catch (err) {
      const ae = err as ApiError;
      errorMsg = ae?.message_id ? ft(ae.message_id) : (ae?.message ?? String(err));
    } finally {
      busy = false;
    }
  }

  function stopLeaseHeartbeat(): void {
    if (leaseHeartbeatTimer) {
      clearInterval(leaseHeartbeatTimer);
      leaseHeartbeatTimer = null;
    }
  }

  function startLeaseHeartbeat(): void {
    stopLeaseHeartbeat();
    leaseHeartbeatTimer = setInterval(() => {
      if (leaseToken && canWrite && !unmounted) {
        void apiRequest(`/api/v1/projects/${projectUid}/workbooks/${currentWorkbookUid}/lease/renew`, {
          method: "POST",
          csrf: true,
          body: { lease_token: leaseToken },
        }).catch(() => {
          leaseToken = null;
        });
      }
    }, 60_000);
  }

  async function handleConfirmDeleteWorkbook(): Promise<void> {
    if (!canWrite || busy) return;
    busy = true;
    errorMsg = "";
    const deletedUid = currentWorkbookUid;
    const deletedName = detail?.name ?? currentWorkbookUid;
    stopLeaseHeartbeat();
    try {
      await apiRequest(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/workbooks/${encodeURIComponent(deletedUid)}`,
        { method: "DELETE", csrf: true },
      );
      leaseToken = null;
      wbDeleteConfirmOpen = false;
      if (onDeleted) {
        onDeleted(deletedUid, deletedName);
      } else {
        onBack();
      }
    } catch (err) {
      const ae = err as ApiError;
      if (ae?.status === 423) {
        lockedByOther = true;
      }
      errorMsg = ae?.message_id ? ft(ae.message_id) : (ae?.message ?? String(err));
      if (leaseToken && !unmounted) {
        startLeaseHeartbeat();
      }
    } finally {
      busy = false;
    }
  }

  async function applyCellEdit(e: Event): Promise<void> {
    e.preventDefault();
    if (!detail || !activeSheetUid || !canWrite) return;
    const editRow = selectedRow;
    const editCol = selectedCol;
    const editInput = formulaInput;
    const editSheetUid = activeSheetUid;
    if (!leaseToken) {
      await acquireLease();
      if (!leaseToken) return;
    }
    busy = true;
    errorMsg = "";
    infoMsg = "";
    try {
      const trimmed = editInput.trim();
      const key = `${editRow},${editCol}`;
      // Optimistically run WASM calc in browser worker for immediate feedback
      const previewMap = { ...cellsMap };
      if (!trimmed) {
        delete previewMap[key];
      } else {
        previewMap[key] = {
          raw: editInput,
          formula: trimmed.startsWith("=") ? trimmed : null,
          display_text: trimmed,
        };
      }
      cellsMap = previewMap;
      if (wasmVersion !== null) {
        await runWasmRecalc();
      }

      const res = await apiRequest<{
        result: { version: number; updated_chunks: unknown[]; active_chunk_pointers: number };
      }>(`/api/v1/projects/${projectUid}/workbooks/${currentWorkbookUid}/cells`, {
        method: "POST",
        csrf: true,
        body: {
          expected_version: detail.current_version,
          lease_token: leaseToken,
          patches: [
            {
              sheet_uid: editSheetUid,
              row: editRow,
              col: editCol,
              input: editInput,
            },
          ],
        },
      });
      await loadWorkbook(currentWorkbookUid, { row: editRow, col: editCol });
      await loadChartsAndImages();
      await loadPivots();
      infoMsg = ft("workbooks.saved_notice", {
        version: String(res.result.version),
        chunks: String(res.result.updated_chunks.length),
      });
    } catch (err) {
      const ae = err as ApiError;
      errorMsg = ae?.message ?? String(err);
    } finally {
      busy = false;
    }
  }

  async function openVersions(): Promise<void> {
    showVersions = !showVersions;
    if (!showVersions) return;
    try {
      const res = await apiRequest<{ versions: VersionSummary[] }>(
        `/api/v1/projects/${projectUid}/workbooks/${currentWorkbookUid}/versions`,
      );
      versions = res.versions;
    } catch (err) {
      const ae = err as ApiError;
      errorMsg = ae?.message ?? String(err);
    }
  }

  async function restoreVersion(ver: number): Promise<void> {
    if (!canWrite) return;
    if (!leaseToken) {
      await acquireLease();
      if (!leaseToken) return;
    }
    busy = true;
    errorMsg = "";
    infoMsg = "";
    try {
      const res = await apiRequest<{ workbook: WorkbookDetail }>(
        `/api/v1/projects/${projectUid}/workbooks/${currentWorkbookUid}/versions/${ver}/restore`,
        {
          method: "POST",
          csrf: true,
          body: { lease_token: leaseToken },
        },
      );
      detail = res.workbook;
      await loadChunks(activeSheetUid);
      infoMsg = ft("workbooks.restored_notice", {
        from: String(ver),
        version: String(res.workbook.current_version),
      });
      const vRes = await apiRequest<{ versions: VersionSummary[] }>(
        `/api/v1/projects/${projectUid}/workbooks/${currentWorkbookUid}/versions`,
      );
      versions = vRes.versions;
    } catch (err) {
      const ae = err as ApiError;
      errorMsg = ae?.message ?? String(err);
    } finally {
      busy = false;
    }
  }

  async function loadNamedRanges(targetWbUid = currentWorkbookUid): Promise<void> {
    try {
      const res = await apiRequest<{
        named_ranges: Array<{ name: string; scope_sheet_uid?: string | null; scope_sheet_name?: string | null; ref_expr: string }>;
      }>(`/api/v1/projects/${projectUid}/workbooks/${targetWbUid}/named-ranges`);
      namedRanges = res.named_ranges ?? [];
    } catch {
      // ignore if not ready
    }
  }

  async function handleSaveNamedRange(e: Event): Promise<void> {
    e.preventDefault();
    if (!canWrite || !namedRangeName.trim() || !namedRangeExpr.trim()) return;
    if (!leaseToken) {
      await acquireLease();
      if (!leaseToken) return;
    }
    busy = true;
    errorMsg = "";
    try {
      const res = await apiRequest<{
        workbook: WorkbookDetail;
        named_ranges: Array<{ name: string; scope_sheet_uid?: string | null; scope_sheet_name?: string | null; ref_expr: string }>;
      }>(`/api/v1/projects/${projectUid}/workbooks/${currentWorkbookUid}/named-ranges`, {
        method: "PUT",
        csrf: true,
        body: {
          name: namedRangeName.trim(),
          ref_expr: namedRangeExpr.trim(),
          lease_token: leaseToken,
        },
      });
      detail = res.workbook;
      namedRanges = res.named_ranges ?? [];
      namedRangeName = "";
      namedRangeExpr = "";
      await loadChunks(activeSheetUid);
    } catch (err) {
      const ae = err as ApiError;
      errorMsg = ae?.message ?? String(err);
    } finally {
      busy = false;
    }
  }

  async function handleDeleteNamedRange(name: string): Promise<void> {
    if (!canWrite) return;
    if (!leaseToken) {
      await acquireLease();
      if (!leaseToken) return;
    }
    busy = true;
    errorMsg = "";
    try {
      const res = await apiRequest<{
        workbook: WorkbookDetail;
        named_ranges: Array<{ name: string; scope_sheet_uid?: string | null; scope_sheet_name?: string | null; ref_expr: string }>;
      }>(`/api/v1/projects/${projectUid}/workbooks/${currentWorkbookUid}/named-ranges`, {
        method: "DELETE",
        csrf: true,
        body: { name, lease_token: leaseToken },
      });
      detail = res.workbook;
      namedRanges = res.named_ranges ?? [];
      await loadChunks(activeSheetUid);
    } catch (err) {
      const ae = err as ApiError;
      errorMsg = ae?.message ?? String(err);
    } finally {
      busy = false;
    }
  }

  async function handleTraceCell(): Promise<void> {
    if (!activeSheetUid) return;
    errorMsg = "";
    try {
      traceResult = await apiRequest<{ target: string; precedents: string[]; dependents: string[]; cycles: string[] }>(
        `/api/v1/projects/${projectUid}/workbooks/${currentWorkbookUid}/trace?sheet_uid=${encodeURIComponent(activeSheetUid)}&row=${selectedRow}&col=${selectedCol}`,
      );
    } catch (err) {
      const ae = err as ApiError;
      errorMsg = ae?.message ?? String(err);
    }
  }

  async function loadChartsAndImages(targetWbUid = currentWorkbookUid): Promise<void> {
    try {
      const [cRes, iRes] = await Promise.all([
        apiRequest<{ charts: ChartEvaluated[] }>(
          `/api/v1/projects/${projectUid}/workbooks/${targetWbUid}/charts`,
        ),
        apiRequest<{ images: WorkbookImage[] }>(
          `/api/v1/projects/${projectUid}/workbooks/${targetWbUid}/images`,
        ),
      ]);
      charts = cRes.charts ?? [];
      images = iRes.images ?? [];
    } catch {
      // ignore if not ready
    }
  }

  async function handleSaveChart(payload: {
    chart_uid: string;
    chart_type: "column" | "line" | "pie";
    title: string;
    category_range: string;
    value_range: string;
  }): Promise<void> {
    if (!activeSheetUid || !(await ensureLease())) return;
    busy = true;
    errorMsg = "";
    try {
      const res = await apiRequest<{ workbook: WorkbookDetail; charts: ChartEvaluated[] }>(
        `/api/v1/projects/${projectUid}/workbooks/${currentWorkbookUid}/charts`,
        {
          method: "PUT",
          csrf: true,
          body: {
            ...payload,
            sheet_uid: activeSheetUid,
            source_sheet_uid: activeSheetUid,
            lease_token: leaseToken,
          },
        },
      );
      detail = res.workbook;
      charts = res.charts ?? [];
    } catch (err) {
      errorMsg = (err as ApiError)?.message ?? String(err);
    } finally {
      busy = false;
    }
  }

  async function handleDeleteChart(chartUid: string): Promise<void> {
    if (!(await ensureLease())) return;
    busy = true;
    errorMsg = "";
    try {
      const res = await apiRequest<{ workbook: WorkbookDetail; charts: ChartEvaluated[] }>(
        `/api/v1/projects/${projectUid}/workbooks/${currentWorkbookUid}/charts/${chartUid}`,
        { method: "DELETE", csrf: true, body: { lease_token: leaseToken } },
      );
      detail = res.workbook;
      charts = res.charts ?? [];
    } catch (err) {
      errorMsg = (err as ApiError)?.message ?? String(err);
    } finally {
      busy = false;
    }
  }

  async function handleAddImage(altText: string): Promise<void> {
    if (!activeSheetUid || !(await ensureLease())) return;
    busy = true;
    errorMsg = "";
    try {
      const tinyPng =
        "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
      const res = await apiRequest<{ workbook: WorkbookDetail; images: WorkbookImage[] }>(
        `/api/v1/projects/${projectUid}/workbooks/${currentWorkbookUid}/images`,
        {
          method: "PUT",
          csrf: true,
          body: {
            sheet_uid: activeSheetUid,
            anchor_cell: cellAddr(selectedRow, selectedCol),
            alt_text: altText,
            data_url: tinyPng,
            width: 48,
            height: 48,
            lease_token: leaseToken,
          },
        },
      );
      detail = res.workbook;
      images = res.images ?? [];
    } catch (err) {
      errorMsg = (err as ApiError)?.message ?? String(err);
    } finally {
      busy = false;
    }
  }

  async function loadPivots(targetWbUid = currentWorkbookUid): Promise<void> {
    try {
      const res = await apiRequest<{ pivots: PivotEvaluated[] }>(
        `/api/v1/projects/${projectUid}/workbooks/${targetWbUid}/pivots`,
      );
      pivots = res.pivots ?? [];
    } catch {
      // ignore if not ready
    }
  }

  async function handleSavePivot(payload: {
    pivot_uid: string;
    name: string;
    source_range: string;
    row_field: string;
    value_fields: PivotValueField[];
  }): Promise<void> {
    if (!activeSheetUid || !(await ensureLease())) return;
    busy = true;
    errorMsg = "";
    try {
      const res = await apiRequest<{ workbook: WorkbookDetail; pivots: PivotEvaluated[] }>(
        `/api/v1/projects/${projectUid}/workbooks/${currentWorkbookUid}/pivots`,
        {
          method: "PUT",
          csrf: true,
          body: {
            ...payload,
            sheet_uid: activeSheetUid,
            source_sheet_uid: activeSheetUid,
            lease_token: leaseToken,
          },
        },
      );
      detail = res.workbook;
      pivots = res.pivots ?? [];
    } catch (err) {
      errorMsg = (err as ApiError)?.message ?? String(err);
    } finally {
      busy = false;
    }
  }

  async function handleDeletePivot(pivotUid: string): Promise<void> {
    if (!(await ensureLease())) return;
    busy = true;
    errorMsg = "";
    try {
      const res = await apiRequest<{ workbook: WorkbookDetail; pivots: PivotEvaluated[] }>(
        `/api/v1/projects/${projectUid}/workbooks/${currentWorkbookUid}/pivots/${pivotUid}`,
        { method: "DELETE", csrf: true, body: { lease_token: leaseToken } },
      );
      detail = res.workbook;
      pivots = res.pivots ?? [];
    } catch (err) {
      errorMsg = (err as ApiError)?.message ?? String(err);
    } finally {
      busy = false;
    }
  }

  async function loadRangeComments(targetWbUid = currentWorkbookUid): Promise<void> {
    if (!activeSheetUid) return;
    try {
      const res = await apiRequest<{
        range_comments: Array<{ comment_uid: string; range_a1: string; body: string; stale: boolean }>;
      }>(`/api/v1/projects/${projectUid}/workbooks/${targetWbUid}/range-comments?sheet_uid=${encodeURIComponent(activeSheetUid)}`);
      rangeComments = res.range_comments ?? [];
    } catch {
      // ignore if not ready
    }
  }

  async function handlePrintPreview(): Promise<void> {
    if (!activeSheetUid) return;
    errorMsg = "";
    try {
      const qs = new URLSearchParams({
        sheet_uid: activeSheetUid,
        print_area: printArea.trim(),
        locale,
      });
      printPreview = await apiRequest<{
        print_area: string;
        page_count: number;
        layout: { pages: Array<{ page_no: number; lines: Array<{ text: string }> }> };
      }>(`/api/v1/projects/${projectUid}/workbooks/${currentWorkbookUid}/print-preview?${qs.toString()}`);
    } catch (err) {
      errorMsg = (err as ApiError)?.message ?? String(err);
    }
  }

  async function handleAddRangeComment(e: Event): Promise<void> {
    e.preventDefault();
    if (!activeSheetUid || !rangeCommentDraft.trim() || !(await ensureLease())) return;
    busy = true;
    errorMsg = "";
    try {
      const r1 = Math.min(selectedRow, selEndRow);
      const r2 = Math.max(selectedRow, selEndRow);
      const c1 = Math.min(selectedCol, selEndCol);
      const c2 = Math.max(selectedCol, selEndCol);
      const rangeA1 = `${cellAddr(r1, c1)}:${cellAddr(r2, c2)}`;
      const res = await apiRequest<{
        range_comments: Array<{ comment_uid: string; range_a1: string; body: string; stale: boolean }>;
      }>(`/api/v1/projects/${projectUid}/workbooks/${currentWorkbookUid}/range-comments`, {
        method: "POST",
        csrf: true,
        body: {
          sheet_uid: activeSheetUid,
          range_a1: rangeA1,
          body: rangeCommentDraft.trim(),
          lease_token: leaseToken,
        },
      });
      rangeComments = res.range_comments ?? [];
      rangeCommentDraft = "";
    } catch (err) {
      errorMsg = (err as ApiError)?.message ?? String(err);
    } finally {
      busy = false;
    }
  }

  function pdfExportUrl(): string {
    const qs = new URLSearchParams({
      sheet_uid: activeSheetUid,
      print_area: printArea.trim(),
      locale,
    });
    return `/api/v1/projects/${projectUid}/workbooks/${currentWorkbookUid}/export/pdf?${qs.toString()}`;
  }

  function csvExportUrl(): string {
    const qs = new URLSearchParams({
      sheet_uid: activeSheetUid,
      encoding: "utf-8",
    });
    return `/api/v1/projects/${projectUid}/workbooks/${currentWorkbookUid}/export/csv?${qs.toString()}`;
  }

  function settlePendingCsvWorker(err?: Error): void {
    const entries = [...pendingCsvWorker.values()];
    pendingCsvWorker.clear();
    csvWorkerBusy = false;
    for (const p of entries) {
      if (err) {
        p.reject(err);
      } else {
        p.resolve(null);
      }
    }
  }

  function ensureCsvWorker(): Worker {
    if (csvWorker && csvWorkerBusy) {
      // Terminate busy worker immediately so stale parse ceases and respawn fresh
      settlePendingCsvWorker();
      terminateCsvWorker();
    }
    if (!csvWorker) {
      csvWorker = new Worker(new URL("./csvPreview.worker.ts", import.meta.url), { type: "module" });
      const win = window as unknown as { __nkCsvWorkersActive?: number };
      win.__nkCsvWorkersActive = (win.__nkCsvWorkersActive ?? 0) + 1;
      csvWorker.onmessage = (
        ev: MessageEvent<{
          id: number;
          ok: boolean;
          cancelled?: boolean;
          result?: CsvPreviewResult;
          error?: string;
        }>,
      ) => {
        const p = pendingCsvWorker.get(ev.data.id);
        if (!p) return;
        pendingCsvWorker.delete(ev.data.id);
        csvWorkerBusy = pendingCsvWorker.size > 0;
        if (ev.data.cancelled) {
          p.resolve(null);
        } else if (ev.data.ok && ev.data.result) {
          p.resolve(ev.data.result);
        } else {
          p.reject(new Error(ev.data.error ?? "CSV preview failed"));
        }
      };
      csvWorker.onerror = (ev: ErrorEvent) => {
        settlePendingCsvWorker(new Error(ev.message || "CSV preview worker error"));
      };
      csvWorker.onmessageerror = () => {
        settlePendingCsvWorker(new Error("CSV preview worker message error"));
      };
    }
    return csvWorker;
  }

  function terminateCsvWorker(): void {
    settlePendingCsvWorker();
    if (!csvWorker) return;
    csvWorker.terminate();
    csvWorker = null;
    csvWorkerBusy = false;
    const win = window as unknown as { __nkCsvWorkersActive?: number };
    win.__nkCsvWorkersActive = Math.max(0, (win.__nkCsvWorkersActive ?? 1) - 1);
  }

  const hasCsvPayload = $derived(Boolean((csvFileBytes && csvFileBytes.byteLength > 0) || csvInput.trim()));

  async function handleCsvFileChange(e: Event): Promise<void> {
    const input = e.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    if (!file) return;
    csvFileBytes = new Uint8Array(await file.arrayBuffer());
    csvFileName = file.name;
    await handleCsvPreview();
  }

  async function handleCsvPreview(): Promise<void> {
    const sourceBytes =
      csvFileBytes && csvFileBytes.byteLength > 0
        ? csvFileBytes
        : csvInput.trim()
          ? new TextEncoder().encode(csvInput)
          : null;
    if (!sourceBytes) return;
    errorMsg = "";
    const activeWorker = ensureCsvWorker();
    const id = csvWorkerReqId++;
    const buffer = sourceBytes.buffer.slice(sourceBytes.byteOffset, sourceBytes.byteOffset + sourceBytes.byteLength);
    csvWorkerBusy = true;
    try {
      const res = await new Promise<CsvPreviewResult | null>((resolve, reject) => {
        pendingCsvWorker.set(id, { resolve, reject });
        activeWorker.postMessage({ id, type: "preview", buffer }, [buffer]);
      });
      if (res && !unmounted) {
        csvPreview = res;
      }
    } catch (err) {
      if (!unmounted) {
        errorMsg = err instanceof Error ? err.message : String(err);
      }
    }
  }

  function handleCsvCancel(): void {
    csvPreview = null;
    csvInput = "";
    csvFileBytes = null;
    csvFileName = "";
    if (csvFileInputEl) {
      csvFileInputEl.value = "";
    }
    terminateCsvWorker();
  }

  async function handleCsvImport(): Promise<void> {
    const sourceBytes =
      csvFileBytes && csvFileBytes.byteLength > 0
        ? csvFileBytes
        : csvInput.trim()
          ? new TextEncoder().encode(csvInput)
          : null;
    if (!activeSheetUid || !sourceBytes || !(await ensureLease())) return;
    busy = true;
    errorMsg = "";
    try {
      const res = await apiRequest<{ workbook: WorkbookDetail }>(
        `/api/v1/projects/${projectUid}/workbooks/${currentWorkbookUid}/csv/import`,
        {
          method: "POST",
          csrf: true,
          body: {
            sheet_uid: activeSheetUid,
            csv_base64: bytesToBase64(sourceBytes),
            lease_token: leaseToken,
          },
        },
      );
      detail = res.workbook;
      csvPreview = null;
      terminateCsvWorker();
      await loadChunks(activeSheetUid);
    } catch (err) {
      errorMsg = (err as ApiError)?.message ?? String(err);
    } finally {
      busy = false;
    }
  }

  function bytesToBase64(bytes: Uint8Array): string {
    let bin = "";
    const step = 0x8000;
    for (let i = 0; i < bytes.length; i += step) {
      bin += String.fromCharCode(...bytes.subarray(i, i + step));
    }
    return btoa(bin);
  }

  async function handleXlsxFileChange(e: Event): Promise<void> {
    const input = e.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    if (!file) return;
    const buf = new Uint8Array(await file.arrayBuffer());
    xlsxFileBase64 = bytesToBase64(buf);
  }

  async function handleXlsxInspect(): Promise<void> {
    if (!xlsxFileBase64) return;
    busy = true;
    errorMsg = "";
    try {
      const res = await apiRequest<{
        report: {
          original_sha256: string;
          recommended_mode: string;
          calamine_verified: boolean;
          sheets: Array<{ name: string; hidden: boolean; formula_count: number; merged_ranges: string[]; preview_rows: string[][] }>;
          findings: Array<{ kind: string; severity: string; location: string; impact: string; detail: string }>;
        };
      }>(`/api/v1/projects/${projectUid}/workbooks/xlsx/inspect`, {
        method: "POST",
        csrf: true,
        body: { xlsx_base64: xlsxFileBase64 },
      });
      xlsxReport = res.report;
    } catch (err) {
      errorMsg = (err as ApiError)?.message ?? String(err);
    } finally {
      busy = false;
    }
  }

  async function handleXlsxImportCopy(): Promise<void> {
    if (!xlsxFileBase64) return;
    busy = true;
    errorMsg = "";
    try {
      const prevWbUid = currentWorkbookUid;
      const copySuffix = ft("workbooks.xlsx.copy_suffix");
      const res = await apiRequest<{ workbook: WorkbookDetail }>(
        `/api/v1/projects/${projectUid}/workbooks/import/xlsx`,
        {
          method: "POST",
          csrf: true,
          body: { name: `${detail?.name ?? "XLSX"}${copySuffix}`, xlsx_base64: xlsxFileBase64 },
        },
      );
      await releaseLease(prevWbUid);
      const nextWbUid = res.workbook.workbook_uid;
      switchedWorkbookUid = nextWbUid;
      detail = res.workbook;
      activeSheetUid = res.workbook.active_sheet_uid || res.workbook.sheets[0]?.sheet_uid || "";
      sheetCellsCache.clear();
      onSwitchWorkbook?.(nextWbUid);
      await loadChunks(activeSheetUid, nextWbUid);
      await loadNamedRanges(nextWbUid);
      await loadChartsAndImages(nextWbUid);
      await loadPivots(nextWbUid);
      await loadRangeComments(nextWbUid);
      if (canWrite) {
        await acquireLease(nextWbUid);
      }
      infoMsg = `${res.workbook.name} (v${res.workbook.current_version})`;
    } catch (err) {
      errorMsg = (err as ApiError)?.message ?? String(err);
    } finally {
      if (!unmounted) busy = false;
    }
  }

  function xlsxExportUrl(): string {
    return `/api/v1/projects/${projectUid}/workbooks/${currentWorkbookUid}/export/xlsx`;
  }

  function bgJobArtifactUrl(jobId: string): string {
    return `/api/v1/projects/${projectUid}/workbooks/${currentWorkbookUid}/jobs/${jobId}/artifact`;
  }

  async function handleEnqueueBgJob(jobKind: "recalc" | "export_xlsx" | "export_pdf"): Promise<void> {
    if (!detail) return;
    busy = true;
    errorMsg = "";
    const targetWbUid = currentWorkbookUid;
    const pollToken = ++bgJobPollSeq;
    try {
      const res = await apiRequest<{
        job: {
          job_id: string;
          status: string;
          job_kind: string;
          artifact_ready: boolean;
          artifact_ext?: string | null;
          last_error?: string | null;
        };
      }>(`/api/v1/projects/${projectUid}/workbooks/${targetWbUid}/jobs`, {
        method: "POST",
        csrf: true,
        body: {
          job_kind: jobKind,
          source_version: detail.current_version,
          lease_token: leaseToken,
          sheet_uid: activeSheetUid,
          print_area: printArea.trim(),
          locale,
        },
      });
      if (unmounted || pollToken !== bgJobPollSeq) return;
      bgJob = res.job;
      const deadline = Date.now() + 30_000;
      let delayMs = 120;
      while (!unmounted && pollToken === bgJobPollSeq && Date.now() < deadline) {
        if (bgJob.status === "succeeded" || bgJob.status === "dead_letter" || bgJob.status === "failed") {
          break;
        }
        const remaining = deadline - Date.now();
        if (remaining <= 0) break;
        await new Promise((r) => setTimeout(r, Math.min(delayMs, remaining)));
        if (unmounted || pollToken !== bgJobPollSeq) return;
        const st = await apiRequest<{
          job: {
            job_id: string;
            status: string;
            job_kind: string;
            artifact_ready: boolean;
            artifact_ext?: string | null;
            last_error?: string | null;
          };
        }>(`/api/v1/projects/${projectUid}/workbooks/${targetWbUid}/jobs/${res.job.job_id}`);
        if (unmounted || pollToken !== bgJobPollSeq) return;
        bgJob = st.job;
        delayMs = Math.min(1500, Math.round(delayMs * 1.6));
      }
      if (!unmounted && pollToken === bgJobPollSeq && jobKind === "recalc" && bgJob.status === "succeeded") {
        await loadWorkbook(targetWbUid);
      }
    } catch (err) {
      if (!unmounted) {
        errorMsg = (err as ApiError)?.message ?? String(err);
      }
    } finally {
      if (!unmounted) busy = false;
    }
  }

  $effect(() => {
    const incomingUid = workbookUid;
    if (!mountedReady || !incomingUid || incomingUid === lastPropWorkbookUid) return;
    const prevEffective = switchedWorkbookUid ?? lastPropWorkbookUid;
    lastPropWorkbookUid = incomingUid;
    if (switchedWorkbookUid === incomingUid) {
      switchedWorkbookUid = null;
      return;
    }
    switchedWorkbookUid = null;
    if (detail?.workbook_uid === incomingUid) return;
    bgJobPollSeq++;
    wbDeleteConfirmOpen = false;
    activeSheetUid = "";
    void (async () => {
      if (prevEffective && prevEffective !== incomingUid) {
        await releaseLease(prevEffective);
      }
      await loadWorkbook(incomingUid);
      await loadNamedRanges(incomingUid);
      await loadChartsAndImages(incomingUid);
      await loadPivots(incomingUid);
      await loadRangeComments(incomingUid);
      if (canWrite && !lockedByOther && !unmounted) {
        await acquireLease(incomingUid);
      }
    })();
  });

  onMount(() => {
    mountedReady = true;
    lastPropWorkbookUid = workbookUid;
    if (typeof window !== "undefined") {
      window.addEventListener("pagehide", handlePageHide);
    }
    startWorker();
    void loadWorkbook().then(() => {
      if (unmounted) return;
      void loadNamedRanges();
      void loadChartsAndImages();
      void loadPivots();
      void loadRangeComments();
      if (canWrite && !lockedByOther) {
        void acquireLease();
      }
    });
    startLeaseHeartbeat();
  });

  // Tower-style progressive disclosure drawers & popovers
  let chartsDrawerOpen = $state(false);
  let pivotDrawerOpen = $state(false);
  let ioDrawerOpen = $state(false);
  let refsDrawerOpen = $state(false);
  let findPopoverOpen = $state(false);
  let sheetRenameOpen = $state(false);
  let wbCtxMenu = $state<
    | { kind: "row"; index: number; x: number; y: number; clientX: number; clientY: number }
    | { kind: "col"; index: number; x: number; y: number; clientX: number; clientY: number }
    | null
  >(null);
  let wbCtxMenuEl = $state<HTMLDivElement | null>(null);

  async function refineWbCtxMenuPosition(): Promise<void> {
    await tick();
    if (!wbCtxMenu || !wbCtxMenuEl || typeof window === "undefined") return;
    const cur = wbCtxMenu;
    const rect = wbCtxMenuEl.getBoundingClientRect();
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
      wbCtxMenu = { ...cur, x: nextX, y: nextY };
    }
  }

  function closeWbCtxMenu(): void {
    if (!wbCtxMenu) return;
    wbCtxMenu = null;
    unbindCtxMenuListeners();
  }

  function onCtxWindowPointerDown(ev: PointerEvent): void {
    const target = ev.target as Node | null;
    if (wbCtxMenuEl && target && wbCtxMenuEl.contains(target)) return;
    closeWbCtxMenu();
  }

  function onCtxWindowClick(ev: MouseEvent): void {
    const target = ev.target as Node | null;
    if (wbCtxMenuEl && target && wbCtxMenuEl.contains(target)) return;
    closeWbCtxMenu();
  }

  function onCtxWindowKeyDown(ev: KeyboardEvent): void {
    if (!wbCtxMenu) return;
    if (ev.key === "Escape") {
      ev.preventDefault();
      ev.stopPropagation();
      closeWbCtxMenu();
    }
  }

  function bindCtxMenuListeners(): void {
    if (typeof window === "undefined") return;
    window.addEventListener("pointerdown", onCtxWindowPointerDown, true);
    window.addEventListener("click", onCtxWindowClick, true);
    window.addEventListener("keydown", onCtxWindowKeyDown, true);
  }

  function unbindCtxMenuListeners(): void {
    if (typeof window === "undefined") return;
    window.removeEventListener("pointerdown", onCtxWindowPointerDown, true);
    window.removeEventListener("click", onCtxWindowClick, true);
    window.removeEventListener("keydown", onCtxWindowKeyDown, true);
  }

  function openWbCtxMenu(kind: "row" | "col", index: number, ev: MouseEvent): void {
    if (!canWrite) return;
    ev.preventDefault();
    ev.stopPropagation();
    const menuW = 180;
    const menuH = kind === "row" ? 136 : 98;
    const maxX = typeof window !== "undefined" ? Math.max(8, window.innerWidth - menuW - 8) : ev.clientX;
    const maxY = typeof window !== "undefined" ? Math.max(8, window.innerHeight - menuH - 8) : ev.clientY;
    const x = Math.max(8, Math.min(ev.clientX, maxX));
    const y = Math.max(8, Math.min(ev.clientY, maxY));
    wbCtxMenu = { kind, index, x, y, clientX: ev.clientX, clientY: ev.clientY };
    bindCtxMenuListeners();
    void refineWbCtxMenuPosition();
  }

  function handleCtxInsertRow(row: number): void {
    closeWbCtxMenu();
    if (!activeSheetUid) return;
    void runEditOp({ op: "insert_rows", sheet_uid: activeSheetUid, at_row: row, count: 1 });
  }

  function handleCtxDeleteRow(row: number): void {
    closeWbCtxMenu();
    if (!activeSheetUid) return;
    void runEditOp({ op: "delete_rows", sheet_uid: activeSheetUid, at_row: row, count: 1 });
  }

  function handleCtxHideRow(row: number): void {
    closeWbCtxMenu();
    selectCell(row, selectedCol);
    void handleHideCurrentRow();
  }

  function handleCtxInsertCol(col: number): void {
    closeWbCtxMenu();
    if (!activeSheetUid) return;
    void runEditOp({ op: "insert_cols", sheet_uid: activeSheetUid, at_col: col, count: 1 });
  }

  function handleCtxDeleteCol(col: number): void {
    closeWbCtxMenu();
    if (!activeSheetUid) return;
    void runEditOp({ op: "delete_cols", sheet_uid: activeSheetUid, at_col: col, count: 1 });
  }

  const pasteMenuItems = $derived.by((): ActionMenuItem[] => [
    {
      id: "paste-all",
      label: ft("workbooks.ops.paste_all"),
      disabled: busy || !copiedSelection,
      testid: "wb-paste-all-btn",
      onSelect: () => void handlePaste("all"),
    },
    {
      id: "paste-values",
      label: ft("workbooks.ops.paste_values"),
      disabled: busy || !copiedSelection,
      testid: "wb-paste-values-btn",
      onSelect: () => void handlePaste("values"),
    },
    {
      id: "paste-formulas",
      label: ft("workbooks.ops.paste_formulas"),
      disabled: busy || !copiedSelection,
      testid: "wb-paste-formulas-btn",
      onSelect: () => void handlePaste("formulas"),
    },
    {
      id: "paste-formats",
      label: ft("workbooks.ops.paste_formats"),
      disabled: busy || !copiedSelection,
      testid: "wb-paste-formats-btn",
      onSelect: () => void handlePaste("formats"),
    },
  ]);

  const cellOpsMenuItems = $derived.by((): ActionMenuItem[] => [
    {
      id: "ins-row",
      label: ft("workbooks.ops.insert_row"),
      icon: "plus",
      disabled: busy,
      testid: "wb-ins-row-btn",
      onSelect: () => void runEditOp({ op: "insert_rows", sheet_uid: activeSheetUid, at_row: selectedRow, count: 1 }),
    },
    {
      id: "del-row",
      label: ft("workbooks.ops.delete_row"),
      icon: "trash",
      disabled: busy,
      testid: "wb-del-row-btn",
      onSelect: () => void runEditOp({ op: "delete_rows", sheet_uid: activeSheetUid, at_row: selectedRow, count: 1 }),
    },
    {
      id: "ins-col",
      label: ft("workbooks.ops.insert_col"),
      icon: "plus",
      disabled: busy,
      testid: "wb-ins-col-btn",
      onSelect: () => void runEditOp({ op: "insert_cols", sheet_uid: activeSheetUid, at_col: selectedCol, count: 1 }),
    },
    {
      id: "del-col",
      label: ft("workbooks.ops.delete_col"),
      icon: "trash",
      disabled: busy,
      testid: "wb-del-col-btn",
      onSelect: () => void runEditOp({ op: "delete_cols", sheet_uid: activeSheetUid, at_col: selectedCol, count: 1 }),
    },
    {
      id: "fill-series",
      label: ft("workbooks.ops.fill_series"),
      dividerBefore: true,
      disabled: busy,
      testid: "wb-fill-series-btn",
      onSelect: () => void handleFillSeriesDown(),
    },
    {
      id: "hide-row",
      label: ft("workbooks.fmt.hide_row"),
      icon: "eye-off",
      disabled: busy,
      testid: "wb-hide-row-btn",
      onSelect: () => void handleHideCurrentRow(),
    },
    {
      id: "show-rows",
      label: ft("workbooks.fmt.show_rows"),
      icon: "eye",
      disabled: busy,
      testid: "wb-show-rows-btn",
      onSelect: () => void handleShowAllRows(),
    },
    {
      id: "cond-fmt",
      label: ft("workbooks.fmt.cond_gt150"),
      dividerBefore: true,
      disabled: busy,
      testid: "wb-cond-fmt-btn",
      onSelect: () => void handleAddCondFormat(),
    },
    {
      id: "val-list",
      label: ft("workbooks.fmt.validate_list"),
      disabled: busy,
      testid: "wb-val-list-btn",
      onSelect: () => openValidationConfig(),
    },
    {
      id: "protect",
      label: ft("workbooks.fmt.protect_range"),
      icon: "lock",
      disabled: busy,
      testid: "wb-protect-btn",
      onSelect: () => openProtectRangeConfig(),
    },
    {
      id: "trace",
      label: ft("workbooks.refs.trace"),
      icon: "link",
      dividerBefore: true,
      disabled: busy,
      testid: "wb-trace-btn",
      onSelect: () => {
        void handleTraceCell();
        refsDrawerOpen = true;
      },
    },
  ]);

  const insertMenuItems = $derived.by((): ActionMenuItem[] => [
    {
      id: "charts",
      label: ft("workbooks.charts_drawer_title"),
      icon: "grid",
      ...(charts.length > 0 ? { hint: String(charts.length) } : {}),
      testid: "wb-open-charts-btn",
      onSelect: () => {
        chartsDrawerOpen = true;
      },
    },
    {
      id: "pivot",
      label: ft("workbooks.pivot_drawer_title"),
      icon: "table",
      ...(pivots.length > 0 ? { hint: String(pivots.length) } : {}),
      testid: "wb-open-pivot-btn",
      onSelect: () => {
        pivotDrawerOpen = true;
      },
    },
    {
      id: "refs",
      label: ft("workbooks.refs_drawer_title"),
      icon: "message-square",
      testid: "wb-open-refs-btn",
      onSelect: () => {
        refsDrawerOpen = true;
      },
    },
  ]);

  const moreMenuItems = $derived.by((): ActionMenuItem[] => {
    const items: ActionMenuItem[] = [
      {
        id: "versions",
        label: ft("workbooks.info_drawer_title"),
        icon: "history",
        testid: "wb-versions-btn",
        onSelect: () => void openVersions(),
      },
      {
        id: "io",
        label: ft("workbooks.io_drawer_title"),
        icon: "download",
        testid: "wb-open-io-btn",
        onSelect: () => (ioDrawerOpen = true),
      },
      {
        id: "recalc",
        label: ft("workbooks.recalc"),
        icon: "refresh",
        dividerBefore: true,
        testid: "wb-recalc-btn",
        onSelect: () => void runWasmRecalc(),
      },
      {
        id: "fullscreen",
        label: fullscreen ? ft("workbooks.exit_fullscreen") : ft("workbooks.fullscreen"),
        icon: fullscreen ? "minimize" : "maximize",
        testid: "wb-fullscreen-btn",
        onSelect: () => (fullscreen = !fullscreen),
      },
      {
        id: "zoom-75",
        label: `${ft("workbooks.zoom")} 75%`,
        active: zoomPct === 75,
        dividerBefore: true,
        onSelect: () => (zoomPct = 75),
      },
      {
        id: "zoom-100",
        label: `${ft("workbooks.zoom")} 100%`,
        active: zoomPct === 100,
        onSelect: () => (zoomPct = 100),
      },
      {
        id: "zoom-125",
        label: `${ft("workbooks.zoom")} 125%`,
        active: zoomPct === 125,
        onSelect: () => (zoomPct = 125),
      },
    ];
    if (canWrite) {
      items.push({
        id: "delete-workbook",
        label: ft("workbooks.delete_btn"),
        icon: "trash",
        danger: true,
        dividerBefore: true,
        disabled: busy || lockedByOther,
        testid: "wb-delete-workbook-btn",
        onSelect: () => {
          openWbDeleteConfirm();
        },
      });
    }
    return items;
  });

  const activeSheetMenuItems = $derived.by((): ActionMenuItem[] => {
    const activeSheetObj = detail?.sheets.find((x) => x.sheet_uid === activeSheetUid);
    if (!activeSheetObj || !canWrite) return [];
    return [
      {
        id: "rename",
        label: ft("workbooks.sheets.rename"),
        icon: "edit",
        disabled: busy,
        testid: "wb-sheet-rename-open-btn",
        onSelect: () => {
          renameDraft = activeSheetObj.name;
          sheetRenameOpen = true;
        },
      },
      {
        id: "dup",
        label: ft("workbooks.sheets.duplicate"),
        icon: "copy",
        disabled: busy,
        testid: "wb-sheet-dup-btn",
        onSelect: () => void handleDuplicateSheet(),
      },
      {
        id: "left",
        label: ft("workbooks.sheets.move_left"),
        icon: "chevron-left",
        disabled: busy,
        testid: "wb-sheet-left-btn",
        onSelect: () => void handleMoveSheet(-1),
      },
      {
        id: "right",
        label: ft("workbooks.sheets.move_right"),
        icon: "chevron-right",
        disabled: busy,
        testid: "wb-sheet-right-btn",
        onSelect: () => void handleMoveSheet(1),
      },
      {
        id: "hide",
        label: activeSheetObj.hidden ? ft("workbooks.sheets.unhide") : ft("workbooks.sheets.hide"),
        icon: activeSheetObj.hidden ? "eye" : "eye-off",
        disabled: busy,
        dividerBefore: true,
        testid: "wb-sheet-hide-btn",
        onSelect: () => void handleToggleHideSheet(activeSheetObj.sheet_uid, !activeSheetObj.hidden),
      },
      {
        id: "color-blue",
        label: `${ft("workbooks.sheets.color")}: ${ft("workbooks.sheets.color_blue")}`,
        active: activeSheetObj.tab_color === "#2563eb",
        disabled: busy,
        onSelect: () => void handleSetTabColor("#2563eb"),
      },
      {
        id: "color-green",
        label: `${ft("workbooks.sheets.color")}: ${ft("workbooks.sheets.color_green")}`,
        active: activeSheetObj.tab_color === "#16a34a",
        disabled: busy,
        onSelect: () => void handleSetTabColor("#16a34a"),
      },
      {
        id: "color-red",
        label: `${ft("workbooks.sheets.color")}: ${ft("workbooks.sheets.color_red")}`,
        active: activeSheetObj.tab_color === "#dc2626",
        disabled: busy,
        onSelect: () => void handleSetTabColor("#dc2626"),
      },
      {
        id: "delete",
        label: ft("workbooks.sheets.delete"),
        icon: "trash",
        danger: true,
        disabled: busy,
        dividerBefore: true,
        testid: "wb-sheet-delete-btn",
        onSelect: () => void handlePreviewDeleteSheet(),
      },
    ];
  });

  onDestroy(() => {
    unmounted = true;
    bgJobPollSeq++;
    unbindCtxMenuListeners();
    if (typeof window !== "undefined") {
      window.removeEventListener("pagehide", handlePageHide);
    }
    stopLeaseHeartbeat();
    sheetCellsCache.clear();
    void releaseLease();
    stopWorker();
    terminateCsvWorker();
  });
</script>

<section
  class="nk-sheet liquid-glass nk-spotlight nk-workbook-shell"
  class:nk-wb-fullscreen={fullscreen}
  use:liquidGlass
  use:spotlight
  data-testid="workbook-editor"
  data-wasm-version={wasmVersion ?? ""}
>
  <!-- ROW 1: Slim Top Bar (Back + Title | AI + Insert + IO + More) -->
  <header class="nk-toolbar nk-wb-topbar">
    <div class="nk-toolbar-left nk-wb-head-left">
      <button
        type="button"
        class="nk-btn-ghost nk-wb-back-btn"
        data-testid="wb-back-btn"
        onclick={onBack}
      >
        <Icon name="chevron-left" size={16} />
        <span>{ft("workbooks.back")}</span>
      </button>
      <span class="nk-wb-vsep" aria-hidden="true"></span>
      {#if wbRenameOpen && canWrite}
        <form class="nk-wb-sheet-rename-inline" onsubmit={saveWbRename} data-testid="wb-rename-form">
          <input
            bind:this={wbRenameInputEl}
            class="nk-input nk-wb-sheet-rename-input"
            type="text"
            maxlength="120"
            aria-label={ft("workbooks.rename_placeholder")}
            placeholder={ft("workbooks.rename_placeholder")}
            data-testid="wb-rename-input"
            bind:value={wbRenameDraft}
            onkeydown={(ev) => {
              if (ev.isComposing || ev.key === "Process" || ev.keyCode === 229) return;
              if (ev.key === "Escape") {
                ev.preventDefault();
                cancelWbRename();
              }
            }}
          />
          <button
            type="submit"
            class="nk-button nk-button-primary nk-wb-mini-btn"
            disabled={busy || !wbRenameDraft.trim()}
            data-testid="wb-rename-save-btn"
          >
            {ft("workbooks.sheets.rename")}
          </button>
          <button type="button" class="nk-btn-ghost nk-wb-mini-btn" onclick={cancelWbRename}>
            {ft("workbooks.sheets.cancel")}
          </button>
        </form>
      {:else}
        <h2
          class="nk-wb-title"
          data-testid="wb-title"
          ondblclick={() => void startWbRename()}
        >
          {detail?.name ?? ft("workbooks.title")}
        </h2>
        {#if canWrite && detail}
          <button
            type="button"
            class="nk-icon-btn nk-icon-btn--sm"
            aria-label={ft("workbooks.rename_btn")}
            title={ft("workbooks.rename_btn")}
            data-testid="wb-rename-btn"
            disabled={busy}
            onclick={() => void startWbRename()}
          >
            <Icon name="edit" size={13} />
          </button>
        {/if}
      {/if}
      {#if lockedByOther}
        <span class="nk-badge nk-badge--warn" data-testid="wb-lease-status">
          {ft("workbooks.lease_locked_by")}
        </span>
      {/if}
    </div>

    <div class="nk-toolbar-right nk-wb-head-right">
      <button
        type="button"
        class="nk-btn-ghost nk-wb-top-btn"
        class:is-active={aiWorkbookOpsOpen}
        aria-expanded={aiWorkbookOpsOpen}
        data-testid="wb-ai-ops-open-btn"
        onclick={toggleAiWorkbookOps}
      >
        <Icon name="sparkles" size={14} />
        <span>{t("ai.wb_ops.open_btn")}</span>
      </button>

      <ActionMenu
        items={insertMenuItems}
        label={ft("workbooks.insert_menu")}
        triggerText={ft("workbooks.insert_menu")}
        triggerIcon="plus"
        align="right"
        compact={true}
        testid="wb-insert-menu-btn"
      />

      <button
        type="button"
        class="nk-btn-ghost nk-wb-top-btn"
        class:is-active={ioDrawerOpen}
        data-testid="wb-io-drawer-btn"
        onclick={() => (ioDrawerOpen = true)}
      >
        <Icon name="download" size={14} />
        <span>{ft("workbooks.io_menu")}</span>
      </button>

      <ActionMenu
        items={moreMenuItems}
        label={ft("workbooks.more_menu")}
        triggerIcon="more-horizontal"
        align="right"
        compact={true}
        testid="wb-more-menu-btn"
      />
    </div>
  </header>

  <!-- ROW 2: Slim Spreadsheet Format Strip (when writable) -->
  {#if canWrite}
    <div class="nk-subtoolbar nk-wb-formatbar" data-testid="wb-format-bar">
      <div class="nk-toolbar-left nk-wb-fmt-left" data-testid="wb-edit-ops-bar">
        <button
          type="button"
          class="nk-icon-btn nk-icon-btn--sm"
          disabled={busy}
          aria-label={ft("workbooks.ops.undo")}
          title={ft("workbooks.ops.undo")}
          data-testid="wb-undo-btn"
          onclick={() => void handleUndoRedo("undo")}
        >
          <Icon name="undo" size={15} />
        </button>
        <button
          type="button"
          class="nk-icon-btn nk-icon-btn--sm"
          disabled={busy}
          aria-label={ft("workbooks.ops.redo")}
          title={ft("workbooks.ops.redo")}
          data-testid="wb-redo-btn"
          onclick={() => void handleUndoRedo("redo")}
        >
          <Icon name="redo" size={15} />
        </button>

        <span class="nk-wb-vsep" aria-hidden="true"></span>

        <button
          type="button"
          class="nk-icon-btn nk-icon-btn--sm"
          aria-label={ft("workbooks.ops.copy")}
          title={ft("workbooks.ops.copy")}
          data-testid="wb-copy-btn"
          onclick={handleCopySelection}
        >
          <Icon name="copy" size={15} />
        </button>
        <ActionMenu
          items={pasteMenuItems}
          label={ft("workbooks.ops.paste_all")}
          triggerText={ft("workbooks.ops.paste_all")}
          triggerIcon="file"
          align="left"
          compact={true}
          disabled={busy || !copiedSelection}
          testid="wb-paste-menu-btn"
        />

        <span class="nk-wb-vsep" aria-hidden="true"></span>

        <button
          type="button"
          class="nk-icon-btn nk-icon-btn--sm"
          class:is-active={Boolean(cellsMap[`${selectedRow},${selectedCol}`]?.style?.bold)}
          disabled={busy}
          aria-label={ft("workbooks.fmt.bold")}
          title={ft("workbooks.fmt.bold")}
          data-testid="wb-fmt-bold-btn"
          onclick={toggleBold}
        >
          <Icon name="bold" size={15} />
        </button>
        <button
          type="button"
          class="nk-icon-btn nk-icon-btn--sm"
          class:is-active={Boolean(cellsMap[`${selectedRow},${selectedCol}`]?.style?.wrap)}
          disabled={busy}
          aria-label={ft("workbooks.fmt.wrap")}
          title={ft("workbooks.fmt.wrap")}
          data-testid="wb-fmt-wrap-btn"
          onclick={toggleWrap}
        >
          <Icon name="list" size={15} />
        </button>

        <select
          class="nk-input nk-wb-compact-select"
          aria-label={ft("workbooks.fmt.number_format")}
          data-testid="wb-fmt-num-select"
          onchange={handleNumFormatChange}
        >
          <option value="">{ft("workbooks.fmt.general")}</option>
          <option value="$#,##0.00">{ft("workbooks.fmt.currency")}</option>
          <option value="0.00%">{ft("workbooks.fmt.percent")}</option>
          <option value="yyyy-mm-dd">{ft("workbooks.fmt.date")}</option>
        </select>

        <span class="nk-wb-vsep" aria-hidden="true"></span>

        <button
          type="button"
          class="nk-btn-ghost nk-wb-mini-btn"
          disabled={busy}
          data-testid="wb-merge-btn"
          onclick={() => void handleMergeRange()}
        >
          {ft("workbooks.fmt.merge")}
        </button>
        <button
          type="button"
          class="nk-btn-ghost nk-wb-mini-btn"
          disabled={busy}
          data-testid="wb-unmerge-btn"
          onclick={() => void handleUnmergeAll()}
        >
          {ft("workbooks.fmt.unmerge")}
        </button>
        <button
          type="button"
          class="nk-btn-ghost nk-wb-mini-btn"
          disabled={busy}
          data-testid="wb-freeze-btn"
          onclick={() => void saveSheetMeta({ frozen_rows: 1 })}
        >
          {ft("workbooks.fmt.freeze_row")}
        </button>
        <button
          type="button"
          class="nk-btn-ghost nk-wb-mini-btn"
          disabled={busy}
          data-testid="wb-unfreeze-btn"
          onclick={() => void saveSheetMeta({ frozen_rows: 0 })}
        >
          {ft("workbooks.fmt.unfreeze")}
        </button>
        <button
          type="button"
          class="nk-icon-btn nk-icon-btn--sm"
          disabled={busy}
          aria-label={ft("workbooks.fmt.sort_asc")}
          title={ft("workbooks.fmt.sort_asc")}
          data-testid="wb-sort-asc-btn"
          onclick={() => void runEditOp({ op: "sort_range", sheet_uid: activeSheetUid, range: currentRangeObj(), sort_col: selectedCol, ascending: true, has_header: true })}
        >
          <Icon name="sort-asc" size={15} />
        </button>
        <button
          type="button"
          class="nk-icon-btn nk-icon-btn--sm"
          disabled={busy}
          aria-label={ft("workbooks.fmt.sort_desc")}
          title={ft("workbooks.fmt.sort_desc")}
          data-testid="wb-sort-desc-btn"
          onclick={() => void runEditOp({ op: "sort_range", sheet_uid: activeSheetUid, range: currentRangeObj(), sort_col: selectedCol, ascending: false, has_header: true })}
        >
          <Icon name="sort-desc" size={15} />
        </button>

        <ActionMenu
          items={cellOpsMenuItems}
          label={ft("workbooks.format_menu")}
          triggerText={ft("workbooks.format_menu")}
          triggerIcon="sliders"
          align="left"
          compact={true}
          testid="wb-cell-ops-menu-btn"
        />
      </div>

      <div class="nk-toolbar-right">
        <Popover
          bind:open={findPopoverOpen}
          align="right"
          width="19rem"
          label={ft("workbooks.find_btn")}
          testid="wb-find-popover"
        >
          {#snippet trigger({ toggle, open })}
            <button
              type="button"
              class="nk-btn-ghost nk-wb-mini-btn"
              class:is-active={open}
              data-testid="wb-find-open-btn"
              onclick={toggle}
            >
              <Icon name="search" size={14} />
              <span>{ft("workbooks.find_btn")}</span>
            </button>
          {/snippet}
          {#snippet children({ close })}
            <form
              class="nk-wb-pop-form"
              onsubmit={async (ev) => {
                await handleFindReplace(ev);
                close();
              }}
              data-testid="wb-find-replace-form"
            >
              <input
                class="nk-input"
                type="text"
                aria-label={ft("workbooks.ops.find_placeholder")}
                placeholder={ft("workbooks.ops.find_placeholder")}
                data-testid="wb-find-input"
                bind:value={findText}
              />
              <input
                class="nk-input"
                type="text"
                aria-label={ft("workbooks.ops.replace_placeholder")}
                placeholder={ft("workbooks.ops.replace_placeholder")}
                data-testid="wb-replace-input"
                bind:value={replaceTextVal}
              />
              <button
                type="submit"
                class="nk-button nk-button-primary"
                disabled={busy || !findText}
                data-testid="wb-replace-btn"
              >
                {ft("workbooks.ops.replace_all")}
              </button>
            </form>
          {/snippet}
        </Popover>
      </div>
    </div>
  {/if}

  <!-- ROW 3: Clean Formula Bar (Name Box + fx + Input) -->
  <div class="nk-wb-formulabar">
    <form class="nk-wb-namebox-form" onsubmit={handleNameBoxJump} data-testid="wb-name-box-form">
      <input
        class="nk-input nk-wb-namebox"
        type="text"
        aria-label={ft("workbooks.ops.name_box")}
        data-testid="wb-name-box"
        bind:value={nameBoxInput}
      />
    </form>
    <span class="nk-wb-fx-badge" data-testid="wb-selected-addr">{formatSelectionAddr()} · fx</span>
    <form class="nk-wb-fx-form" onsubmit={applyCellEdit} data-testid="wb-formula-form">
      <input
        bind:this={formulaInputEl}
        class="nk-wb-fx-input"
        type="text"
        aria-label={ft("workbooks.formula_label")}
        placeholder={ft("workbooks.formula_placeholder")}
        data-testid="wb-formula-input"
        disabled={!canWrite}
        bind:value={formulaInput}
      />
      {#if canWrite}
        <button
          type="submit"
          class="nk-button nk-button-primary nk-wb-apply-btn"
          disabled={busy}
          data-testid="wb-apply-cell-btn"
        >
          {ft("workbooks.apply_cell")}
        </button>
      {/if}
    </form>
  </div>

  <!-- On-demand AI panel & Alerts -->
  {#if errorMsg}
    <div class="nk-alert-error nk-wb-banner" role="alert" data-testid="wb-error">
      <span>{errorMsg}</span>
      <button type="button" class="nk-icon-btn nk-icon-btn--sm" aria-label={ft("workbooks.close_versions")} onclick={() => (errorMsg = "")}>
        <Icon name="close" size={14} />
      </button>
    </div>
  {/if}
  {#if infoMsg}
    <div class="nk-alert-success nk-wb-banner" role="status" data-testid="wb-info">
      <span>{infoMsg}</span>
      <button type="button" class="nk-icon-btn nk-icon-btn--sm" aria-label={ft("workbooks.close_versions")} onclick={() => (infoMsg = "")}>
        <Icon name="close" size={14} />
      </button>
    </div>
  {/if}

  {#if aiWorkbookOpsOpen && detail}
    <div class="nk-wb-ai-dock">
      {#if AiWorkbookOpsComp}
        <AiWorkbookOpsComp
          {t}
          {projectUid}
          workbookUid={currentWorkbookUid}
          workbookName={detail.name}
          sheets={detail.sheets}
          {activeSheetUid}
          currentSelectionRange={formatSelectionA1()}
          {leaseToken}
          {canWrite}
          onClose={() => (aiWorkbookOpsOpen = false)}
          onMutated={() => void loadWorkbook()}
        />
      {:else}
        <section class="nk-card" data-testid="ai-wb-ops-panel">
          <p class="nk-muted">{t("system.status.loading")}</p>
        </section>
      {/if}
    </div>
  {/if}

  <!-- MAIN FULL-HEIGHT SPREADSHEET GRID -->
  <div class="nk-wb-grid-wrap" style={`font-size: ${zoomPct}%;`} data-testid="wb-grid-wrap" onscroll={closeWbCtxMenu}>
    <table class="nk-wb-grid" role="grid" aria-label={ft("workbooks.title")}>
      <thead>
        <tr>
          <th class="nk-wb-corner">#</th>
          {#each Array.from({ length: visibleColCount }, (_, c) => c) as c (c)}
            <th
              scope="col"
              class:nk-wb-hdr-interactive={canWrite}
              data-testid={`wb-col-hdr-${colLabel(c)}`}
              oncontextmenu={(ev) => openWbCtxMenu("col", c, ev)}
            >{colLabel(c)}</th>
          {/each}
        </tr>
      </thead>
      <tbody>
        {#each Array.from({ length: visibleRowCount }, (_, r) => r) as r (r)}
          {#if !(activeSheetMeta().hidden_rows ?? []).includes(r)}
            <tr>
              <th
                scope="row"
                class="nk-wb-rowhdr"
                class:nk-wb-hdr-interactive={canWrite}
                data-testid={`wb-row-hdr-${r + 1}`}
                oncontextmenu={(ev) => openWbCtxMenu("row", r, ev)}
              >{r + 1}</th>
              {#each Array.from({ length: visibleColCount }, (_, c) => c) as c (c)}
                {@const cell = cellsMap[`${r},${c}`]}
                {@const isSel = r >= Math.min(selectedRow, selEndRow) && r <= Math.max(selectedRow, selEndRow) && c >= Math.min(selectedCol, selEndCol) && c <= Math.max(selectedCol, selEndCol)}
                {@const condBg = cellCondBg(r, c, cell)}
                {@const cmt = cellHasComment(r, c)}
                {@const prot = cellIsProtected(r, c)}
                <td
                  class:nk-wb-selected={isSel}
                  style={`${condBg ? `background:${condBg};color:#0f172a;` : (cell?.style?.bg_color ? `background:${cell.style.bg_color};` : "")}${cell?.style?.bold ? "font-weight:700;" : ""}`}
                  data-protected={prot ? "1" : "0"}
                  data-has-comment={cmt ? "1" : "0"}
                >
                  <button
                    type="button"
                    class="nk-wb-cell-btn"
                    style={cell?.style?.wrap ? "white-space:normal;" : ""}
                    data-testid={`wb-cell-${cellAddr(r, c)}`}
                    aria-label={`${cellAddr(r, c)} ${cell?.display_text ?? ""}`}
                    title={cmt ?? undefined}
                    onclick={(e) => selectCell(r, c, e.shiftKey)}
                    ondblclick={() => {
                      selectCell(r, c, false);
                      if (canWrite) {
                        formulaInputEl?.focus();
                        formulaInputEl?.select();
                      }
                    }}
                  >
                    {cell?.display_text ?? ""}{#if cmt} *{/if}
                  </button>
                </td>
              {/each}
            </tr>
          {/if}
        {/each}
      </tbody>
    </table>
    <div class="nk-wb-expand-bar">
      <button
        type="button"
        class="nk-btn-ghost nk-wb-mini-btn"
        disabled={visibleRowCount >= MAX_VISIBLE_ROWS}
        data-testid="wb-add-rows-btn"
        onclick={() => (extraRows = Math.min(MAX_VISIBLE_ROWS, extraRows + 10))}
      >
        {ft("workbooks.grid.add_rows_btn")}
      </button>
      <button
        type="button"
        class="nk-btn-ghost nk-wb-mini-btn"
        disabled={visibleColCount >= MAX_VISIBLE_COLS}
        data-testid="wb-add-cols-btn"
        onclick={() => (extraCols = Math.min(MAX_VISIBLE_COLS, extraCols + 4))}
      >
        {ft("workbooks.grid.add_cols_btn")}
      </button>
    </div>
  </div>

  {#if canWrite && wbCtxMenu?.kind === "row"}
    {@const ctxRow = wbCtxMenu.index}
    <div
      bind:this={wbCtxMenuEl}
      class="nk-wb-ctx-menu liquid-glass-menu nk-popover-card"
      role="menu"
      tabindex="-1"
      aria-label={ft("workbooks.ctx.row_menu")}
      style={`left:${wbCtxMenu.x}px;top:${wbCtxMenu.y}px;`}
      data-testid="wb-row-ctx-menu"
      oncontextmenu={(ev) => ev.preventDefault()}
    >
      <button
        type="button"
        role="menuitem"
        class="nk-wb-ctx-item"
        disabled={busy}
        data-testid="wb-row-ctx-insert"
        onclick={() => handleCtxInsertRow(ctxRow)}
      >
        <Icon name="plus" size={14} />
        <span>{ft("workbooks.ops.insert_row")}</span>
      </button>
      <button
        type="button"
        role="menuitem"
        class="nk-wb-ctx-item"
        disabled={busy}
        data-testid="wb-row-ctx-hide"
        onclick={() => handleCtxHideRow(ctxRow)}
      >
        <Icon name="eye-off" size={14} />
        <span>{ft("workbooks.fmt.hide_row")}</span>
      </button>
      <div class="nk-wb-ctx-divider" role="separator"></div>
      <button
        type="button"
        role="menuitem"
        class="nk-wb-ctx-item is-danger"
        disabled={busy}
        data-testid="wb-row-ctx-delete"
        onclick={() => handleCtxDeleteRow(ctxRow)}
      >
        <Icon name="trash" size={14} />
        <span>{ft("workbooks.ops.delete_row")}</span>
      </button>
    </div>
  {:else if canWrite && wbCtxMenu?.kind === "col"}
    {@const ctxCol = wbCtxMenu.index}
    <div
      bind:this={wbCtxMenuEl}
      class="nk-wb-ctx-menu liquid-glass-menu nk-popover-card"
      role="menu"
      tabindex="-1"
      aria-label={ft("workbooks.ctx.col_menu")}
      style={`left:${wbCtxMenu.x}px;top:${wbCtxMenu.y}px;`}
      data-testid="wb-col-ctx-menu"
      oncontextmenu={(ev) => ev.preventDefault()}
    >
      <button
        type="button"
        role="menuitem"
        class="nk-wb-ctx-item"
        disabled={busy}
        data-testid="wb-col-ctx-insert"
        onclick={() => handleCtxInsertCol(ctxCol)}
      >
        <Icon name="plus" size={14} />
        <span>{ft("workbooks.ops.insert_col")}</span>
      </button>
      <div class="nk-wb-ctx-divider" role="separator"></div>
      <button
        type="button"
        role="menuitem"
        class="nk-wb-ctx-item is-danger"
        disabled={busy}
        data-testid="wb-col-ctx-delete"
        onclick={() => handleCtxDeleteCol(ctxCol)}
      >
        <Icon name="trash" size={14} />
        <span>{ft("workbooks.ops.delete_col")}</span>
      </button>
    </div>
  {/if}

  <!-- SINGLE-ROW BOTTOM SHEET BAR (Excel / Feishu Style) -->
  {#if detail}
    <footer class="nk-wb-sheetbar" data-testid="wb-sheet-bar">
      <div class="nk-wb-sheet-tabs">
        {#if canWrite}
          <button
            type="button"
            class="nk-icon-btn nk-icon-btn--sm"
            aria-label={ft("workbooks.sheets.add")}
            title={ft("workbooks.sheets.add")}
            data-testid="wb-add-sheet-btn"
            disabled={busy}
            onclick={() => void handleAddSheet()}
          >
            <Icon name="plus" size={15} />
          </button>
        {/if}

        {#each detail.sheets as s (s.sheet_uid)}
          <button
            type="button"
            class="nk-wb-sheet-tab liquid-glass-chip"
            class:is-active={activeSheetUid === s.sheet_uid}
            style={s.tab_color ? `border-bottom: 2px solid ${s.tab_color};` : ""}
            data-testid={`wb-sheet-tab-${s.sheet_uid}`}
            data-sheet-name={s.name}
            onclick={() => void switchSheet(s.sheet_uid)}
          >
            <span>{s.name}</span>
            {#if s.hidden}
              <span class="nk-badge nk-badge--muted">{ft("workbooks.sheets.hidden_badge")}</span>
            {/if}
          </button>
        {/each}

        {#if canWrite && activeSheetUid}
          <div class="nk-wb-sheet-menu-wrap" data-testid="wb-sheet-actions">
            <ActionMenu
              items={activeSheetMenuItems}
              label={ft("workbooks.sheet_actions_label")}
              triggerIcon="more-horizontal"
              align="left"
              compact={true}
              testid="wb-sheet-menu-btn"
            />
          </div>
        {/if}

        {#if sheetRenameOpen && canWrite && activeSheetUid}
          <form
            class="nk-wb-sheet-rename-inline"
            onsubmit={async (ev) => {
              await handleRenameSheet(ev);
              sheetRenameOpen = false;
            }}
          >
            <input
              class="nk-input nk-wb-sheet-rename-input"
              type="text"
              aria-label={ft("workbooks.sheets.rename_placeholder")}
              placeholder={ft("workbooks.sheets.rename_placeholder")}
              data-testid="wb-sheet-rename-input"
              bind:value={renameDraft}
            />
            <button type="submit" class="nk-button nk-button-primary nk-wb-mini-btn" disabled={busy} data-testid="wb-sheet-rename-btn">
              {ft("workbooks.sheets.rename")}
            </button>
            <button type="button" class="nk-btn-ghost nk-wb-mini-btn" onclick={() => (sheetRenameOpen = false)}>
              {ft("workbooks.sheets.cancel")}
            </button>
          </form>
        {/if}
      </div>

      <div class="nk-wb-sheet-status">
        {#if charts.length > 0}
          <button type="button" class="nk-btn-ghost nk-wb-mini-btn" onclick={() => (chartsDrawerOpen = true)}>
            {ft("workbooks.charts.title")} ({charts.length})
          </button>
        {/if}
        {#if pivots.length > 0}
          <button type="button" class="nk-btn-ghost nk-wb-mini-btn" onclick={() => (pivotDrawerOpen = true)}>
            {ft("workbooks.pivot.title")} ({pivots.length})
          </button>
        {/if}
      </div>
    </footer>
  {/if}

  <!-- Data Validation Configuration Dialog -->
  {#if validationConfigOpen}
    <div
      class="nk-wb-modal-scrim liquid-glass-scrim"
      role="dialog"
      aria-modal="true"
      aria-label={ft("workbooks.fmt.validate_title")}
      data-testid="wb-validation-popover"
    >
      <div class="nk-wb-modal liquid-glass liquid-glass--modal" use:liquidGlass>
        <div class="nk-row" style="justify-content: space-between; align-items: center; margin-bottom: 0.65rem;">
          <h3 style="margin: 0;">{ft("workbooks.fmt.validate_title")}</h3>
          <span class="nk-badge nk-badge--muted">{formatSelectionAddr()}</span>
        </div>
        <form class="nk-wb-pop-form" onsubmit={(ev) => void handleSaveListValidation(ev)}>
          <label style="display: flex; flex-direction: column; gap: 0.3rem; font-size: 0.84rem;">
            <span>{ft("workbooks.fmt.validate_options_label")}</span>
            <textarea
              class="nk-input"
              rows="3"
              aria-label={ft("workbooks.fmt.validate_options_label")}
              placeholder={ft("workbooks.fmt.validate_options_ph")}
              data-testid="wb-validation-options-input"
              bind:value={validationOptionsDraft}
            ></textarea>
          </label>
          <div class="nk-row" style="justify-content: space-between; gap: 0.45rem; margin-top: 0.4rem; flex-wrap: wrap;">
            <button
              type="button"
              class="nk-btn-ghost"
              disabled={busy}
              data-testid="wb-validation-clear-btn"
              onclick={() => void handleClearListValidation()}
            >
              {ft("workbooks.fmt.validate_clear")}
            </button>
            <div class="nk-row" style="gap: 0.45rem;">
              <button
                type="button"
                class="nk-btn-ghost"
                data-testid="wb-validation-cancel-btn"
                onclick={() => (validationConfigOpen = false)}
              >
                {ft("workbooks.sheets.cancel")}
              </button>
              <button
                type="submit"
                class="nk-button nk-button-primary"
                disabled={busy || !validationOptionsDraft.trim()}
                data-testid="wb-validation-save-btn"
              >
                {ft("workbooks.fmt.validate_save")}
              </button>
            </div>
          </div>
        </form>
      </div>
    </div>
  {/if}

  <!-- Protect Range Configuration Dialog -->
  {#if protectConfigOpen}
    <div
      class="nk-wb-modal-scrim liquid-glass-scrim"
      role="dialog"
      aria-modal="true"
      aria-label={ft("workbooks.fmt.protect_title")}
      data-testid="wb-protect-popover"
    >
      <div class="nk-wb-modal liquid-glass liquid-glass--modal" use:liquidGlass>
        <div class="nk-row" style="justify-content: space-between; align-items: center; margin-bottom: 0.65rem;">
          <h3 style="margin: 0;">{ft("workbooks.fmt.protect_title")}</h3>
          <span class="nk-badge nk-badge--muted">{formatSelectionAddr()}</span>
        </div>
        <form class="nk-wb-pop-form" onsubmit={(ev) => void handleSaveProtectRange(ev)}>
          <div style="display: flex; flex-direction: column; gap: 0.35rem; font-size: 0.84rem;">
            <span>{ft("workbooks.fmt.protect_allowed_label")}</span>
            <div
              class="nk-wb-subbox"
              style="max-height: 11rem; overflow-y: auto; display: flex; flex-direction: column; gap: 0.35rem;"
              data-testid="wb-protect-members-list"
            >
              {#if effectiveCurrentUserUid && !projectMembers.some((m) => m.subject_uid === effectiveCurrentUserUid)}
                <label class="nk-row" style="gap: 0.45rem; align-items: center;">
                  <input type="checkbox" checked={true} disabled={true} />
                  <span>{effectiveCurrentUserUid}</span>
                  <span class="nk-badge nk-badge--accent">{ft("workbooks.fmt.protect_self_badge")}</span>
                </label>
              {/if}
              {#each projectMembers as member (member.subject_uid)}
                {@const isSelf = member.subject_uid === effectiveCurrentUserUid}
                <label class="nk-row" style="gap: 0.45rem; align-items: center;">
                  <input
                    type="checkbox"
                    checked={isSelf || protectSelectedUids.includes(member.subject_uid)}
                    disabled={isSelf}
                    data-testid={`wb-protect-member-${member.subject_uid}`}
                    onchange={() => toggleProtectMemberUid(member.subject_uid)}
                  />
                  <span>{member.display_name || member.username || member.subject_uid}</span>
                  {#if isSelf}
                    <span class="nk-badge nk-badge--accent">{ft("workbooks.fmt.protect_self_badge")}</span>
                  {/if}
                </label>
              {/each}
            </div>
          </div>

          <input
            class="nk-input"
            type="text"
            aria-label={ft("workbooks.fmt.protect_extra_uids_ph")}
            placeholder={ft("workbooks.fmt.protect_extra_uids_ph")}
            data-testid="wb-protect-extra-uids-input"
            bind:value={protectExtraUidsDraft}
          />

          <label style="display: flex; flex-direction: column; gap: 0.25rem; font-size: 0.84rem;">
            <span>{ft("workbooks.fmt.protect_reason_label")}</span>
            <input
              class="nk-input"
              type="text"
              aria-label={ft("workbooks.fmt.protect_reason_label")}
              data-testid="wb-protect-reason-input"
              bind:value={protectReasonDraft}
            />
          </label>

          <div class="nk-row" style="justify-content: space-between; gap: 0.45rem; margin-top: 0.4rem; flex-wrap: wrap;">
            <button
              type="button"
              class="nk-btn-ghost"
              disabled={busy}
              data-testid="wb-protect-clear-btn"
              onclick={() => void handleClearProtectRange()}
            >
              {ft("workbooks.fmt.protect_clear")}
            </button>
            <div class="nk-row" style="gap: 0.45rem;">
              <button
                type="button"
                class="nk-btn-ghost"
                data-testid="wb-protect-cancel-btn"
                onclick={() => (protectConfigOpen = false)}
              >
                {ft("workbooks.sheets.cancel")}
              </button>
              <button
                type="submit"
                class="nk-button nk-button-primary"
                disabled={busy}
                data-testid="wb-protect-save-btn"
              >
                {ft("workbooks.fmt.protect_save")}
              </button>
            </div>
          </div>
        </form>
      </div>
    </div>
  {/if}

  <!-- Delete Sheet Confirmation Modal -->
  {#if deletePreview}
    <div class="nk-wb-modal-scrim liquid-glass-scrim" role="dialog" aria-modal="true" aria-label={ft("workbooks.sheets.delete_preview_title")} data-testid="wb-sheet-delete-modal">
      <div class="nk-wb-modal liquid-glass liquid-glass--modal" use:liquidGlass>
        <h3 style="margin: 0 0 0.5rem 0;">{ft("workbooks.sheets.delete_preview_title")}: {deletePreview.sheet_name}</h3>
        {#if !deletePreview.can_delete}
          <p class="nk-alert-error" data-testid="wb-sheet-delete-blocked">{ft("workbooks.error.last_visible_sheet")}</p>
        {:else if deletePreview.referencing_cells.length > 0}
          <p data-testid="wb-sheet-delete-refs-summary">
            {ft("workbooks.sheets.delete_refs_count", { count: String(deletePreview.referencing_cells.length) })}
          </p>
          <ul>
            {#each deletePreview.referencing_cells as r (r.sheet_uid + r.address)}
              <li>{r.sheet_name}!{r.address}: <code>{r.formula}</code></li>
            {/each}
          </ul>
        {:else}
          <p class="nk-muted">{ft("workbooks.sheets.delete_no_refs")}</p>
        {/if}
        <div class="nk-row" style="justify-content: flex-end; gap: 0.45rem; margin-top: 0.75rem;">
          <button type="button" class="nk-btn-ghost" data-testid="wb-sheet-delete-cancel-btn" onclick={() => (deletePreview = null)}>
            {ft("workbooks.sheets.cancel")}
          </button>
          {#if deletePreview.can_delete}
            <button type="button" class="nk-button nk-button-danger" data-testid="wb-sheet-delete-confirm-btn" disabled={busy} onclick={() => void handleConfirmDeleteSheet()}>
              {ft("workbooks.sheets.delete_confirm")}
            </button>
          {/if}
        </div>
      </div>
    </div>
  {/if}

  <!-- Delete Workbook Confirmation Modal -->
  {#if wbDeleteConfirmOpen && canWrite}
    <div
      class="nk-wb-modal-scrim liquid-glass-scrim"
      role="presentation"
      onclick={(ev) => {
        if (ev.target === ev.currentTarget && !busy) {
          closeWbDeleteConfirm();
        }
      }}
    >
      <div
        class="nk-wb-modal liquid-glass liquid-glass--modal"
        use:liquidGlass
        role="dialog"
        aria-modal="true"
        aria-label={ft("workbooks.delete_modal_title")}
        data-testid="wb-delete-confirm-modal"
      >
        <h3 style="margin: 0 0 0.5rem 0;">{ft("workbooks.delete_modal_title")}</h3>
        <p style="margin: 0 0 0.5rem 0;">
          {ft("workbooks.delete_modal_desc", {
            name: detail?.name ?? "",
            sheets: String(detail?.sheets.length ?? 1),
            cells: String(detail?.non_empty_cells ?? Object.keys(cellsMap).length),
          })}
        </p>
        <p class="nk-muted" style="margin: 0 0 0.75rem 0;">
          {ft("workbooks.delete_recycle_hint")}
        </p>
        {#if errorMsg}
          <p class="nk-alert-error" style="margin: 0 0 0.75rem 0;" data-testid="wb-delete-error">
            {errorMsg}
          </p>
        {/if}
        <div class="nk-row" style="justify-content: flex-end; gap: 0.45rem; margin-top: 0.75rem;">
          <button
            type="button"
            class="nk-btn-ghost"
            disabled={busy}
            data-testid="wb-delete-cancel-btn"
            onclick={closeWbDeleteConfirm}
          >
            {ft("workbooks.sheets.cancel")}
          </button>
          <button
            type="button"
            class="nk-button nk-button-danger"
            disabled={busy}
            data-testid="wb-delete-confirm-btn"
            onclick={() => void handleConfirmDeleteWorkbook()}
          >
            {ft("workbooks.delete_confirm_btn")}
          </button>
        </div>
      </div>
    </div>
  {/if}

  <!-- DRAWER 1: Charts & Images -->
  <SlideDrawer
    bind:open={chartsDrawerOpen}
    title={ft("workbooks.charts_drawer_title")}
    width="36rem"
    testid="wb-charts-drawer"
    closeLabel={ft("workbooks.close_versions")}
  >
    <WorkbookChartsPanel
      {charts}
      {images}
      {canWrite}
      {busy}
      {ft}
      onSaveChart={handleSaveChart}
      onDeleteChart={handleDeleteChart}
      onAddImage={handleAddImage}
    />
  </SlideDrawer>

  <!-- DRAWER 2: Pivot Tables -->
  <SlideDrawer
    bind:open={pivotDrawerOpen}
    title={ft("workbooks.pivot_drawer_title")}
    width="36rem"
    testid="wb-pivot-drawer"
    closeLabel={ft("workbooks.close_versions")}
  >
    <WorkbookPivotPanel
      {pivots}
      {canWrite}
      {busy}
      {ft}
      onSavePivot={handleSavePivot}
      onDeletePivot={handleDeletePivot}
      onRefreshPivots={loadPivots}
    />
  </SlideDrawer>

  <!-- DRAWER 3: Named Ranges, Cell Comments, Range Comments & Trace -->
  <SlideDrawer
    bind:open={refsDrawerOpen}
    title={ft("workbooks.refs_drawer_title")}
    width="30rem"
    testid="wb-refs-drawer"
    closeLabel={ft("workbooks.close_versions")}
  >
    <div class="nk-wb-drawer-stack">
      {#if canWrite}
        <div class="nk-wb-drawer-card">
          <div class="nk-wb-drawer-sec-title">{ft("workbooks.fmt.add_comment")} ({formatSelectionAddr()})</div>
          <form class="nk-row" style="gap: 0.35rem;" onsubmit={handleAddComment} data-testid="wb-comment-form">
            <input class="nk-input" style="flex: 1;" type="text" aria-label={ft("workbooks.fmt.comment_placeholder")} placeholder={ft("workbooks.fmt.comment_placeholder")} data-testid="wb-comment-input" bind:value={commentDraft} />
            <button type="submit" class="nk-button nk-button-primary" disabled={busy || !commentDraft.trim()} data-testid="wb-add-comment-btn">
              {ft("workbooks.fmt.add_comment")}
            </button>
          </form>
        </div>

        <div class="nk-wb-drawer-card">
          <div class="nk-wb-drawer-sec-title">{ft("workbooks.print.add_range_comment")}</div>
          <form class="nk-row" style="gap: 0.35rem;" onsubmit={handleAddRangeComment}>
            <input class="nk-input" style="flex: 1;" type="text" aria-label={ft("workbooks.print.range_comment_ph")} placeholder={ft("workbooks.print.range_comment_ph")} data-testid="wb-range-comment-input" bind:value={rangeCommentDraft} />
            <button type="submit" class="nk-button" disabled={busy} data-testid="wb-range-comment-btn">
              {ft("workbooks.print.add_range_comment")}
            </button>
          </form>
          {#if rangeComments.length > 0}
            <div class="nk-row" style="gap: 0.35rem; flex-wrap: wrap; margin-top: 0.5rem;" data-testid="wb-range-comments-list">
              {#each rangeComments as rc (rc.comment_uid)}
                <span class="nk-badge nk-badge--muted">
                  [{rc.range_a1}] {rc.body}{#if rc.stale} ({ft("workbooks.print.stale_anchor")}){/if}
                </span>
              {/each}
            </div>
          {/if}
        </div>

        <div class="nk-wb-drawer-card">
          <div class="nk-wb-drawer-sec-title">{ft("workbooks.refs.save_name")}</div>
          <form class="nk-wb-pop-form" onsubmit={handleSaveNamedRange}>
            <input class="nk-input" type="text" aria-label={ft("workbooks.refs.name_placeholder")} placeholder={ft("workbooks.refs.name_placeholder")} data-testid="wb-nr-name-input" bind:value={namedRangeName} />
            <input class="nk-input" type="text" aria-label={ft("workbooks.refs.expr_placeholder")} placeholder={ft("workbooks.refs.expr_placeholder")} data-testid="wb-nr-expr-input" bind:value={namedRangeExpr} />
            <div class="nk-row" style="gap: 0.4rem;">
              <button type="submit" class="nk-button nk-button-primary" disabled={busy} data-testid="wb-nr-save-btn">
                {ft("workbooks.refs.save_name")}
              </button>
              <button type="button" class="nk-button" disabled={busy} onclick={() => void handleTraceCell()}>
                {ft("workbooks.refs.trace")}
              </button>
            </div>
          </form>
          {#if namedRanges.length > 0}
            <div class="nk-row" style="gap: 0.35rem; flex-wrap: wrap; margin-top: 0.5rem;" data-testid="wb-nr-list">
              {#each namedRanges as nr (nr.name)}
                <span class="nk-badge nk-badge--muted" data-testid={`wb-nr-chip-${nr.name}`}>
                  {nr.name}={nr.ref_expr}
                  <button
                    type="button"
                    class="nk-btn-ghost"
                    style="padding: 0 0.25rem; margin-left: 0.25rem; font-size: 0.75rem;"
                    data-testid={`wb-nr-del-${nr.name}`}
                    onclick={() => void handleDeleteNamedRange(nr.name)}
                  >
                    {ft("workbooks.refs.delete_name")}
                  </button>
                </span>
              {/each}
            </div>
          {/if}
          {#if traceResult}
            <div class="nk-badge nk-badge--accent" style="margin-top: 0.5rem;" data-testid="wb-trace-summary">
              {ft("workbooks.refs.trace_summary", {
                precedents: traceResult.precedents.join(", ") || "-",
                dependents: traceResult.dependents.join(", ") || "-",
              })}
            </div>
          {/if}
        </div>
      {/if}
    </div>
  </SlideDrawer>

  <!-- DRAWER 4: Import / Export / Print / Background Jobs -->
  <SlideDrawer
    bind:open={ioDrawerOpen}
    title={ft("workbooks.io_drawer_title")}
    width="34rem"
    testid="wb-io-drawer"
    closeLabel={ft("workbooks.close_versions")}
  >
    <div class="nk-wb-drawer-stack">
      <div class="nk-wb-drawer-card">
        <div class="nk-wb-drawer-sec-title">{ft("workbooks.print.preview")} & PDF</div>
        <div class="nk-row" style="gap: 0.4rem; flex-wrap: wrap;">
          <input class="nk-input" style="max-width: 9rem;" type="text" aria-label={ft("workbooks.print.area_ph")} placeholder={ft("workbooks.print.area_ph")} data-testid="wb-print-area-input" bind:value={printArea} />
          <button type="button" class="nk-button" disabled={busy} data-testid="wb-print-preview-btn" onclick={() => void handlePrintPreview()}>
            {ft("workbooks.print.preview")}
          </button>
          <a class="nk-button" href={pdfExportUrl()} download data-testid="wb-export-pdf-link">
            {ft("workbooks.print.export_pdf")}
          </a>
        </div>
        {#if printPreview}
          <div class="nk-wb-subbox" style="margin-top: 0.5rem;" data-testid="wb-print-preview-panel">
            <div class="nk-badge nk-badge--muted" style="margin-bottom: 0.35rem;">
              {ft("workbooks.print.pages_badge", { pages: String(printPreview.page_count), area: printPreview.print_area })}
            </div>
            {#each printPreview.layout.pages as pg (pg.page_no)}
              <pre style="margin: 0.2rem 0; font-size: 0.78rem; white-space: pre-wrap;">{pg.lines.map((l) => l.text).join("\n")}</pre>
            {/each}
          </div>
        {/if}
      </div>

      <div class="nk-wb-drawer-card">
        <div class="nk-wb-drawer-sec-title">CSV</div>
        <div style="display: flex; flex-direction: column; gap: 0.3rem; margin-bottom: 0.45rem;">
          <label style="font-size: 0.8rem; color: var(--nk-text-muted);" for="wb-csv-file-input-el">
            {ft("workbooks.csv.file_label")}
          </label>
          <input
            id="wb-csv-file-input-el"
            type="file"
            accept=".csv,.tsv,text/csv,text/plain"
            aria-label={ft("workbooks.csv.file_label")}
            data-testid="wb-csv-file-input"
            bind:this={csvFileInputEl}
            onchange={(e) => void handleCsvFileChange(e)}
          />
          {#if csvFileBytes && csvFileName}
            <span class="nk-badge nk-badge--muted" data-testid="wb-csv-file-badge">
              {ft("workbooks.csv.file_loaded", { name: csvFileName, bytes: String(csvFileBytes.byteLength) })}
            </span>
          {/if}
        </div>
        <textarea
          class="nk-input"
          rows="3"
          style="width: 100%; font-size: 0.82rem; margin-bottom: 0.45rem;"
          aria-label={ft("workbooks.csv.input_ph")}
          placeholder={ft("workbooks.csv.input_ph")}
          data-testid="wb-csv-input"
          bind:value={csvInput}
          oninput={() => {
            if (csvFileBytes) {
              csvFileBytes = null;
              csvFileName = "";
              if (csvFileInputEl) csvFileInputEl.value = "";
            }
          }}
        ></textarea>
        <div class="nk-row" style="gap: 0.35rem; flex-wrap: wrap;">
          <button type="button" class="nk-button" disabled={busy || !hasCsvPayload} data-testid="wb-csv-preview-btn" onclick={() => void handleCsvPreview()}>
            {ft("workbooks.csv.preview")}
          </button>
          <button type="button" class="nk-button" data-testid="wb-csv-cancel-btn" onclick={handleCsvCancel}>
            {ft("workbooks.csv.cancel")}
          </button>
          {#if canWrite}
            <button type="button" class="nk-button nk-button-primary" disabled={busy || !hasCsvPayload} data-testid="wb-csv-import-btn" onclick={() => void handleCsvImport()}>
              {ft("workbooks.csv.import")}
            </button>
          {/if}
          <a class="nk-button" href={csvExportUrl()} download data-testid="wb-csv-export-link">
            {ft("workbooks.csv.export")}
          </a>
        </div>
        {#if csvPreview}
          <div class="nk-wb-subbox" style="margin-top: 0.5rem;" data-testid="wb-csv-preview-panel">
            <div class="nk-badge nk-badge--muted" style="margin-bottom: 0.35rem;">
              {csvPreview.detected_encoding} ({csvPreview.total_rows})
            </div>
            <pre style="margin: 0; font-size: 0.78rem; white-space: pre-wrap;">{csvPreview.preview_rows.map((r) => r.join(" | ")).join("\n")}</pre>
          </div>
        {/if}
      </div>

      <div class="nk-wb-drawer-card">
        <div class="nk-wb-drawer-sec-title">XLSX & {ft("workbooks.jobs.recalc_btn")}</div>
        <div class="nk-wb-pop-form">
          <input type="file" accept=".xlsx" aria-label={ft("workbooks.xlsx.file_label")} data-testid="wb-xlsx-file-input" onchange={(e) => void handleXlsxFileChange(e)} />
          <div class="nk-row" style="gap: 0.35rem; flex-wrap: wrap;">
            <button type="button" class="nk-button" disabled={busy || !xlsxFileBase64} data-testid="wb-xlsx-inspect-btn" onclick={() => void handleXlsxInspect()}>
              {ft("workbooks.xlsx.inspect_btn")}
            </button>
            {#if canWrite}
              <button type="button" class="nk-button nk-button-primary" disabled={busy || !xlsxFileBase64} data-testid="wb-xlsx-import-btn" onclick={() => void handleXlsxImportCopy()}>
                {ft("workbooks.xlsx.import_btn")}
              </button>
            {/if}
            <a class="nk-button" href={xlsxExportUrl()} download data-testid="wb-xlsx-export-link">
              {ft("workbooks.xlsx.export_btn")}
            </a>
          </div>
          <div class="nk-row" style="gap: 0.35rem; flex-wrap: wrap; padding-top: 0.45rem; border-top: 1px solid var(--nk-hairline, var(--nk-border));">
            <button type="button" class="nk-button" disabled={busy} data-testid="wb-bg-recalc-btn" onclick={() => void handleEnqueueBgJob("recalc")}>
              {ft("workbooks.jobs.recalc_btn")}
            </button>
            <button type="button" class="nk-button" disabled={busy} data-testid="wb-bg-xlsx-btn" onclick={() => void handleEnqueueBgJob("export_xlsx")}>
              {ft("workbooks.jobs.export_xlsx_btn")}
            </button>
            <button type="button" class="nk-button" disabled={busy} data-testid="wb-bg-pdf-btn" onclick={() => void handleEnqueueBgJob("export_pdf")}>
              {ft("workbooks.jobs.export_pdf_btn")}
            </button>
          </div>
          {#if bgJob}
            <div class="nk-row" style="gap: 0.4rem; align-items: center;" data-testid="wb-bg-job-status" data-job-id={bgJob.job_id}>
              <span class="nk-badge nk-badge--accent">{bgJob.job_kind}: {bgJob.status}</span>
              {#if bgJob.artifact_ready}
                <a class="nk-button nk-button-primary" href={bgJobArtifactUrl(bgJob.job_id)} download data-testid="wb-bg-artifact-link">
                  {ft("workbooks.jobs.download_artifact")}
                </a>
              {/if}
            </div>
          {/if}
          {#if xlsxReport}
            <div class="nk-wb-subbox" data-testid="wb-xlsx-report-panel">
              <div class="nk-row" style="gap: 0.35rem; flex-wrap: wrap; margin-bottom: 0.35rem;">
                <strong>{ft("workbooks.xlsx.report_title")}</strong>
                <span class="nk-badge nk-badge--muted" data-testid="wb-xlsx-mode-badge">
                  {xlsxReport.recommended_mode === "read_only_preview" ? ft("workbooks.xlsx.mode_readonly") : ft("workbooks.xlsx.mode_editable")}
                </span>
                <span class="nk-badge nk-badge--muted" data-testid="wb-xlsx-sha-badge">
                  {ft("workbooks.xlsx.sha_label", { sha: xlsxReport.original_sha256.slice(0, 12) })}
                </span>
                <span class="nk-badge nk-badge--muted" data-testid="wb-xlsx-findings-badge">
                  {ft("workbooks.xlsx.findings_count", { count: String(xlsxReport.findings.length) })}
                </span>
              </div>
              {#if xlsxReport.findings.length > 0}
                <ul style="margin: 0; padding-left: 1.1rem; font-size: 0.8rem;" data-testid="wb-xlsx-findings-list">
                  {#each xlsxReport.findings as f, idx (idx)}
                    <li>[{f.kind}] {f.location} ({f.impact}): {f.detail}</li>
                  {/each}
                </ul>
              {/if}
            </div>
          {/if}
        </div>
      </div>
    </div>
  </SlideDrawer>

  <!-- DRAWER 5: Workbook Info & Version History (houses technical badges out of main header!) -->
  <SlideDrawer
    bind:open={showVersions}
    title={ft("workbooks.info_drawer_title")}
    subtitle={detail?.name ?? ""}
    width="28rem"
    testid="wb-versions-panel"
    closeLabel={ft("workbooks.close_versions")}
  >
    <div class="nk-wb-drawer-stack">
      {#if detail}
        <div class="nk-wb-drawer-card">
          <div class="nk-row" style="gap: 0.35rem; flex-wrap: wrap; margin-bottom: 0.45rem;">
            <span class="nk-badge nk-badge--muted" data-testid="wb-version-badge">
              {ft("workbooks.version", { version: String(detail.current_version) })}
            </span>
            <span class="nk-badge nk-badge--muted" data-testid="wb-date-system-badge">
              {ft("workbooks.date_system", { system: detail.date_system })}
            </span>
            <span class="nk-badge nk-badge--muted" data-testid="wb-wasm-status">
              {wasmVersion !== null
                ? ft("workbooks.wasm_ready", { version: String(wasmVersion) })
                : ft("workbooks.wasm_loading")}
            </span>
            <span class="nk-badge nk-badge--muted" data-testid="wb-lease-status">
              {#if leaseToken}
                {ft("workbooks.lease_held")}
              {:else if lockedByOther}
                {ft("workbooks.lease_locked_by")}
              {:else}
                {ft("workbooks.lease_readonly")}
              {/if}
            </span>
          </div>
          <div class="nk-muted" style="font-size: 0.82rem;" data-testid="wb-chunks-stat">
            {ft("workbooks.chunks_stat", {
              active: String(detail.chunk_count),
              cells: String(detail.non_empty_cells),
            })}
          </div>
        </div>
      {/if}

      <div class="nk-wb-drawer-card">
        <div class="nk-wb-drawer-sec-title">{ft("workbooks.versions_title")}</div>
        <div style="display: flex; flex-direction: column; gap: 0.45rem;">
          {#each versions as v (v.version_uid)}
            <div class="nk-row" style="justify-content: space-between; gap: 0.4rem;" data-testid={`wb-version-row-${v.version}`}>
              <span style="font-size: 0.84rem;">v{v.version} {v.label ? `(${v.label})` : ""} · {v.dataset_hash.slice(0, 10)}</span>
              {#if canWrite}
                <button
                  type="button"
                  class="nk-button nk-wb-mini-btn"
                  data-testid={`wb-restore-v-${v.version}`}
                  disabled={busy}
                  onclick={() => void restoreVersion(v.version)}
                >
                  {ft("workbooks.restore_btn")}
                </button>
              {/if}
            </div>
          {/each}
        </div>
      </div>
    </div>
  </SlideDrawer>
</section>

<style>
  .nk-workbook-shell {
    display: flex;
    flex-direction: column;
    min-height: calc(100dvh - 196px);
    padding: 0;
    overflow: visible;
  }

  .nk-wb-fullscreen {
    position: fixed;
    inset: 0;
    z-index: 120;
    margin: 0;
    border-radius: 0;
    min-height: 100dvh;
    background: var(--nk-surface-elevated);
    backdrop-filter: blur(22px) saturate(150%);
    -webkit-backdrop-filter: blur(22px) saturate(150%);
  }

  .nk-wb-topbar {
    position: relative;
    z-index: 30;
    padding: 0.45rem 0.85rem;
    min-height: 46px;
    border-bottom: 1px solid var(--nk-hairline, var(--nk-border));
    gap: 0.5rem;
  }

  .nk-wb-head-left,
  .nk-wb-head-right {
    display: flex;
    align-items: center;
    gap: 0.35rem;
    flex-wrap: wrap;
  }

  .nk-wb-back-btn {
    padding: 0.28rem 0.55rem;
    font-size: 0.83rem;
    gap: 0.2rem;
  }

  .nk-wb-title {
    margin: 0;
    font-size: 0.96rem;
    font-weight: 650;
    color: var(--nk-text);
  }

  .nk-wb-top-btn {
    padding: 0.28rem 0.55rem;
    font-size: 0.82rem;
    gap: 0.3rem;
  }

  .nk-wb-vsep {
    width: 1px;
    height: 16px;
    background: var(--nk-hairline, var(--nk-border));
    margin: 0 0.1rem;
  }

  .nk-wb-formatbar {
    position: relative;
    z-index: 20;
    padding: 0.28rem 0.85rem;
    min-height: 38px;
    border-bottom: 1px solid var(--nk-hairline, var(--nk-border));
    gap: 0.35rem;
  }

  .nk-wb-fmt-left {
    display: flex;
    align-items: center;
    gap: 0.2rem;
    flex-wrap: wrap;
  }

  .nk-wb-mini-btn {
    padding: 0.22rem 0.5rem;
    font-size: 0.8rem;
    gap: 0.25rem;
  }

  .nk-wb-compact-select {
    width: auto;
    padding: 0.22rem 0.45rem;
    font-size: 0.8rem;
  }

  .nk-wb-formulabar {
    position: relative;
    z-index: 10;
    display: flex;
    align-items: center;
    gap: 0.4rem;
    padding: 0.32rem 0.95rem;
    border-bottom: 1px solid var(--nk-hairline, var(--nk-border));
    background: var(--nk-surface-subtle);
  }

  .nk-wb-namebox-form {
    display: flex;
  }

  .nk-wb-namebox {
    width: 5.5rem;
    padding: 0.22rem 0.45rem;
    font-size: 0.82rem;
    font-variant-numeric: tabular-nums;
    text-align: center;
  }

  .nk-wb-fx-badge {
    font-size: 0.78rem;
    font-weight: 600;
    color: var(--nk-text-muted);
    white-space: nowrap;
  }

  .nk-wb-fx-form {
    flex: 1 1 auto;
    display: flex;
    align-items: center;
    gap: 0.4rem;
    min-width: 0;
  }

  .nk-wb-fx-input {
    flex: 1 1 auto;
    min-width: 0;
    padding: 0.26rem 0.55rem;
    font: inherit;
    font-size: 0.85rem;
    border: 1px solid var(--nk-hairline, var(--nk-border));
    border-radius: 8px;
    background: var(--nk-surface-subtle);
    color: var(--nk-text);
  }

  .nk-wb-fx-input:focus {
    outline: none;
    border-color: var(--nk-accent);
  }

  .nk-wb-apply-btn {
    padding: 0.26rem 0.65rem;
    font-size: 0.8rem;
  }

  .nk-wb-banner {
    margin: 0;
    border-radius: 0;
    border-left: none;
    border-right: none;
    border-top: none;
    padding: 0.4rem 0.95rem;
    display: flex;
    align-items: center;
    justify-content: space-between;
    font-size: 0.84rem;
  }

  .nk-wb-ai-dock {
    padding: 0.65rem 0.95rem;
    border-bottom: 1px solid var(--nk-hairline, var(--nk-border));
    background: var(--nk-surface-subtle);
  }

  .nk-wb-grid-wrap {
    position: relative;
    z-index: 1;
    flex: 1 1 auto;
    overflow: auto;
    min-height: clamp(340px, calc(100dvh - 335px), 820px);
    background: transparent;
  }

  .nk-wb-grid {
    width: 100%;
    border-collapse: collapse;
    table-layout: fixed;
  }

  .nk-wb-grid th,
  .nk-wb-grid td {
    border-right: 1px solid var(--nk-hairline, var(--nk-border));
    border-bottom: 1px solid var(--nk-hairline, var(--nk-border));
    padding: 0;
    min-width: 6.5rem;
    height: 2.25rem;
  }

  .nk-wb-grid thead th {
    background: color-mix(in srgb, var(--nk-surface-elevated) 52%, transparent);
    backdrop-filter: blur(14px) saturate(140%);
    -webkit-backdrop-filter: blur(14px) saturate(140%);
    color: var(--nk-text-muted);
    font-size: 0.78rem;
    font-weight: 600;
    position: sticky;
    top: 0;
    z-index: 2;
  }

  .nk-wb-corner,
  .nk-wb-rowhdr {
    width: 2.75rem;
    min-width: 2.75rem;
    text-align: center;
    background: var(--nk-surface-subtle);
    color: var(--nk-text-muted);
    font-size: 0.78rem;
    font-weight: 500;
    font-variant-numeric: tabular-nums;
  }

  .nk-wb-cell-btn {
    width: 100%;
    height: 100%;
    border: 0;
    background: transparent;
    text-align: left;
    padding: 0.2rem 0.5rem;
    cursor: cell;
    color: inherit;
    font: inherit;
    font-size: 0.86rem;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .nk-wb-selected {
    outline: 2px solid var(--nk-accent);
    outline-offset: -2px;
    background: var(--nk-accent-soft);
  }

  .nk-wb-sheetbar {
    position: relative;
    z-index: 15;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.5rem;
    padding: 0.36rem 0.9rem;
    border-top: 1px solid var(--nk-hairline, var(--nk-border));
    background: transparent;
    flex-wrap: wrap;
  }

  .nk-wb-sheet-tabs {
    display: flex;
    align-items: center;
    gap: 0.25rem;
    flex-wrap: wrap;
  }

  .nk-wb-sheet-tab {
    font: inherit;
    display: inline-flex;
    align-items: center;
    gap: 0.3rem;
    padding: 0.28rem 0.7rem;
    border-radius: 999px;
    color: var(--nk-text-muted);
    font-size: 0.82rem;
    font-weight: 500;
    cursor: pointer;
    transition: background 120ms ease, color 120ms ease;
  }

  .nk-wb-sheet-tab:hover {
    background: var(--nk-surface-hover);
    color: var(--nk-text);
  }

  .nk-wb-sheet-tab.is-active {
    background: var(--nk-accent-soft);
    color: var(--nk-accent);
    border-color: color-mix(in srgb, var(--nk-accent) 40%, transparent);
    font-weight: 600;
  }

  .nk-wb-sheet-menu-wrap {
    display: inline-flex;
    align-items: center;
  }

  .nk-wb-sheet-rename-inline {
    display: inline-flex;
    align-items: center;
    gap: 0.25rem;
  }

  .nk-wb-sheet-rename-input {
    width: 9rem;
    padding: 0.2rem 0.45rem;
    font-size: 0.8rem;
  }

  .nk-wb-sheet-status {
    display: flex;
    align-items: center;
    gap: 0.3rem;
  }

  .nk-wb-pop-form {
    display: flex;
    flex-direction: column;
    gap: 0.55rem;
  }

  .nk-wb-drawer-stack {
    display: flex;
    flex-direction: column;
    gap: 0.85rem;
  }

  .nk-wb-drawer-card {
    padding: 0.75rem;
    border: 1px solid var(--nk-hairline, var(--nk-border));
    border-radius: 12px;
    background: var(--nk-surface-subtle);
  }

  .nk-wb-drawer-sec-title {
    font-size: 0.84rem;
    font-weight: 650;
    margin-bottom: 0.45rem;
    color: var(--nk-text);
  }

  .nk-wb-subbox {
    padding: 0.55rem 0.65rem;
    border: 1px solid var(--nk-hairline, var(--nk-border));
    border-radius: 10px;
    background: transparent;
  }

  .nk-wb-modal-scrim {
    position: fixed;
    inset: 0;
    z-index: 130;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 1rem;
  }

  .nk-wb-modal {
    width: min(32rem, 100%);
    border-radius: var(--nk-radius-xl, 22px);
    padding: 1.15rem 1.3rem;
  }

  .nk-wb-expand-bar {
    display: flex;
    align-items: center;
    gap: 0.45rem;
    padding: 0.4rem 0.65rem;
    border-top: 1px solid var(--nk-hairline, var(--nk-border));
    background: var(--nk-surface-subtle);
  }

  .nk-wb-hdr-interactive {
    cursor: context-menu;
    user-select: none;
  }

  .nk-wb-ctx-menu {
    position: fixed;
    z-index: 140;
    min-width: 10.5rem;
    padding: 0.3rem;
    display: flex;
    flex-direction: column;
    gap: 0.08rem;
  }

  .nk-wb-ctx-divider {
    height: 1px;
    background: var(--nk-hairline, var(--nk-divider));
    margin: 0.24rem 0.2rem;
  }

  .nk-wb-ctx-item {
    font: inherit;
    width: 100%;
    display: flex;
    align-items: center;
    gap: 0.5rem;
    padding: 0.44rem 0.58rem;
    border: none;
    border-radius: 0.45rem;
    background: transparent;
    color: var(--nk-text);
    font-size: 0.84rem;
    font-weight: 450;
    line-height: 1.3;
    text-align: left;
    cursor: pointer;
    transition: background 120ms ease, color 120ms ease;
  }

  .nk-wb-ctx-item:hover:not(:disabled),
  .nk-wb-ctx-item:focus-visible:not(:disabled) {
    background: var(--nk-surface-hover);
  }

  .nk-wb-ctx-item:disabled {
    opacity: 0.45;
    cursor: not-allowed;
  }

  .nk-wb-ctx-item.is-danger {
    color: var(--nk-danger);
  }

  .nk-wb-ctx-item.is-danger:hover:not(:disabled),
  .nk-wb-ctx-item.is-danger:focus-visible:not(:disabled) {
    background: var(--nk-danger-bg);
  }
</style>

<script lang="ts">
  import { onDestroy, onMount, type Component } from "svelte";
  import { apiRequest, type ApiError } from "../api/client";
  import type { Locale, MessageCatalog, MessageParams } from "../i18n/index";
  import { formatFeatureMessage, loadFeatureCatalog } from "../i18n/feature";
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

  interface Props {
    t: Translator;
    locale?: Locale;
    projectUid: string;
    workbookUid: string;
    canWrite?: boolean;
    onBack: () => void;
  }

  let {
    t,
    locale = "zh-CN",
    projectUid,
    workbookUid,
    canWrite = true,
    onBack,
  }: Props = $props();

  let featCatalog = $state<MessageCatalog>({});
  $effect(() => {
    const loc = locale;
    void loadFeatureCatalog("workbooks", loc).then((cat) => {
      featCatalog = cat;
    });
  });

  function ft(id: string, params?: MessageParams): string {
    return formatFeatureMessage(locale, featCatalog, t, id, params);
  }

  const VISIBLE_ROWS = 16;
  const VISIBLE_COLS = 8;

  let detail = $state<WorkbookDetail | null>(null);
  let activeSheetUid = $state("");
  let cellsMap = $state<Record<string, StoredCell>>({});
  const sheetCellsCache = new Map<string, Record<string, StoredCell>>();
  let selectedRow = $state(0);
  let selectedCol = $state(0);
  let selEndRow = $state(0);
  let selEndCol = $state(0);
  let nameBoxInput = $state("A1");
  let copiedSelection = $state<{ sheet_uid: string; r1: number; c1: number; r2: number; c2: number } | null>(null);
  let findText = $state("");
  let replaceTextVal = $state("");
  let commentDraft = $state("");
  let formulaInput = $state("");
  let leaseToken = $state<string | null>(null);
  let leaseHeartbeatTimer: ReturnType<typeof setInterval> | null = null;
  let lockedByOther = $state(false);
  let wasmVersion = $state<number | null>(null);
  let fullscreen = $state(false);
  let zoomPct = $state(100);
  let showVersions = $state(false);
  let aiWorkbookOpsOpen = $state(false);
  let AiWorkbookOpsComp = $state<Component<any> | null>(null);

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
  let csvPreview = $state<{
    detected_encoding: string;
    delimiter: string;
    total_rows: number;
    preview_rows: string[][];
  } | null>(null);
  let csvWorker: Worker | null = null;
  let csvWorkerReqId = 1;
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
    void callWorker("init")
      .then((ver) => {
        wasmVersion = Number(ver);
      })
      .catch((err) => {
        errorMsg = err instanceof Error ? err.message : String(err);
      });
  }

  function stopWorker(): void {
    if (worker) {
      worker.terminate();
      worker = null;
      const cur = (window as unknown as { __nkWorkbookWorkersActive?: number }).__nkWorkbookWorkersActive ?? 1;
      (window as unknown as { __nkWorkbookWorkersActive?: number }).__nkWorkbookWorkersActive = Math.max(0, cur - 1);
    }
    pendingWorker.clear();
    cellsMap = {};
  }

  async function loadWorkbook(): Promise<void> {
    errorMsg = "";
    try {
      const res = await apiRequest<{
        workbook: WorkbookDetail;
        lease?: { holder_uid: string; is_self: boolean } | null;
      }>(`/api/v1/projects/${projectUid}/workbooks/${workbookUid}`);
      detail = res.workbook;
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
      await loadChunks(activeSheetUid);
    } catch (err) {
      const ae = err as ApiError;
      errorMsg = ae?.message ?? String(err);
    }
  }

  async function switchSheet(sheetUid: string): Promise<void> {
    activeSheetUid = sheetUid;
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
        `/api/v1/projects/${projectUid}/workbooks/${workbookUid}/sheets`,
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
        `/api/v1/projects/${projectUid}/workbooks/${workbookUid}/sheets/${activeSheetUid}/duplicate`,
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
        `/api/v1/projects/${projectUid}/workbooks/${workbookUid}/sheets/${activeSheetUid}`,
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
        `/api/v1/projects/${projectUid}/workbooks/${workbookUid}/sheets/${activeSheetUid}`,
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
        `/api/v1/projects/${projectUid}/workbooks/${workbookUid}/sheets/${sheetUid}`,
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
        `/api/v1/projects/${projectUid}/workbooks/${workbookUid}/sheets/reorder`,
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
      }>(`/api/v1/projects/${projectUid}/workbooks/${workbookUid}/sheets/${activeSheetUid}/delete-preview`);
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
        `/api/v1/projects/${projectUid}/workbooks/${workbookUid}/sheets/${targetUid}`,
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

  async function fetchSheetCellsMap(sheetUid: string): Promise<Record<string, StoredCell>> {
    const res = await apiRequest<{ chunks: WorkbookChunkDto[] }>(
      `/api/v1/projects/${projectUid}/workbooks/${workbookUid}/chunks?sheet_uid=${encodeURIComponent(sheetUid)}`,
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

  async function loadChunks(sheetUid: string): Promise<void> {
    if (!sheetUid) return;
    cellsMap = await fetchSheetCellsMap(sheetUid);
    syncFormulaBar(selectedRow, selectedCol);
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
      }>(`/api/v1/projects/${projectUid}/workbooks/${workbookUid}/ops`, {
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
        `/api/v1/projects/${projectUid}/workbooks/${workbookUid}/${kind}`,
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
    const dstR2 = Math.min(VISIBLE_ROWS - 1, Math.max(rng.r2 + 3, rng.r1 + 4));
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
        `/api/v1/projects/${projectUid}/workbooks/${workbookUid}/sheets/${activeSheetUid}/meta`,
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
      await apiRequest(`/api/v1/projects/${projectUid}/workbooks/${workbookUid}/cells`, {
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

  async function handleAddListValidation(): Promise<void> {
    const meta = activeSheetMeta();
    const next = [
      ...(meta.validations ?? []),
      { id: `val-${Date.now()}`, range: currentRangeObj(), kind: "list", options: ["Active", "Paused"] },
    ];
    await saveSheetMeta({ grid_meta: { validations: next } });
  }

  async function handleProtectCurrentRange(): Promise<void> {
    const meta = activeSheetMeta();
    const next = [
      ...(meta.protected_ranges ?? []),
      { id: `pr-${Date.now()}`, range: currentRangeObj(), allowed_user_uids: ["locked-owner-only"], reason: "Locked range" },
    ];
    await saveSheetMeta({ grid_meta: { protected_ranges: next } });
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

  async function acquireLease(): Promise<void> {
    if (!canWrite) return;
    errorMsg = "";
    try {
      const res = await apiRequest<{ lease: { lease_token: string } }>(
        `/api/v1/projects/${projectUid}/workbooks/${workbookUid}/lease`,
        { method: "POST", csrf: true },
      );
      leaseToken = res.lease.lease_token;
      lockedByOther = false;
    } catch (err) {
      const ae = err as ApiError;
      if (ae?.status === 423) {
        lockedByOther = true;
      }
      errorMsg = ae?.message ?? String(err);
    }
  }

  async function releaseLease(): Promise<void> {
    if (!leaseToken) return;
    const tok = leaseToken;
    leaseToken = null;
    try {
      await apiRequest(`/api/v1/projects/${projectUid}/workbooks/${workbookUid}/lease`, {
        method: "DELETE",
        csrf: true,
        body: { lease_token: tok },
      });
    } catch {
      // Best effort on unmount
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

  async function applyCellEdit(e: Event): Promise<void> {
    e.preventDefault();
    if (!detail || !activeSheetUid || !canWrite) return;
    if (!leaseToken) {
      await acquireLease();
      if (!leaseToken) return;
    }
    busy = true;
    errorMsg = "";
    infoMsg = "";
    try {
      const trimmed = formulaInput.trim();
      const key = `${selectedRow},${selectedCol}`;
      // Optimistically run WASM calc in browser worker for immediate feedback
      const previewMap = { ...cellsMap };
      if (!trimmed) {
        delete previewMap[key];
      } else {
        previewMap[key] = {
          raw: formulaInput,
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
      }>(`/api/v1/projects/${projectUid}/workbooks/${workbookUid}/cells`, {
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
              input: formulaInput,
            },
          ],
        },
      });
      await loadWorkbook();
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
        `/api/v1/projects/${projectUid}/workbooks/${workbookUid}/versions`,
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
        `/api/v1/projects/${projectUid}/workbooks/${workbookUid}/versions/${ver}/restore`,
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
        `/api/v1/projects/${projectUid}/workbooks/${workbookUid}/versions`,
      );
      versions = vRes.versions;
    } catch (err) {
      const ae = err as ApiError;
      errorMsg = ae?.message ?? String(err);
    } finally {
      busy = false;
    }
  }

  async function loadNamedRanges(): Promise<void> {
    try {
      const res = await apiRequest<{
        named_ranges: Array<{ name: string; scope_sheet_uid?: string | null; scope_sheet_name?: string | null; ref_expr: string }>;
      }>(`/api/v1/projects/${projectUid}/workbooks/${workbookUid}/named-ranges`);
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
      }>(`/api/v1/projects/${projectUid}/workbooks/${workbookUid}/named-ranges`, {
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
      }>(`/api/v1/projects/${projectUid}/workbooks/${workbookUid}/named-ranges`, {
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
        `/api/v1/projects/${projectUid}/workbooks/${workbookUid}/trace?sheet_uid=${encodeURIComponent(activeSheetUid)}&row=${selectedRow}&col=${selectedCol}`,
      );
    } catch (err) {
      const ae = err as ApiError;
      errorMsg = ae?.message ?? String(err);
    }
  }

  async function loadChartsAndImages(): Promise<void> {
    try {
      const [cRes, iRes] = await Promise.all([
        apiRequest<{ charts: ChartEvaluated[] }>(
          `/api/v1/projects/${projectUid}/workbooks/${workbookUid}/charts`,
        ),
        apiRequest<{ images: WorkbookImage[] }>(
          `/api/v1/projects/${projectUid}/workbooks/${workbookUid}/images`,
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
        `/api/v1/projects/${projectUid}/workbooks/${workbookUid}/charts`,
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
        `/api/v1/projects/${projectUid}/workbooks/${workbookUid}/charts/${chartUid}`,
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
        `/api/v1/projects/${projectUid}/workbooks/${workbookUid}/images`,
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

  async function loadPivots(): Promise<void> {
    try {
      const res = await apiRequest<{ pivots: PivotEvaluated[] }>(
        `/api/v1/projects/${projectUid}/workbooks/${workbookUid}/pivots`,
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
        `/api/v1/projects/${projectUid}/workbooks/${workbookUid}/pivots`,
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
        `/api/v1/projects/${projectUid}/workbooks/${workbookUid}/pivots/${pivotUid}`,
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

  async function loadRangeComments(): Promise<void> {
    if (!activeSheetUid) return;
    try {
      const res = await apiRequest<{
        range_comments: Array<{ comment_uid: string; range_a1: string; body: string; stale: boolean }>;
      }>(`/api/v1/projects/${projectUid}/workbooks/${workbookUid}/range-comments?sheet_uid=${encodeURIComponent(activeSheetUid)}`);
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
      }>(`/api/v1/projects/${projectUid}/workbooks/${workbookUid}/print-preview?${qs.toString()}`);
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
      }>(`/api/v1/projects/${projectUid}/workbooks/${workbookUid}/range-comments`, {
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
    return `/api/v1/projects/${projectUid}/workbooks/${workbookUid}/export/pdf?${qs.toString()}`;
  }

  function csvExportUrl(): string {
    const qs = new URLSearchParams({
      sheet_uid: activeSheetUid,
      encoding: "utf-8",
    });
    return `/api/v1/projects/${projectUid}/workbooks/${workbookUid}/export/csv?${qs.toString()}`;
  }

  function terminateCsvWorker(): void {
    if (!csvWorker) return;
    csvWorker.terminate();
    csvWorker = null;
    const win = window as unknown as { __nkCsvWorkersActive?: number };
    win.__nkCsvWorkersActive = Math.max(0, (win.__nkCsvWorkersActive ?? 1) - 1);
  }

  async function handleCsvPreview(): Promise<void> {
    if (!csvInput.trim()) return;
    errorMsg = "";
    if (!csvWorker) {
      csvWorker = new Worker(new URL("./csvPreview.worker.ts", import.meta.url), { type: "module" });
      const win = window as unknown as { __nkCsvWorkersActive?: number };
      win.__nkCsvWorkersActive = (win.__nkCsvWorkersActive ?? 0) + 1;
    }
    const id = csvWorkerReqId++;
    const bytes = new TextEncoder().encode(csvInput);
    const buffer = bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength);
    await new Promise<void>((resolve, reject) => {
      if (!csvWorker) {
        resolve();
        return;
      }
      csvWorker.onmessage = (
        ev: MessageEvent<{
          id: number;
          ok: boolean;
          result?: { detected_encoding: string; delimiter: string; total_rows: number; preview_rows: string[][] };
          error?: string;
        }>,
      ) => {
        if (ev.data.id !== id) return;
        if (ev.data.ok && ev.data.result) {
          csvPreview = ev.data.result;
          resolve();
        } else {
          errorMsg = ev.data.error ?? "CSV preview failed";
          reject(new Error(errorMsg));
        }
      };
      csvWorker.postMessage({ id, type: "preview", buffer }, [buffer]);
    }).catch(() => {
      // errorMsg already set
    });
  }

  function handleCsvCancel(): void {
    csvPreview = null;
    csvInput = "";
    terminateCsvWorker();
  }

  function utf8ToBase64(text: string): string {
    const bytes = new TextEncoder().encode(text);
    let bin = "";
    const step = 0x8000;
    for (let i = 0; i < bytes.length; i += step) {
      bin += String.fromCharCode(...bytes.subarray(i, i + step));
    }
    return btoa(bin);
  }

  async function handleCsvImport(): Promise<void> {
    if (!activeSheetUid || !csvInput.trim() || !(await ensureLease())) return;
    busy = true;
    errorMsg = "";
    try {
      const res = await apiRequest<{ workbook: WorkbookDetail }>(
        `/api/v1/projects/${projectUid}/workbooks/${workbookUid}/csv/import`,
        {
          method: "POST",
          csrf: true,
          body: {
            sheet_uid: activeSheetUid,
            csv_base64: utf8ToBase64(csvInput),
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
      const res = await apiRequest<{ workbook: WorkbookDetail }>(
        `/api/v1/projects/${projectUid}/workbooks/import/xlsx`,
        {
          method: "POST",
          csrf: true,
          body: { name: `${detail?.name ?? "XLSX"} Copy`, xlsx_base64: xlsxFileBase64 },
        },
      );
      detail = res.workbook;
      workbookUid = res.workbook.workbook_uid;
      activeSheetUid = res.workbook.active_sheet_uid;
      await loadChunks(activeSheetUid);
      await loadNamedRanges();
      infoMsg = `${res.workbook.name} (v${res.workbook.current_version})`;
    } catch (err) {
      errorMsg = (err as ApiError)?.message ?? String(err);
    } finally {
      busy = false;
    }
  }

  function xlsxExportUrl(): string {
    return `/api/v1/projects/${projectUid}/workbooks/${workbookUid}/export/xlsx`;
  }

  function bgJobArtifactUrl(jobId: string): string {
    return `/api/v1/projects/${projectUid}/workbooks/${workbookUid}/jobs/${jobId}/artifact`;
  }

  async function handleEnqueueBgJob(jobKind: "recalc" | "export_xlsx" | "export_pdf"): Promise<void> {
    if (!detail) return;
    busy = true;
    errorMsg = "";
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
      }>(`/api/v1/projects/${projectUid}/workbooks/${workbookUid}/jobs`, {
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
      bgJob = res.job;
      for (let i = 0; i < 30; i++) {
        if (bgJob.status === "succeeded" || bgJob.status === "dead_letter" || bgJob.status === "failed") break;
        await new Promise((r) => setTimeout(r, 80));
        const st = await apiRequest<{
          job: {
            job_id: string;
            status: string;
            job_kind: string;
            artifact_ready: boolean;
            artifact_ext?: string | null;
            last_error?: string | null;
          };
        }>(`/api/v1/projects/${projectUid}/workbooks/${workbookUid}/jobs/${res.job.job_id}`);
        bgJob = st.job;
      }
      if (jobKind === "recalc" && bgJob.status === "succeeded") {
        await loadWorkbook();
      }
    } catch (err) {
      errorMsg = (err as ApiError)?.message ?? String(err);
    } finally {
      busy = false;
    }
  }

  onMount(() => {
    startWorker();
    void loadWorkbook().then(() => {
      void loadNamedRanges();
      void loadChartsAndImages();
      void loadPivots();
      void loadRangeComments();
      if (canWrite && !lockedByOther) {
        void acquireLease();
      }
    });
    leaseHeartbeatTimer = setInterval(() => {
      if (leaseToken && canWrite) {
        void apiRequest(`/api/v1/projects/${projectUid}/workbooks/${workbookUid}/lease/renew`, {
          method: "POST",
          csrf: true,
          body: { lease_token: leaseToken },
        }).catch(() => {
          leaseToken = null;
        });
      }
    }, 60_000);
  });

  onDestroy(() => {
    if (leaseHeartbeatTimer) {
      clearInterval(leaseHeartbeatTimer);
      leaseHeartbeatTimer = null;
    }
    sheetCellsCache.clear();
    void releaseLease();
    stopWorker();
    terminateCsvWorker();
  });
</script>

<section
  class="nk-card nk-workbook-shell"
  class:nk-wb-fullscreen={fullscreen}
  data-testid="workbook-editor"
  data-wasm-version={wasmVersion ?? ""}
>
  <div class="nk-row" style="justify-content: space-between; flex-wrap: wrap; gap: 0.5rem; margin-bottom: 0.6rem;">
    <div class="nk-row" style="gap: 0.5rem; flex-wrap: wrap;">
      <button type="button" class="nk-button" data-testid="wb-back-btn" onclick={onBack}>
        {ft("workbooks.back")}
      </button>
      <h2 style="margin: 0; font-size: 1.1rem;" data-testid="wb-title">
        {detail?.name ?? ft("workbooks.title")}
      </h2>
      {#if detail}
        <span class="nk-badge" data-testid="wb-version-badge">
          {ft("workbooks.version", { version: String(detail.current_version) })}
        </span>
        <span class="nk-badge" data-testid="wb-date-system-badge">
          {ft("workbooks.date_system", { system: detail.date_system })}
        </span>
      {/if}
      <span class="nk-badge" data-testid="wb-wasm-status">
        {wasmVersion !== null
          ? ft("workbooks.wasm_ready", { version: String(wasmVersion) })
          : ft("workbooks.wasm_loading")}
      </span>
      <span class="nk-badge" data-testid="wb-lease-status">
        {#if leaseToken}
          {ft("workbooks.lease_held")}
        {:else if lockedByOther}
          {ft("workbooks.lease_locked_by")}
        {:else}
          {ft("workbooks.lease_readonly")}
        {/if}
      </span>
    </div>

    <div class="nk-row" style="gap: 0.4rem; flex-wrap: wrap;">
      <label class="nk-row" style="gap: 0.25rem; font-size: 0.85rem;">
        <span>{ft("workbooks.zoom")}</span>
        <select
          class="nk-input"
          style="width: auto; padding: 0.2rem 0.4rem;"
          data-testid="wb-zoom-select"
          bind:value={zoomPct}
        >
          <option value={75}>75%</option>
          <option value={100}>100%</option>
          <option value={125}>125%</option>
        </select>
      </label>
      <button
        type="button"
        class="nk-button"
        data-testid="wb-fullscreen-btn"
        onclick={() => (fullscreen = !fullscreen)}
      >
        {fullscreen ? ft("workbooks.exit_fullscreen") : ft("workbooks.fullscreen")}
      </button>
      <button type="button" class="nk-button" data-testid="wb-versions-btn" onclick={() => void openVersions()}>
        {ft("workbooks.versions_btn")}
      </button>
      <button
        type="button"
        class="nk-button nk-button-primary"
        aria-expanded={aiWorkbookOpsOpen}
        data-testid="wb-ai-ops-open-btn"
        onclick={toggleAiWorkbookOps}
      >
        {t("ai.wb_ops.open_btn")}
      </button>
      <button type="button" class="nk-button" data-testid="wb-recalc-btn" onclick={() => void runWasmRecalc()}>
        {ft("workbooks.recalc")}
      </button>
    </div>
  </div>

  {#if aiWorkbookOpsOpen && detail}
    {#if AiWorkbookOpsComp}
      <AiWorkbookOpsComp
        {t}
        {projectUid}
        {workbookUid}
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
  {/if}

  {#if detail}
    <div style="font-size: 0.82rem; color: var(--nk-muted); margin-bottom: 0.5rem;" data-testid="wb-chunks-stat">
      {ft("workbooks.chunks_stat", {
        active: String(detail.chunk_count),
        cells: String(detail.non_empty_cells),
      })}
    </div>
  {/if}

  {#if errorMsg}
    <div class="nk-alert-error" role="alert" data-testid="wb-error">{errorMsg}</div>
  {/if}
  {#if infoMsg}
    <div class="nk-alert-success" role="status" data-testid="wb-info">{infoMsg}</div>
  {/if}

  <div class="nk-row" style="gap: 0.4rem; margin-bottom: 0.5rem; flex-wrap: wrap;">
    <form class="nk-row" style="gap: 0.25rem;" onsubmit={handleNameBoxJump} data-testid="wb-name-box-form">
      <input
        class="nk-input"
        style="width: 7.5rem; padding: 0.25rem 0.4rem;"
        type="text"
        aria-label={ft("workbooks.ops.name_box")}
        data-testid="wb-name-box"
        bind:value={nameBoxInput}
      />
    </form>
    <form class="nk-row" style="gap: 0.5rem; flex: 1;" onsubmit={applyCellEdit} data-testid="wb-formula-form">
      <span class="nk-badge" data-testid="wb-selected-addr">{formatSelectionAddr()}</span>
      <input
        class="nk-input"
        style="flex: 1;"
        type="text"
        aria-label={ft("workbooks.formula_label")}
        placeholder={ft("workbooks.formula_placeholder")}
        data-testid="wb-formula-input"
        disabled={!canWrite}
        bind:value={formulaInput}
      />
      {#if canWrite}
        <button type="submit" class="nk-button nk-button-primary" disabled={busy} data-testid="wb-apply-cell-btn">
          {ft("workbooks.apply_cell")}
        </button>
      {/if}
    </form>
  </div>

  {#if canWrite}
    <div class="nk-row" style="gap: 0.35rem; flex-wrap: wrap; margin-bottom: 0.55rem;" data-testid="wb-edit-ops-bar">
      <button type="button" class="nk-button" data-testid="wb-copy-btn" onclick={handleCopySelection}>{ft("workbooks.ops.copy")}</button>
      <button type="button" class="nk-button" data-testid="wb-paste-all-btn" disabled={busy || !copiedSelection} onclick={() => void handlePaste("all")}>{ft("workbooks.ops.paste_all")}</button>
      <button type="button" class="nk-button" data-testid="wb-paste-values-btn" disabled={busy || !copiedSelection} onclick={() => void handlePaste("values")}>{ft("workbooks.ops.paste_values")}</button>
      <button type="button" class="nk-button" data-testid="wb-paste-formulas-btn" disabled={busy || !copiedSelection} onclick={() => void handlePaste("formulas")}>{ft("workbooks.ops.paste_formulas")}</button>
      <button type="button" class="nk-button" data-testid="wb-paste-formats-btn" disabled={busy || !copiedSelection} onclick={() => void handlePaste("formats")}>{ft("workbooks.ops.paste_formats")}</button>
      <button type="button" class="nk-button" data-testid="wb-fill-series-btn" disabled={busy} onclick={() => void handleFillSeriesDown()}>{ft("workbooks.ops.fill_series")}</button>
      <button type="button" class="nk-button" data-testid="wb-ins-row-btn" disabled={busy} onclick={() => void runEditOp({ op: "insert_rows", sheet_uid: activeSheetUid, at_row: selectedRow, count: 1 })}>{ft("workbooks.ops.insert_row")}</button>
      <button type="button" class="nk-button" data-testid="wb-del-row-btn" disabled={busy} onclick={() => void runEditOp({ op: "delete_rows", sheet_uid: activeSheetUid, at_row: selectedRow, count: 1 })}>{ft("workbooks.ops.delete_row")}</button>
      <button type="button" class="nk-button" data-testid="wb-ins-col-btn" disabled={busy} onclick={() => void runEditOp({ op: "insert_cols", sheet_uid: activeSheetUid, at_col: selectedCol, count: 1 })}>{ft("workbooks.ops.insert_col")}</button>
      <button type="button" class="nk-button" data-testid="wb-del-col-btn" disabled={busy} onclick={() => void runEditOp({ op: "delete_cols", sheet_uid: activeSheetUid, at_col: selectedCol, count: 1 })}>{ft("workbooks.ops.delete_col")}</button>
      <button type="button" class="nk-button" data-testid="wb-undo-btn" disabled={busy} onclick={() => void handleUndoRedo("undo")}>{ft("workbooks.ops.undo")}</button>
      <button type="button" class="nk-button" data-testid="wb-redo-btn" disabled={busy} onclick={() => void handleUndoRedo("redo")}>{ft("workbooks.ops.redo")}</button>
      <form class="nk-row" style="gap: 0.25rem;" onsubmit={handleFindReplace} data-testid="wb-find-replace-form">
        <input class="nk-input" style="width: 7rem; padding: 0.2rem 0.4rem;" type="text" aria-label={ft("workbooks.ops.find_placeholder")} placeholder={ft("workbooks.ops.find_placeholder")} data-testid="wb-find-input" bind:value={findText} />
        <input class="nk-input" style="width: 7rem; padding: 0.2rem 0.4rem;" type="text" aria-label={ft("workbooks.ops.replace_placeholder")} placeholder={ft("workbooks.ops.replace_placeholder")} data-testid="wb-replace-input" bind:value={replaceTextVal} />
        <button type="submit" class="nk-button" disabled={busy || !findText} data-testid="wb-replace-btn">{ft("workbooks.ops.replace_all")}</button>
      </form>
    </div>

    <div class="nk-row" style="gap: 0.35rem; flex-wrap: wrap; margin-bottom: 0.55rem;" data-testid="wb-format-bar">
      <button type="button" class="nk-button" disabled={busy} data-testid="wb-fmt-bold-btn" onclick={toggleBold}>{ft("workbooks.fmt.bold")}</button>
      <button type="button" class="nk-button" disabled={busy} data-testid="wb-fmt-wrap-btn" onclick={toggleWrap}>{ft("workbooks.fmt.wrap")}</button>
      <select
        class="nk-input"
        style="width: auto; padding: 0.2rem 0.4rem;"
        aria-label={ft("workbooks.fmt.number_format")}
        data-testid="wb-fmt-num-select"
        onchange={handleNumFormatChange}
      >
        <option value="">{ft("workbooks.fmt.general")}</option>
        <option value="$#,##0.00">{ft("workbooks.fmt.currency")}</option>
        <option value="0.00%">{ft("workbooks.fmt.percent")}</option>
        <option value="yyyy-mm-dd">{ft("workbooks.fmt.date")}</option>
      </select>
      <button type="button" class="nk-button" disabled={busy} data-testid="wb-merge-btn" onclick={() => void handleMergeRange()}>{ft("workbooks.fmt.merge")}</button>
      <button type="button" class="nk-button" disabled={busy} data-testid="wb-unmerge-btn" onclick={() => void handleUnmergeAll()}>{ft("workbooks.fmt.unmerge")}</button>
      <button type="button" class="nk-button" disabled={busy} data-testid="wb-freeze-btn" onclick={() => void saveSheetMeta({ frozen_rows: 1 })}>{ft("workbooks.fmt.freeze_row")}</button>
      <button type="button" class="nk-button" disabled={busy} data-testid="wb-unfreeze-btn" onclick={() => void saveSheetMeta({ frozen_rows: 0 })}>{ft("workbooks.fmt.unfreeze")}</button>
      <button type="button" class="nk-button" disabled={busy} data-testid="wb-hide-row-btn" onclick={() => void handleHideCurrentRow()}>{ft("workbooks.fmt.hide_row")}</button>
      <button type="button" class="nk-button" disabled={busy} data-testid="wb-show-rows-btn" onclick={() => void handleShowAllRows()}>{ft("workbooks.fmt.show_rows")}</button>
      <button type="button" class="nk-button" disabled={busy} data-testid="wb-sort-asc-btn" onclick={() => void runEditOp({ op: "sort_range", sheet_uid: activeSheetUid, range: currentRangeObj(), sort_col: selectedCol, ascending: true, has_header: true })}>{ft("workbooks.fmt.sort_asc")}</button>
      <button type="button" class="nk-button" disabled={busy} data-testid="wb-sort-desc-btn" onclick={() => void runEditOp({ op: "sort_range", sheet_uid: activeSheetUid, range: currentRangeObj(), sort_col: selectedCol, ascending: false, has_header: true })}>{ft("workbooks.fmt.sort_desc")}</button>
      <button type="button" class="nk-button" disabled={busy} data-testid="wb-cond-fmt-btn" onclick={() => void handleAddCondFormat()}>{ft("workbooks.fmt.cond_gt150")}</button>
      <button type="button" class="nk-button" disabled={busy} data-testid="wb-val-list-btn" onclick={() => void handleAddListValidation()}>{ft("workbooks.fmt.validate_list")}</button>
      <button type="button" class="nk-button" disabled={busy} data-testid="wb-protect-btn" onclick={() => void handleProtectCurrentRange()}>{ft("workbooks.fmt.protect_range")}</button>
      <form class="nk-row" style="gap: 0.25rem;" onsubmit={handleAddComment} data-testid="wb-comment-form">
        <input class="nk-input" style="width: 8rem; padding: 0.2rem 0.4rem;" type="text" aria-label={ft("workbooks.fmt.comment_placeholder")} placeholder={ft("workbooks.fmt.comment_placeholder")} data-testid="wb-comment-input" bind:value={commentDraft} />
        <button type="submit" class="nk-button" disabled={busy || !commentDraft.trim()} data-testid="wb-add-comment-btn">{ft("workbooks.fmt.add_comment")}</button>
      </form>
      <form class="nk-row" style="gap: 0.25rem; flex-wrap: wrap;" onsubmit={handleSaveNamedRange}>
        <input
          class="nk-input"
          style="max-width: 9rem; padding: 0.2rem 0.4rem;"
          type="text"
          aria-label={ft("workbooks.refs.name_placeholder")}
          placeholder={ft("workbooks.refs.name_placeholder")}
          data-testid="wb-nr-name-input"
          bind:value={namedRangeName}
        />
        <input
          class="nk-input"
          style="max-width: 11rem; padding: 0.2rem 0.4rem;"
          type="text"
          aria-label={ft("workbooks.refs.expr_placeholder")}
          placeholder={ft("workbooks.refs.expr_placeholder")}
          data-testid="wb-nr-expr-input"
          bind:value={namedRangeExpr}
        />
        <button type="submit" class="nk-button" disabled={busy} data-testid="wb-nr-save-btn">
          {ft("workbooks.refs.save_name")}
        </button>
        <button type="button" class="nk-button" disabled={busy} data-testid="wb-trace-btn" onclick={() => void handleTraceCell()}>
          {ft("workbooks.refs.trace")}
        </button>
      </form>
      {#if namedRanges.length > 0}
        <div class="nk-row" style="gap: 0.25rem; flex-wrap: wrap;" data-testid="wb-nr-list">
          {#each namedRanges as nr (nr.name)}
            <span class="nk-badge" data-testid={`wb-nr-chip-${nr.name}`}>
              {nr.name}={nr.ref_expr}
              <button
                type="button"
                class="nk-button"
                style="padding: 0 0.25rem; margin-left: 0.25rem;"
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
        <div class="nk-badge" data-testid="wb-trace-summary">
          {ft("workbooks.refs.trace_summary", {
            precedents: traceResult.precedents.join(", ") || "-",
            dependents: traceResult.dependents.join(", ") || "-",
          })}
        </div>
      {/if}
      <div class="nk-row" style="gap: 0.25rem; flex-wrap: wrap;">
        <input
          class="nk-input"
          style="max-width: 9rem; padding: 0.2rem 0.4rem;"
          type="text"
          aria-label={ft("workbooks.print.area_ph")}
          placeholder={ft("workbooks.print.area_ph")}
          data-testid="wb-print-area-input"
          bind:value={printArea}
        />
        <button type="button" class="nk-button" disabled={busy} data-testid="wb-print-preview-btn" onclick={() => void handlePrintPreview()}>
          {ft("workbooks.print.preview")}
        </button>
        <a class="nk-button" href={pdfExportUrl()} download data-testid="wb-export-pdf-link">
          {ft("workbooks.print.export_pdf")}
        </a>
        <form class="nk-row" style="gap: 0.25rem;" onsubmit={handleAddRangeComment}>
          <input
            class="nk-input"
            style="max-width: 10rem; padding: 0.2rem 0.4rem;"
            type="text"
            aria-label={ft("workbooks.print.range_comment_ph")}
            placeholder={ft("workbooks.print.range_comment_ph")}
            data-testid="wb-range-comment-input"
            bind:value={rangeCommentDraft}
          />
          <button type="submit" class="nk-button" disabled={busy} data-testid="wb-range-comment-btn">
            {ft("workbooks.print.add_range_comment")}
          </button>
        </form>
      </div>
      {#if printPreview}
        <div class="nk-card" style="width: 100%;" data-testid="wb-print-preview-panel">
          <div class="nk-badge" style="margin-bottom: 0.35rem;">
            {ft("workbooks.print.pages_badge", {
              pages: String(printPreview.page_count),
              area: printPreview.print_area,
            })}
          </div>
          {#each printPreview.layout.pages as pg (pg.page_no)}
            <pre style="margin: 0.25rem 0; font-size: 0.78rem; white-space: pre-wrap;">{pg.lines.map((l) => l.text).join("\n")}</pre>
          {/each}
        </div>
      {/if}
      {#if rangeComments.length > 0}
        <div class="nk-row" style="gap: 0.35rem; flex-wrap: wrap;" data-testid="wb-range-comments-list">
          {#each rangeComments as rc (rc.comment_uid)}
            <span class="nk-badge">
              [{rc.range_a1}] {rc.body}{#if rc.stale} ({ft("workbooks.print.stale_anchor")}){/if}
            </span>
          {/each}
        </div>
      {/if}
      <div class="nk-row" style="gap: 0.25rem; flex-wrap: wrap; align-items: center; width: 100%;">
        <textarea
          class="nk-input"
          rows="2"
          style="min-width: 16rem; flex: 1; padding: 0.25rem 0.4rem; font-size: 0.8rem;"
          aria-label={ft("workbooks.csv.input_ph")}
          placeholder={ft("workbooks.csv.input_ph")}
          data-testid="wb-csv-input"
          bind:value={csvInput}
        ></textarea>
        <button type="button" class="nk-button" disabled={busy || !csvInput.trim()} data-testid="wb-csv-preview-btn" onclick={() => void handleCsvPreview()}>
          {ft("workbooks.csv.preview")}
        </button>
        <button type="button" class="nk-button" data-testid="wb-csv-cancel-btn" onclick={handleCsvCancel}>
          {ft("workbooks.csv.cancel")}
        </button>
        <button type="button" class="nk-button" disabled={busy || !csvInput.trim()} data-testid="wb-csv-import-btn" onclick={() => void handleCsvImport()}>
          {ft("workbooks.csv.import")}
        </button>
        <a class="nk-button" href={csvExportUrl()} download data-testid="wb-csv-export-link">
          {ft("workbooks.csv.export")}
        </a>
      </div>
      {#if csvPreview}
        <div class="nk-card" style="width: 100%;" data-testid="wb-csv-preview-panel">
          <div class="nk-badge" style="margin-bottom: 0.35rem;">
            {csvPreview.detected_encoding} ({csvPreview.total_rows})
          </div>
          <pre style="margin: 0; font-size: 0.78rem; white-space: pre-wrap;">{csvPreview.preview_rows.map((r) => r.join(" | ")).join("\n")}</pre>
        </div>
      {/if}
      <div class="nk-row" style="gap: 0.35rem; flex-wrap: wrap; align-items: center; width: 100%;">
        <input
          type="file"
          accept=".xlsx"
          aria-label={ft("workbooks.xlsx.file_label")}
          data-testid="wb-xlsx-file-input"
          onchange={(e) => void handleXlsxFileChange(e)}
        />
        <button type="button" class="nk-button" disabled={busy || !xlsxFileBase64} data-testid="wb-xlsx-inspect-btn" onclick={() => void handleXlsxInspect()}>
          {ft("workbooks.xlsx.inspect_btn")}
        </button>
        <button type="button" class="nk-button" disabled={busy || !xlsxFileBase64} data-testid="wb-xlsx-import-btn" onclick={() => void handleXlsxImportCopy()}>
          {ft("workbooks.xlsx.import_btn")}
        </button>
        <a class="nk-button" href={xlsxExportUrl()} download data-testid="wb-xlsx-export-link">
          {ft("workbooks.xlsx.export_btn")}
        </a>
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
          <span class="nk-badge">{bgJob.job_kind}: {bgJob.status}</span>
          {#if bgJob.artifact_ready}
            <a class="nk-button" href={bgJobArtifactUrl(bgJob.job_id)} download data-testid="wb-bg-artifact-link">
              {ft("workbooks.jobs.download_artifact")}
            </a>
          {/if}
        </div>
      {/if}
      {#if xlsxReport}
        <div class="nk-card" style="width: 100%;" data-testid="wb-xlsx-report-panel">
          <div class="nk-row" style="gap: 0.4rem; flex-wrap: wrap; margin-bottom: 0.35rem;">
            <strong>{ft("workbooks.xlsx.report_title")}</strong>
            <span class="nk-badge" data-testid="wb-xlsx-mode-badge">
              {xlsxReport.recommended_mode === "read_only_preview"
                ? ft("workbooks.xlsx.mode_readonly")
                : ft("workbooks.xlsx.mode_editable")}
            </span>
            <span class="nk-badge" data-testid="wb-xlsx-sha-badge">
              {ft("workbooks.xlsx.sha_label", { sha: xlsxReport.original_sha256.slice(0, 12) })}
            </span>
            <span class="nk-badge" data-testid="wb-xlsx-findings-badge">
              {ft("workbooks.xlsx.findings_count", { count: String(xlsxReport.findings.length) })}
            </span>
          </div>
          {#if xlsxReport.findings.length > 0}
            <ul style="margin: 0 0 0.35rem 1rem; font-size: 0.8rem;" data-testid="wb-xlsx-findings-list">
              {#each xlsxReport.findings as f, idx (idx)}
                <li>[{f.kind}] {f.location} ({f.impact}): {f.detail}</li>
              {/each}
            </ul>
          {/if}
        </div>
      {/if}
    </div>
  {/if}

  {#if showVersions}
    <div class="nk-card" style="margin-bottom: 0.75rem;" data-testid="wb-versions-panel">
      <div class="nk-row" style="justify-content: space-between; margin-bottom: 0.4rem;">
        <strong>{ft("workbooks.versions_title")}</strong>
        <button type="button" class="nk-button" onclick={() => (showVersions = false)}>
          {ft("workbooks.close_versions")}
        </button>
      </div>
      <div style="display: flex; flex-direction: column; gap: 0.35rem;">
        {#each versions as v (v.version_uid)}
          <div class="nk-row" style="justify-content: space-between;" data-testid={`wb-version-row-${v.version}`}>
            <span>v{v.version} {v.label ? `(${v.label})` : ""} · {v.dataset_hash.slice(0, 10)}</span>
            {#if canWrite}
              <button
                type="button"
                class="nk-button"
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
  {/if}

  <div class="nk-wb-grid-wrap" style={`font-size: ${zoomPct}%;`} data-testid="wb-grid-wrap">
    <table class="nk-wb-grid" role="grid" aria-label={ft("workbooks.title")}>
      <thead>
        <tr>
          <th class="nk-wb-corner">#</th>
          {#each Array.from({ length: VISIBLE_COLS }, (_, c) => c) as c (c)}
            <th scope="col">{colLabel(c)}</th>
          {/each}
        </tr>
      </thead>
      <tbody>
        {#each Array.from({ length: VISIBLE_ROWS }, (_, r) => r) as r (r)}
          {#if !(activeSheetMeta().hidden_rows ?? []).includes(r)}
          <tr>
            <th scope="row" class="nk-wb-rowhdr">{r + 1}</th>
            {#each Array.from({ length: VISIBLE_COLS }, (_, c) => c) as c (c)}
              {@const cell = cellsMap[`${r},${c}`]}
              {@const isSel = r >= Math.min(selectedRow, selEndRow) && r <= Math.max(selectedRow, selEndRow) && c >= Math.min(selectedCol, selEndCol) && c <= Math.max(selectedCol, selEndCol)}
              {@const condBg = cellCondBg(r, c, cell)}
              {@const cmt = cellHasComment(r, c)}
              {@const prot = cellIsProtected(r, c)}
              <td
                class:nk-wb-selected={isSel}
                style={`${condBg ? `background:${condBg};` : (cell?.style?.bg_color ? `background:${cell.style.bg_color};` : "")}${cell?.style?.bold ? "font-weight:700;" : ""}`}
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
  </div>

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

  <WorkbookPivotPanel
    {pivots}
    {canWrite}
    {busy}
    {ft}
    onSavePivot={handleSavePivot}
    onDeletePivot={handleDeletePivot}
    onRefreshPivots={loadPivots}
  />

  {#if detail}
    <div class="nk-wb-sheetbar" data-testid="wb-sheet-bar">
      <div class="nk-row" style="gap: 0.35rem; flex-wrap: wrap;">
        {#each detail.sheets as s (s.sheet_uid)}
          <button
            type="button"
            class={`nk-button ${activeSheetUid === s.sheet_uid ? "nk-button-primary" : ""}`}
            style={s.tab_color ? `border-bottom: 3px solid ${s.tab_color};` : ""}
            data-testid={`wb-sheet-tab-${s.sheet_uid}`}
            data-sheet-name={s.name}
            onclick={() => void switchSheet(s.sheet_uid)}
          >
            {s.name}{#if s.hidden} ({ft("workbooks.sheets.hidden_badge")}){/if}
          </button>
        {/each}
        {#if canWrite}
          <button type="button" class="nk-button" data-testid="wb-add-sheet-btn" disabled={busy} onclick={() => void handleAddSheet()}>
            {ft("workbooks.sheets.add")}
          </button>
        {/if}
      </div>

      {#if canWrite && activeSheetUid}
        {@const activeSheetObj = detail.sheets.find((x) => x.sheet_uid === activeSheetUid)}
        <div class="nk-row" style="gap: 0.35rem; flex-wrap: wrap; margin-top: 0.45rem;" data-testid="wb-sheet-actions">
          <form class="nk-row" style="gap: 0.25rem;" onsubmit={handleRenameSheet}>
            <input
              class="nk-input"
              style="max-width: 10rem; padding: 0.2rem 0.4rem;"
              type="text"
              aria-label={ft("workbooks.sheets.rename_placeholder")}
              placeholder={ft("workbooks.sheets.rename_placeholder")}
              data-testid="wb-sheet-rename-input"
              bind:value={renameDraft}
            />
            <button type="submit" class="nk-button" disabled={busy} data-testid="wb-sheet-rename-btn">
              {ft("workbooks.sheets.rename")}
            </button>
          </form>
          <button type="button" class="nk-button" disabled={busy} data-testid="wb-sheet-dup-btn" onclick={() => void handleDuplicateSheet()}>
            {ft("workbooks.sheets.duplicate")}
          </button>
          <button type="button" class="nk-button" disabled={busy} data-testid="wb-sheet-left-btn" onclick={() => void handleMoveSheet(-1)}>
            {ft("workbooks.sheets.move_left")}
          </button>
          <button type="button" class="nk-button" disabled={busy} data-testid="wb-sheet-right-btn" onclick={() => void handleMoveSheet(1)}>
            {ft("workbooks.sheets.move_right")}
          </button>
          {#if activeSheetObj}
            <button
              type="button"
              class="nk-button"
              disabled={busy}
              data-testid="wb-sheet-hide-btn"
              onclick={() => void handleToggleHideSheet(activeSheetObj.sheet_uid, !activeSheetObj.hidden)}
            >
              {activeSheetObj.hidden ? ft("workbooks.sheets.unhide") : ft("workbooks.sheets.hide")}
            </button>
          {/if}
          <label class="nk-row" style="gap: 0.25rem; font-size: 0.85rem;">
            <span>{ft("workbooks.sheets.color")}</span>
            <select
              class="nk-input"
              style="width: auto; padding: 0.2rem 0.4rem;"
              data-testid="wb-sheet-color-select"
              value={activeSheetObj?.tab_color ?? ""}
              onchange={(e) => void handleSetTabColor((e.currentTarget as HTMLSelectElement).value)}
            >
              <option value="">—</option>
              <option value="#2563eb">{ft("workbooks.sheets.color_blue")}</option>
              <option value="#16a34a">{ft("workbooks.sheets.color_green")}</option>
              <option value="#dc2626">{ft("workbooks.sheets.color_red")}</option>
            </select>
          </label>
          <button type="button" class="nk-button" disabled={busy} data-testid="wb-sheet-delete-btn" onclick={() => void handlePreviewDeleteSheet()}>
            {ft("workbooks.sheets.delete")}
          </button>
        </div>
      {/if}
    </div>
  {/if}

  {#if deletePreview}
    <div class="nk-card" style="margin-top: 0.6rem; border-color: var(--nk-danger, #cf222e);" data-testid="wb-sheet-delete-modal">
      <strong>{ft("workbooks.sheets.delete_preview_title")}: {deletePreview.sheet_name}</strong>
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
        <p>{ft("workbooks.sheets.delete_no_refs")}</p>
      {/if}
      <div class="nk-row" style="gap: 0.4rem;">
        {#if deletePreview.can_delete}
          <button type="button" class="nk-button nk-button-primary" data-testid="wb-sheet-delete-confirm-btn" disabled={busy} onclick={() => void handleConfirmDeleteSheet()}>
            {ft("workbooks.sheets.delete_confirm")}
          </button>
        {/if}
        <button type="button" class="nk-button" data-testid="wb-sheet-delete-cancel-btn" onclick={() => (deletePreview = null)}>
          {ft("workbooks.sheets.cancel")}
        </button>
      </div>
    </div>
  {/if}
</section>

<style>
  .nk-wb-fullscreen {
    position: fixed;
    inset: 0;
    z-index: 900;
    margin: 0;
    border-radius: 0;
    overflow: auto;
    background: var(--nk-surface, #fff);
  }
  .nk-wb-grid-wrap {
    overflow: auto;
    border: 1px solid var(--nk-border, #d8dee4);
    border-radius: 6px;
  }
  .nk-wb-grid {
    width: 100%;
    border-collapse: collapse;
    table-layout: fixed;
  }
  .nk-wb-grid th,
  .nk-wb-grid td {
    border: 1px solid var(--nk-border, #d8dee4);
    padding: 0;
    min-width: 5.5rem;
    height: 1.9rem;
  }
  .nk-wb-corner,
  .nk-wb-rowhdr {
    width: 2.5rem;
    min-width: 2.5rem;
    text-align: center;
    background: var(--nk-surface-muted, #f6f8fa);
    font-weight: 500;
  }
  .nk-wb-cell-btn {
    width: 100%;
    height: 100%;
    border: 0;
    background: transparent;
    text-align: left;
    padding: 0.15rem 0.4rem;
    cursor: pointer;
    color: inherit;
    font: inherit;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .nk-wb-selected {
    outline: 2px solid var(--nk-primary, #0969da);
    outline-offset: -2px;
  }
</style>
